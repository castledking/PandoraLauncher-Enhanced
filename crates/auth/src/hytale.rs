//! Hytale Connect for a registered public desktop app. Only the profile returned
//! by the issuer's HTTPS UserInfo endpoint leaves this module. No game session,
//! server permissions, client secret or persistent token is needed.
use std::time::Duration;

use oauth2::{
    AuthType, AuthUrl, AuthorizationCode, ClientId, CsrfToken, PkceCodeChallenge, RedirectUrl, Scope, TokenResponse,
    TokenUrl, basic::BasicClient,
};
use serde::Deserialize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use url::Url;
use uuid::Uuid;

pub const REDIRECT: &str = "http://127.0.0.1:43827/hytale/callback";
const AUTHORIZE: &str = "https://connect.accounts.hytale.com/oauth2/auth";
const TOKEN: &str = "https://connect.accounts.hytale.com/oauth2/token";
const USERINFO: &str = "https://connect.accounts.hytale.com/userinfo";

#[derive(Deserialize)]
pub struct Profile {
    pub uuid: Uuid,
    pub username: String,
}

#[derive(Deserialize)]
struct UserInfo {
    sub: String,
    profile: Option<Profile>,
}

// Do not include the callback request, a provider response, or a token in errors.
type Result<T> = std::result::Result<T, &'static str>;

pub async fn sign_in(client: &reqwest::Client, client_id: &str, ready: impl FnOnce(Url)) -> Result<Profile> {
    let listener = TcpListener::bind(("127.0.0.1", 43827))
        .await
        .map_err(|_| "Can't open the local Hytale sign-in port (43827). Close other sign-in windows and retry.")?;
    timeout(Duration::from_secs(300), exchange(client, client_id, listener, ready, TOKEN, USERINFO))
        .await
        .map_err(|_| "Hytale sign-in timed out. Please try again.")?
}

async fn exchange(
    client: &reqwest::Client,
    client_id: &str,
    listener: TcpListener,
    ready: impl FnOnce(Url),
    token_endpoint: &str,
    userinfo: &str,
) -> Result<Profile> {
    let oauth = BasicClient::new(ClientId::new(client_id.to_owned()))
        .set_auth_type(AuthType::RequestBody)
        .set_auth_uri(AuthUrl::new(AUTHORIZE.into()).unwrap())
        .set_token_uri(TokenUrl::new(token_endpoint.into()).unwrap())
        .set_redirect_uri(RedirectUrl::new(REDIRECT.into()).unwrap());
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, state) = oauth
        .authorize_url(CsrfToken::new_random)
        .add_scope(Scope::new("openid".into()))
        .add_scope(Scope::new("hytale:profile".into()))
        .set_pkce_challenge(challenge)
        .url();
    ready(url);

    let code = loop {
        let (stream, _) = listener.accept().await.map_err(|_| "Hytale sign-in was interrupted.")?;
        // Ignore preconnects, favicon requests and callbacks for a previous attempt.
        if let Ok(Some(result)) = timeout(Duration::from_secs(3), callback(stream, state.secret())).await {
            break result?;
        }
    };
    drop(listener);
    let token = oauth
        .exchange_code(AuthorizationCode::new(code))
        .set_pkce_verifier(verifier)
        .request_async(client)
        .await
        .map_err(|_| "Hytale couldn't verify the authorization. Check the app registration and try again.")?;
    // Use the access token once. Never decode an unverified ID token as a player identity.
    let response = client.get(userinfo).bearer_auth(token.access_token().secret()).send().await;
    drop(token);
    let info: UserInfo = response
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| "Couldn't get the profile from Hytale Connect.")?
        .json()
        .await
        .map_err(|_| "Hytale returned an unreadable profile.")?;
    info.profile
        .filter(|p| {
            !info.sub.is_empty()
                && !p.uuid.is_nil()
                && !p.username.trim().is_empty()
                && p.username.len() <= 64
                && !p.username.chars().any(char::is_control)
        })
        .ok_or("No Hytale profile was shared. Choose a player and grant profile access.")
}

fn parse_callback(target: &str, state: &str) -> Option<Result<String>> {
    let query = target.strip_prefix("/hytale/callback?")?;
    let (mut returned_state, mut code, mut error) = (None, None, false);
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match name.as_ref() {
            "state" if returned_state.is_none() => returned_state = Some(value),
            "code" if code.is_none() && !value.is_empty() => code = Some(value),
            "error" => error = true,
            "state" | "code" => return None,
            _ => {},
        }
    }
    if returned_state.as_deref() != Some(state) {
        return None;
    }
    if error {
        return Some(Err("Hytale sign-in was declined or cancelled."));
    }
    Some(Ok(code?.into_owned()))
}

async fn callback(mut stream: TcpStream, state: &str) -> Option<Result<String>> {
    let mut buf = [0u8; 16384];
    let mut n = 0;
    let result = loop {
        let read = stream.read(&mut buf[n..]).await.ok()?;
        if read == 0 {
            return None;
        }
        n += read;
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut request = httparse::Request::new(&mut headers);
        if !request.parse(&buf[..n]).ok()?.is_complete() {
            continue;
        }
        if request.method != Some("GET")
            || !request
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("Host") && h.value == b"127.0.0.1:43827")
        {
            break None;
        }
        break parse_callback(request.path?, state);
    };
    let (status, message) = match result {
        Some(Ok(_)) => ("200 OK", "Return to Pandora Enhanced to finish linking your Hytale profile."),
        Some(Err(_)) => ("200 OK", "Hytale sign-in cancelled. You can close this window."),
        None => ("400 Bad Request", "This sign-in link is invalid or expired."),
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{message}",
        message.len()
    );
    _ = stream.write_all(response.as_bytes()).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn rejects_unrelated_or_ambiguous_callbacks() {
        for target in [
            "/auth?state=good&code=text",
            "/hytale/callback?code=text",
            "/hytale/callback?state=wrong&code=text",
            "/hytale/callback?state=good&state=bad&code=text",
            "/hytale/callback?state=good&code=text&code=other",
            "/hytale/callback?state=good&code=",
        ] {
            assert!(parse_callback(target, "good").is_none());
        }
        assert!(
            parse_callback("/hytale/callback?state=good&error=access_denied", "good")
                .unwrap()
                .is_err()
        );
    }

    // Serve a single named endpoint for the test. Neither the callback nor the
    // two simulated provider requests leave the loopback interface.
    async fn respond(listener: &TcpListener, body: &str) -> String {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        loop {
            let n = stream.read_buf(&mut request).await.unwrap();
            assert_ne!(n, 0);
            let mut headers = [httparse::EMPTY_HEADER; 32];
            let mut parsed = httparse::Request::new(&mut headers);
            if let httparse::Status::Complete(end) = parsed.parse(&request).unwrap() {
                let length = parsed
                    .headers
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case("Content-Length"))
                    .map(|header| str::from_utf8(header.value).unwrap().parse::<usize>().unwrap())
                    .unwrap_or(0);
                if request.len() >= end + length {
                    break;
                }
            }
        }
        stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        String::from_utf8(request).unwrap()
    }

    #[tokio::test]
    async fn connects_only_the_browser_selected_profile_with_pkce() {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let provider = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = format!("http://{}", provider.local_addr().unwrap());
        let callback = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = callback.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let token = format!("{target}/token");
        let info = format!("{target}/userinfo");
        let sign_in = exchange(&client, "pandora-example", callback, |url| tx.send(url).unwrap(), &token, &info);
        let browser = async {
            let url = rx.await.unwrap();
            assert_eq!(url.origin().ascii_serialization(), "https://connect.accounts.hytale.com");
            let params: HashMap<_, _> = url.query_pairs().collect();
            assert_eq!(params["scope"], "openid hytale:profile");
            assert_eq!(params["client_id"], "pandora-example");
            assert_eq!(params["redirect_uri"], REDIRECT);
            assert_eq!(params["code_challenge_method"], "S256");
            for (state, status) in [("old", 400), (params["state"].as_ref(), 200)] {
                let result = client
                    .get(format!("http://{address}/hytale/callback"))
                    .header("Host", "127.0.0.1:43827")
                    .query(&[("state", state), ("code", "fixture-code")])
                    .send()
                    .await
                    .unwrap();
                assert_eq!(result.status().as_u16(), status);
                assert!(!result.text().await.unwrap().contains("fixture-code"));
            }
            let req =
                respond(&provider, r#"{"access_token":"mock-access","token_type":"Bearer","id_token":"unused"}"#).await;
            assert!(req.starts_with("POST /token "));
            let fields: HashMap<_, _> =
                url::form_urlencoded::parse(req.split_once("\r\n\r\n").unwrap().1.as_bytes()).collect();
            assert_eq!(fields["code"], "fixture-code");
            assert_eq!(fields["client_id"], "pandora-example");
            assert!(!fields.contains_key("client_secret"));
            let verifier = oauth2::PkceCodeVerifier::new(fields["code_verifier"].to_string());
            assert_eq!(PkceCodeChallenge::from_code_verifier_sha256(&verifier).as_str(), params["code_challenge"]);
            let req = respond(&provider,r#"{"sub":"private-subject","profile":{"uuid":"00000000-0000-0000-0000-000000000042","username":"Fixture"}}"#).await;
            assert!(req.starts_with("GET /userinfo "));
            assert!(req.to_ascii_lowercase().contains("authorization: bearer mock-access"));
        };
        let (profile, ()) = timeout(Duration::from_secs(5), async { tokio::join!(sign_in, browser) }).await.unwrap();
        let profile = profile.unwrap();
        assert_eq!(profile.username, "Fixture");
        assert_eq!(profile.uuid.as_u128(), 0x42);
    }
}
