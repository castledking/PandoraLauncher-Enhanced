//! Interactive server authentication stays inside the official server. Only a short-lived
//! user code is shown separately, so Copy Log and console replay never include the prompt.
use std::{
    borrow::Cow,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use bridge::hytale::HytaleDeviceCode;
use regex::Regex;

/// How long a prompt may wait before the server says when its code expires.
const MAX_WAIT: Duration = Duration::from_secs(900);
/// The longest expiry taken from the server's `Waiting for authorization (expires in N seconds)`.
/// The official server said 600 on 2026-12-11.
const MAX_EXPIRY_SECONDS: u64 = 3600;

/// Where codes are entered when the server's `Visit:` line was missed. The server prints the page
/// Hytale's OAuth service names in its reply (`verification_uri`); on 2026-12-11 it began
/// `https://oauth.accounts.hytale.com/oauth2/device/v`, the standard device verification path.
const DEFAULT_DEVICE_PAGE: &str = "https://oauth.accounts.hytale.com/oauth2/device/verify";

/// The hosts a device page may be on. A `Visit:` line naming anything else, which a mod could
/// print, is ignored rather than opened.
const DEVICE_PAGE_HOSTS: [&str; 2] = ["oauth.accounts.hytale.com", "accounts.hytale.com"];

fn plain(text: &str) -> Cow<'_, str> {
    static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*m").unwrap());
    ANSI.replace_all(text, "")
}

/// `url` if it's a plain https page on one of [`DEVICE_PAGE_HOSTS`]. A query or fragment could
/// carry a code into the browser's history, so a page with either is refused too.
pub(super) fn device_page(url: &str) -> Option<Arc<str>> {
    let url = url::Url::parse(url).ok()?;
    let plain = url.scheme() == "https"
        && url.host_str().is_some_and(|host| DEVICE_PAGE_HOSTS.contains(&host))
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    plain.then(|| url.as_str().into())
}

#[derive(Default)]
pub(super) struct DeviceLogin {
    deadline: Option<Instant>,
    /// From the server's `Visit:` line, which comes just before the code.
    page: Option<Arc<str>>,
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
                self.page = None;
                self.code.take().is_some()
            },
            ["auth", "cancel" | "logout"] => self.clear(),
            _ => false,
        }
    }

    fn clear(&mut self) -> bool {
        self.deadline = None;
        self.page = None;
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
                r"(?:Enter code:\s*|(?:Or visit:\s*)?https://(?:oauth\.)?accounts\.hytale\.com/\S*?[?&]user_code=)",
                r"([a-z0-9-]{6,24})\s*$",
            ))
            .unwrap()
        });
        static VISIT: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)^\s*(?:\[[^\]]+\]\s*)*Visit:\s*(\S+)\s*$").unwrap());
        static EXPIRES: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)waiting for authorization \(expires in (\d+) seconds?\)").unwrap());
        let line = plain(text);
        if let Some(captures) = VISIT.captures(&line)
            && let Some(page) = device_page(&captures[1])
        {
            self.page = Some(page.clone());
            return match &mut self.code {
                Some(code) if code.page != page => {
                    code.page = page;
                    true
                },
                _ => false,
            };
        }
        if self.code.is_none()
            && let Some(captures) = PROMPT.captures(&line)
        {
            self.code = Some(HytaleDeviceCode {
                code: captures[1].into(),
                page: self.page.clone().unwrap_or_else(|| DEFAULT_DEVICE_PAGE.into()),
            });
            return true;
        }
        if self.code.is_some()
            && let Some(captures) = EXPIRES.captures(&line)
            && let Ok(seconds) = captures[1].parse::<u64>()
        {
            self.deadline = Some(now + Duration::from_secs(seconds.min(MAX_EXPIRY_SECONDS)));
            return false;
        }
        let lower = line.to_ascii_lowercase();
        if [
            "authentication successful",
            "authentication failed",
            "authentication cancelled",
            "authentication canceled",
            "authorization expired",
            "device code expired",
            "login flow cancelled",
            // The code is used up once the server asks which profile to sign in as
            "multiple profiles available",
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
            r"|picked up (?:java_tool_options|jdk_java_options|_java_options):",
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
        assert_eq!(login.code.as_ref().unwrap().code.as_ref(), "ABCD-1234");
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

    /// What the official server printed on 2026-12-11, with the code and page made up.
    const OFFICIAL_PROMPT: [&str; 7] = [
        "[2026/12/11 22:57:40   INFO]          [AbstractCommand] ===========================",
        "[2026/12/11 22:57:40   INFO]          [AbstractCommand] DEVICE AUTHORIZATION",
        "[2026/12/11 22:57:40   INFO]          [AbstractCommand] Visit: https://oauth.accounts.hytale.com/oauth2/device/check",
        "[2026/12/11 22:57:40   INFO]          [AbstractCommand] Enter code: aBc3dEf7",
        "[2026/12/11 22:57:40   INFO]          [AbstractCommand] Or visit: https://oauth.accounts.hytale.com/oauth2/device/check?user_code=aBc3dEf7",
        "[2026/12/11 22:57:40   INFO]          [AbstractCommand] ===========================",
        "[2026/12/11 22:57:40   INFO]          [AbstractCommand] Waiting for authorization (expires in 600 seconds)...",
    ];

    #[test]
    fn the_official_prompt_gives_the_code_its_page_and_its_expiry() {
        let now = Instant::now();
        let mut login = DeviceLogin::default();
        login.command("/auth login device", now);
        for line in OFFICIAL_PROMPT {
            login.observe(line, now);
        }
        let code = login.code.clone().unwrap();
        assert_eq!(code.code.as_ref(), "aBc3dEf7");
        assert_eq!(code.page.as_ref(), "https://oauth.accounts.hytale.com/oauth2/device/check");
        assert!(!format!("{code:?}").contains("aBc3dEf7"));

        // Gone when the server's 600 seconds are up, not Pandora's longer wait
        assert!(!login.expire(now + Duration::from_secs(599)));
        assert!(login.expire(now + Duration::from_secs(600)));
        assert!(login.code.is_none());
    }

    #[test]
    fn only_hytale_account_pages_are_offered() {
        for page in [
            "https://oauth.accounts.hytale.com/oauth2/device/verify",
            "https://accounts.hytale.com/device",
        ] {
            assert_eq!(device_page(page).as_deref(), Some(page));
        }
        for page in [
            "http://oauth.accounts.hytale.com/oauth2/device/verify",
            "https://oauth.accounts.hytale.com.example.com/device",
            "https://evil.example/oauth.accounts.hytale.com",
            "https://user@accounts.hytale.com/device",
            "https://accounts.hytale.com:8443/device",
            "https://accounts.hytale.com/device?user_code=ABCD-1234",
            "https://accounts.hytale.com/device#ABCD-1234",
            "not a url",
        ] {
            assert_eq!(device_page(page), None, "{page}");
        }

        // A page the server didn't name, or one on another site, falls back to Hytale's
        let now = Instant::now();
        let mut login = DeviceLogin::default();
        login.command("/auth login device", now);
        assert!(!login.observe("Visit: https://evil.example/device", now));
        assert!(login.observe("Enter code: ABCD-1234", now));
        assert_eq!(login.code.as_ref().unwrap().page.as_ref(), DEFAULT_DEVICE_PAGE);
    }

    #[test]
    fn profile_selection_and_a_cancel_from_elsewhere_use_up_the_code() {
        let now = Instant::now();
        for line in [
            "[AbstractCommand] Multiple profiles available. Use \"/auth select <number>\" to choose:",
            "[AbstractCommand] Active login flow cancelled.",
        ] {
            let mut login = DeviceLogin::default();
            login.command("/auth login device", now);
            assert!(login.observe("Enter code: ABCD-1234", now));
            assert!(login.observe(line, now), "{line}");
            assert!(login.code.is_none());
        }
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
            "Picked up JAVA_TOOL_OPTIONS: -Djavax.net.ssl.trustStorePassword=private",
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
