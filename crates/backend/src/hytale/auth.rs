//! Interactive server authentication stays inside the official server. Only a short-lived
//! user code is shown separately, so Copy Log and console replay never include the prompt.
use std::{
    borrow::Cow,
    sync::LazyLock,
    time::{Duration, Instant},
};

use bridge::hytale::HytaleDeviceCode;
use regex::Regex;

const MAX_WAIT: Duration = Duration::from_secs(900);

fn plain(text: &str) -> Cow<'_, str> {
    static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*m").unwrap());
    ANSI.replace_all(text, "")
}

#[derive(Default)]
pub(super) struct DeviceLogin {
    deadline: Option<Instant>,
    pub(super) code: Option<HytaleDeviceCode>,
}

impl DeviceLogin {
    /// Called only after a successful write to this process's stdin.
    pub(super) fn command(&mut self, command: &str, now: Instant) -> bool {
        let command = command.strip_prefix('/').unwrap_or(command).to_ascii_lowercase();
        let words: Vec<_> = command.split_ascii_whitespace().collect();
        match words.as_slice() {
            ["auth", "login", "device"] => {
                self.deadline = Some(now + MAX_WAIT);
                self.code.take().is_some()
            },
            ["auth", "cancel" | "logout"] => self.clear(),
            _ => false,
        }
    }

    fn clear(&mut self) -> bool {
        self.deadline = None;
        self.code.take().is_some()
    }

    pub(super) fn expire(&mut self, now: Instant) -> bool {
        self.deadline.is_some_and(|deadline| deadline <= now) && self.clear()
    }

    /// Only accept a prompt after a local login request. Never navigate to links from
    /// output or let subsequent lines replace a code the owner is already seeing.
    pub(super) fn observe(&mut self, text: &str, now: Instant) -> bool {
        if self.deadline.is_none() {
            return false;
        }
        if self.expire(now) {
            return true;
        }
        static PROMPT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"(?i)^\s*(?:\[[^\]]+\]\s*)*",
                r"(?:Enter code:\s*|(?:Or visit:\s*)?https://accounts\.hytale\.com/device\?user_code=)",
                r"([a-z0-9-]{6,24})\s*$",
            ))
            .unwrap()
        });
        let line = plain(text);
        if self.code.is_none()
            && let Some(captures) = PROMPT.captures(&line)
        {
            self.code = Some(HytaleDeviceCode(captures[1].into()));
            return true;
        }
        let lower = line.to_ascii_lowercase();
        if [
            "authentication successful",
            "authentication failed",
            "authentication cancelled",
            "authentication canceled",
            "authorization expired",
            "device code expired",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
        {
            return self.clear();
        }
        false
    }
}

/// Cover both server output and the launcher's own command echoes. Drop the whole line
/// when it contains an authorization field, including JSON, CLI flags and device links.
pub(super) fn sensitive(text: &str) -> bool {
    static SECRET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)enter\s+code\s*:",
            r#"|(?:user|device)[_-]?code["']?\s*[:=]"#,
            r#"|(?:session|identity|access|refresh)[_-]?token["']?(?:\s*[:=]|\s+)"#,
            r"|\bbearer\s+\S+|\beyJ[\w-]+\.[\w-]+\.[\w-]+",
        ))
        .unwrap()
    });
    SECRET.is_match(&plain(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_require_a_local_request_and_are_scoped_to_the_process() {
        let now = Instant::now();
        let mut login = DeviceLogin::default();
        let line = "[INFO] Enter code: ABCD-1234";
        assert!(!login.observe(line, now));
        login.command("/auth login device", now);
        assert!(!login.observe("<player> Enter code: BAD0-0000", now));
        assert!(login.observe(line, now));
        assert!(!login.observe("Enter code: ABCD-0000", now));
        assert_eq!(login.code.as_ref().unwrap().0.as_ref(), "ABCD-1234");
        assert!(!format!("{:?}", login.code).contains("ABCD"));
        assert!(login.observe("Authentication successful! Mode: OAUTH_DEVICE", now));
        assert!(login.code.is_none());
        assert!(!login.observe(line, now));
    }

    #[test]
    fn color_formatting_does_not_expose_the_prompt_in_history() {
        let mut login = DeviceLogin::default();
        let now = Instant::now();
        login.command("/auth login device", now);
        let prompt = "[INFO] Enter \x1b[32mcode:\x1b[0m TEST-1234";
        assert!(login.observe(prompt, now));
        assert!(sensitive(prompt));
        assert!(sensitive("user_code\x1b[0m=TEST-1234"));
    }

    #[test]
    fn cancel_timeout_and_logout_discard_prompts() {
        let now = Instant::now();
        let mut login = DeviceLogin::default();
        for end in ["auth cancel", "/auth logout", "timeout"] {
            login.command("auth login device", now);
            assert!(login.observe("Or visit: https://accounts.hytale.com/device?user_code=TEST-1234", now));
            if end == "timeout" {
                assert!(login.expire(now + MAX_WAIT));
            } else {
                assert!(login.command(end, now));
            }
            assert!(login.code.is_none());
        }
    }

    #[test]
    fn private_lines_are_filtered_without_hiding_status_or_commands() {
        for line in [
            "Enter code: ABCD-1234",
            "https://accounts.hytale.com/device?user_code=ABCD-1234",
            r#"{"refresh_token":"private"}"#,
            "--identity-token value",
            "sessionToken: private",
            "Authorization: Bearer private",
            "device_code=private",
            "access_token=private",
            "eyJtoken.value.signature",
        ] {
            assert!(sensitive(line), "{line}");
        }
        for line in [
            "/auth login device",
            "/auth status",
            "Authentication successful!",
            "Server started",
        ] {
            assert!(!sensitive(line));
        }
    }
}
