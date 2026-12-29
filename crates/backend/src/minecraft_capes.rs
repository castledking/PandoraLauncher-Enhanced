//! Change a MinecraftCapes texture using the service's server verification flow.
//! Only Mojang receives the Minecraft access token. The scoped MinecraftCapes token
//! lives for a single operation and is never stored, logged or sent to the UI.

use bridge::capes::{MinecraftCapesChange as Change, MinecraftCapesError as Error};
use reqwest::{Client, RequestBuilder, Response, StatusCode, header::ACCEPT, multipart};
use serde::Deserialize;
use uuid::Uuid;

use crate::BackendState;

const ACCOUNT: &str = "https://api.minecraftcapes.net/api/account";

impl BackendState {
    pub async fn change_minecraft_capes(&self, account: Uuid, change: Change) -> Result<(), Error> {
        {
            let accounts = self.account_info.read();
            let accounts = accounts.get_ref();
            if accounts.selected_account != Some(account) || accounts.accounts.get(&account).is_none_or(|a| a.offline) {
                return Err(Error::NeedsLogin);
            }
        }
        let (profile, access_token) = self.noninteractive_login_flow(account).await.ok_or(Error::NeedsLogin)?;
        if profile.id != account {
            return Err(Error::NeedsLogin);
        }
        let client = self.http_client_provider.client();
        apply(&client, ACCOUNT, &profile.name, change, async |server_id| {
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

async fn apply(
    client: &Client,
    account_url: &str,
    username: &str,
    change: Change,
    join: impl AsyncFnOnce(&str) -> Result<(), Error>,
) -> Result<(), Error> {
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
    let token = session
        .token
        .filter(|token| session.success && !token.trim().is_empty())
        .ok_or(Error::Verification)?;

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
        Change::Cape(file) => upload("cape", "png", &file),
        Change::AnimatedCape(file) => upload("cape", "gif", &file),
        Change::Ears(file) => upload("ears", "png", &file),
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
        let change = apply(&client, &url, "Example", change, async |id| {
            assert_eq!(id, "challenge-42");
            join
        });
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
    async fn verifies_before_each_change_and_only_sends_the_scoped_token_with_the_change() {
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
