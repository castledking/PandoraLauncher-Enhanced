//! Change a MinecraftCapes texture using the service's server verification flow.
//! Only Mojang receives the Minecraft access token. The scoped MinecraftCapes token
//! stays in memory in the backend and is discarded when the account is removed.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use bridge::capes::{MinecraftCapesChange as Change, MinecraftCapesError as Error};
use reqwest::{Client, RequestBuilder, Response, StatusCode, header::ACCEPT, multipart};
use rustc_hash::FxHashMap;
use serde::Deserialize;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::BackendState;

const ACCOUNT: &str = "https://api.minecraftcapes.net/api/account";

// MinecraftCapes grants 24 hours. Leave a margin for clock differences and slow uploads.
const REUSE_FOR: Duration = Duration::from_secs(24 * 3600 - 5 * 60);

struct Token {
    value: String,
    issued: Instant,
}

// Serialize changes for one account without holding the map lock during network I/O.
type Slot = Arc<Mutex<Option<Token>>>;

#[derive(Default)]
pub(crate) struct Sessions(parking_lot::Mutex<FxHashMap<Uuid, Slot>>);

impl Sessions {
    pub fn forget(&self, account: Uuid) {
        self.0.lock().remove(&account);
    }

    pub fn retain_online(&self, info: &crate::account::BackendAccountInfo) {
        self.0.lock().retain(|id, _| info.accounts.get(id).is_some_and(|a| !a.offline));
    }

    fn slot(&self, account: Uuid) -> Slot {
        self.0.lock().entry(account).or_default().clone()
    }

    fn current(&self, account: Uuid, slot: &Slot) -> bool {
        self.0.lock().get(&account).is_some_and(|active| Arc::ptr_eq(active, slot))
    }
}

impl BackendState {
    pub async fn change_minecraft_capes(&self, account: Uuid, change: Change) -> Result<(), Error> {
        let selected = || {
            let accounts = self.account_info.read();
            let info = accounts.get_ref();
            info.selected_account == Some(account) && info.accounts.get(&account).is_some_and(|a| !a.offline)
        };
        if !selected() {
            return Err(Error::NeedsLogin);
        }
        let client = self.http_client_provider.client();
        let slot = self.minecraft_capes.slot(account);
        apply(
            &client,
            ACCOUNT,
            &slot,
            change,
            || selected() && self.minecraft_capes.current(account, &slot),
            async || self.verify_minecraft_capes(account, &client).await,
        )
        .await
    }

    async fn verify_minecraft_capes(&self, account: Uuid, client: &Client) -> Result<String, Error> {
        let (profile, access_token) = self.noninteractive_login_flow(account).await.ok_or(Error::NeedsLogin)?;
        if profile.id != account {
            return Err(Error::NeedsLogin);
        }
        verify(client, ACCOUNT, &profile.name, async |server_id| {
            self.join_session(&profile, &access_token, server_id)
                .await
                .map_err(|status| match status {
                    Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => Error::NeedsLogin,
                    Some(StatusCode::TOO_MANY_REQUESTS) => Error::RateLimited,
                    _ => Error::Unreachable,
                })
        })
        .await
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Challenge {
    success: bool,
    server_id: Option<String>,
}

#[derive(Deserialize)]
struct Session {
    success: bool,
    token: Option<String>,
}

async fn send(request: RequestBuilder, refused: Error) -> Result<Response, Error> {
    let response = request.header(ACCEPT, "application/json").send().await.map_err(|_| Error::Unreachable)?;
    match response.status() {
        StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        StatusCode::UNAUTHORIZED => Err(Error::Verification),
        status if status.is_success() => Ok(response),
        status if status.is_client_error() => Err(refused),
        _ => Err(Error::Unreachable),
    }
}

async fn verify(
    client: &Client,
    account_url: &str,
    username: &str,
    join: impl AsyncFnOnce(&str) -> Result<(), Error>,
) -> Result<String, Error> {
    let auth = format!("{account_url}/auth/server");
    let challenge: Challenge = send(client.get(&auth), Error::Verification)
        .await?
        .json()
        .await
        .map_err(|_| Error::Unreachable)?;
    let server_id = challenge
        .server_id
        .filter(|id| {
            challenge.success
                && (1..=64).contains(&id.len())
                && id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        })
        .ok_or(Error::Verification)?;
    join(&server_id).await?;

    let proof = serde_json::json!({ "username": username, "serverId": server_id });
    let session: Session = send(client.post(&auth).json(&proof), Error::Verification)
        .await?
        .json()
        .await
        .map_err(|_| Error::Unreachable)?;
    session
        .token
        .filter(|token| session.success && !token.trim().is_empty())
        .ok_or(Error::Verification)
}

async fn apply(
    client: &Client,
    account_url: &str,
    slot: &Mutex<Option<Token>>,
    change: Change,
    current: impl Fn() -> bool,
    verify: impl AsyncFnOnce() -> Result<String, Error>,
) -> Result<(), Error> {
    let mut cached = slot.lock().await;
    if !current() {
        return Err(Error::NeedsLogin);
    }
    if let Some(token) = cached.as_ref().filter(|token| token.issued.elapsed() < REUSE_FOR) {
        // Only a definite 401 warrants retrying a write. A timeout could mean it succeeded.
        match write(client, account_url, &change, &token.value).await {
            Err(Error::Verification) => {},
            result => return result,
        }
    }
    *cached = None;
    if !current() {
        return Err(Error::NeedsLogin);
    }
    let issued = Instant::now();
    let value = verify().await?;
    if !current() {
        return Err(Error::NeedsLogin);
    }
    let result = write(client, account_url, &change, &value).await;
    if result != Err(Error::Verification) {
        *cached = Some(Token { value, issued });
    }
    result
}

async fn write(client: &Client, account_url: &str, change: &Change, token: &str) -> Result<(), Error> {
    let upload = |kind: &str, extension: &str, file: &[u8]| {
        let part = multipart::Part::bytes(file.to_vec())
            .file_name(format!("{kind}.{extension}"))
            .mime_str(&format!("image/{extension}"))
            .expect("PNG and GIF are valid image types");
        client
            .post(format!("{account_url}/upload-{kind}"))
            .multipart(multipart::Form::new().part("file", part))
    };
    let request = match change {
        Change::Cape(file) => upload("cape", "png", file),
        Change::AnimatedCape(file) => upload("cape", "gif", file),
        Change::Ears(file) => upload("ears", "png", file),
        Change::RemoveCape => client.delete(format!("{account_url}/upload-cape")),
        Change::RemoveEars => client.delete(format!("{account_url}/upload-ears")),
    };
    let answer = send(request.bearer_auth(token), Error::Refused).await?;
    let body = answer.bytes().await.map_err(|_| Error::Unreachable)?;
    if body.is_empty() {
        return Ok(());
    }
    let reply: serde_json::Value = serde_json::from_slice(&body).map_err(|_| Error::Unreachable)?;
    if !reply.is_object()
        || reply.get("error").is_some_and(|value| !value.is_null())
        || reply.get("success").is_some_and(|value| value != true)
    {
        return Err(Error::Refused);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    // All test payloads (including the stand-ins for PNG/GIF bytes) are ASCII.
    async fn respond(server: &TcpListener, status: u16, reply: &str) -> (String, String) {
        let (stream, _) = server.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(stream.read_line(&mut headers).await.unwrap(), 0);
        }
        let headers = headers.to_ascii_lowercase();
        let size = headers.lines().find_map(|line| line.strip_prefix("content-length: ")).unwrap_or("0");
        let mut body = vec![0; size.parse().unwrap()];
        stream.read_exact(&mut body).await.unwrap();
        let response = format!(
            "HTTP/1.1 {status} Test\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{reply}",
            reply.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        (headers, String::from_utf8(body).unwrap())
    }

    const CHALLENGE: &str = r#"{"success":true,"serverId":"challenge-42"}"#;
    const SESSION: &str = r#"{"success":true,"token":"test-scope"}"#;

    async fn run(
        change: Change,
        join: Result<(), Error>,
        replies: &[(u16, &str)],
    ) -> (Result<(), Error>, Vec<(String, String)>) {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/account", server.local_addr().unwrap());
        let client = Client::builder().no_proxy().build().unwrap();
        let slot = Mutex::new(None);
        let change = apply(
            &client,
            &url,
            &slot,
            change,
            || true,
            async || {
                verify(&client, &url, "Example", async |id| {
                    assert_eq!(id, "challenge-42");
                    join
                })
                .await
            },
        );
        let serve = async {
            let mut requests = Vec::new();
            for (status, body) in replies {
                requests.push(respond(&server, *status, body).await);
            }
            requests
        };
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(change, serve) })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn verifies_on_first_change_and_only_sends_the_scoped_token_with_the_change() {
        let file = || schema::unique_bytes::UniqueBytes::new(b"test texture");
        for (change, kind, extension) in [
            (Change::Cape(file()), "cape", "png"),
            (Change::AnimatedCape(file()), "cape", "gif"),
            (Change::Ears(file()), "ears", "png"),
            (Change::RemoveCape, "cape", ""),
            (Change::RemoveEars, "ears", ""),
        ] {
            let response = if extension.is_empty() {
                (204, "")
            } else {
                (200, r#"{"success":true}"#)
            };
            let (result, requests) = run(change, Ok(()), &[(200, CHALLENGE), (200, SESSION), response]).await;
            assert_eq!(result, Ok(()));
            assert!(requests[0].0.starts_with("get /api/account/auth/server "));
            assert!(requests[1].0.starts_with("post /api/account/auth/server "));
            assert!(requests[..2].iter().all(|(headers, _)| !headers.contains("authorization:")));
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&requests[1].1).unwrap(),
                serde_json::json!({"username":"Example","serverId":"challenge-42"})
            );
            let (headers, body) = &requests[2];
            assert!(headers.contains("authorization: bearer test-scope\r\n"));
            if extension.is_empty() {
                assert!(headers.starts_with(&format!("delete /api/account/upload-{kind} ")));
                assert!(body.is_empty());
            } else {
                assert!(headers.starts_with(&format!("post /api/account/upload-{kind} ")));
                assert!(headers.contains("multipart/form-data; boundary="));
                assert!(body.contains(&format!("name=\"file\"; filename=\"{kind}.{extension}\"")));
                assert!(body.contains(&format!("Content-Type: image/{extension}\r\n\r\ntest texture\r\n")));
            }
        }
    }

    #[tokio::test]
    async fn scoped_tokens_are_reused_until_expiry_and_isolated_by_account() {
        let sessions = Sessions::default();
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let slot = sessions.slot(first);
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let client = Client::builder().no_proxy().build().unwrap();
        let changes = async {
            let login = async || Ok("initial".to_owned());
            let (a, b) = tokio::join!(
                biased;
                apply(&client, &url, &slot, Change::RemoveCape, || true, login),
                apply(&client, &url, &slot, Change::RemoveEars, || true, async || panic!("duplicate login")),
            );
            assert_eq!((a, b), (Ok(()), Ok(())));
            assert!(sessions.slot(second).lock().await.is_none());
            slot.lock().await.as_mut().unwrap().issued -= REUSE_FOR;
            apply(&client, &url, &slot, Change::RemoveCape, || true, async || Ok("renewed".to_owned()))
                .await
                .unwrap();
        };
        let serve = async {
            for expected in ["initial", "initial", "renewed"] {
                let (headers, _) = respond(&server, 204, "").await;
                assert!(headers.contains(&format!("authorization: bearer {expected}\r\n")));
            }
        };
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(changes, serve) })
            .await
            .unwrap();
        sessions.forget(first);
        assert!(!sessions.current(first, &slot));
        assert!(sessions.slot(first).lock().await.is_none());
    }

    #[tokio::test]
    async fn only_unauthorized_cached_writes_retry_once() {
        for (status, retry, expected) in [
            (401, Some(204), Ok(())),
            (401, Some(401), Err(Error::Verification)),
            (403, None, Err(Error::Refused)),
            (429, None, Err(Error::RateLimited)),
            (503, None, Err(Error::Unreachable)),
        ] {
            let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", server.local_addr().unwrap());
            let client = Client::builder().no_proxy().build().unwrap();
            let slot = Mutex::new(Some(Token {
                value: "old".into(),
                issued: Instant::now(),
            }));
            let change = apply(
                &client,
                &url,
                &slot,
                Change::RemoveCape,
                || true,
                async || {
                    assert!(retry.is_some());
                    Ok("new".to_owned())
                },
            );
            let serve = async {
                let (headers, _) = respond(&server, status, "").await;
                assert!(headers.contains("authorization: bearer old"));
                if let Some(status) = retry {
                    let (headers, _) = respond(&server, status, "").await;
                    assert!(headers.contains("authorization: bearer new"));
                }
            };
            let (result, _) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(change, serve) })
                .await
                .unwrap();
            assert_eq!(result, expected);
            assert_eq!(slot.lock().await.is_none(), retry == Some(401));
        }
    }

    #[tokio::test]
    async fn account_removal_during_verification_prevents_the_write() {
        let sessions = Sessions::default();
        let account = Uuid::nil();
        let slot = sessions.slot(account);
        let result = apply(
            &Client::new(),
            "invalid",
            &slot,
            Change::RemoveEars,
            || sessions.current(account, &slot),
            async || {
                sessions.forget(account);
                Ok("discard".to_owned())
            },
        )
        .await;
        assert_eq!(result, Err(Error::NeedsLogin));
        assert!(slot.lock().await.is_none());
    }

    #[tokio::test]
    async fn failed_verification_stops_before_the_write() {
        let denied = r#"{"success":false,"token":"ignored"}"#;
        let missing = r#"{"success":true,"token":""}"#;
        for (join, replies, expected) in [
            (Ok(()), vec![(429, "")], Error::RateLimited),
            (Ok(()), vec![(200, r#"{"success":false,"serverId":"ignored"}"#)], Error::Verification),
            (Err(Error::NeedsLogin), vec![(200, CHALLENGE)], Error::NeedsLogin),
            (Ok(()), vec![(200, CHALLENGE), (200, denied)], Error::Verification),
            (Ok(()), vec![(200, CHALLENGE), (200, missing)], Error::Verification),
            (Ok(()), vec![(200, CHALLENGE), (200, SESSION), (200, denied)], Error::Refused),
            (Ok(()), vec![(200, CHALLENGE), (200, SESSION), (422, "")], Error::Refused),
            (Ok(()), vec![(200, CHALLENGE), (200, SESSION), (200, "<html>")], Error::Unreachable),
        ] {
            assert_eq!(run(Change::RemoveCape, join, &replies).await.0, Err(expected));
        }
    }
}
