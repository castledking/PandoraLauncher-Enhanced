//! A ZIP file with what somebody needs to look into a problem with the launcher.
//!
//! It's made to be handed to other people, so nothing that signs in to anything goes in, and what
//! can say who the user is comes out: names of accounts, the computer's username and the proxy.

use std::{
    fmt::Write as _,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

use once_cell::sync::Lazy;
use regex::Regex;
use schema::backend_config::{BackendConfig, LaunchHooks};
use zip::{ZipWriter, write::SimpleFileOptions};

use crate::{BackendState, directories::LauncherDirectories, log_reader};

/// The end of a log is what matters, and a launcher left open for weeks writes a lot of it.
const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;
const PANIC_REPORTS: usize = 5;

/// What the launcher knows that isn't in a file of its own.
pub struct DebugInfo {
    pub config: BackendConfig,
    pub account_names: Vec<String>,
    pub instances: Vec<String>,
}

impl BackendState {
    pub fn debug_info(&self) -> DebugInfo {
        DebugInfo {
            config: self.config.lock().get().clone(),
            account_names: self
                .account_info
                .write()
                .get()
                .accounts
                .values()
                .map(|account| account.username.to_string())
                .collect(),
            instances: self
                .instance_state
                .write()
                .instances
                .iter_mut()
                .map(|instance| {
                    let configuration = instance.configuration.get();
                    let kind = if configuration.server.is_some() {
                        "server"
                    } else {
                        "instance"
                    };
                    let mut line = format!("{kind}: {} {:?}", configuration.minecraft_version, configuration.loader);
                    if let Some(version) = configuration.preferred_loader_version {
                        _ = write!(line, " {version}");
                    }
                    if configuration.sandbox {
                        line.push_str(", sandboxed");
                    }
                    line
                })
                .collect(),
        }
    }
}

pub fn write(info: DebugInfo, directories: &LauncherDirectories, output: &Path) -> std::io::Result<()> {
    let root = &directories.root_launcher_dir;
    let redact = |text: &str| redact(text, &info.account_names);

    let mut files = vec![
        ("system.txt".to_string(), system()),
        ("instances.txt".to_string(), info.instances.join("\n")),
        (
            "config.json".to_string(),
            redact(&serde_json::to_string_pretty(&without_private_parts(info.config.clone()))?),
        ),
    ];
    for name in ["interface.json", "launcher.log", "launcher.log.old"] {
        if let Some(text) = read_end(&root.join(name)) {
            files.push((name.to_string(), redact(&text)));
        }
    }

    let mut reports = std::fs::read_dir(root.join("panic-reports"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect::<Vec<_>>();
    reports.sort();
    for (_, path) in reports.into_iter().rev().take(PANIC_REPORTS) {
        if let Some(text) = read_end(&path) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            files.push((format!("panic-reports/{name}"), redact(&text)));
        }
    }

    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in files {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(text.as_bytes())?;
    }
    std::fs::write(output, zip.finish()?.into_inner())
}

/// What the user typed in to reach their proxy, run their own commands and set up servers, none of
/// which says anything about the launcher beyond that it's in use.
fn without_private_parts(mut config: BackendConfig) -> BackendConfig {
    let hide = |text: &str| if text.trim().is_empty() { "" } else { "*****" };

    config.proxy.host = hide(&config.proxy.host).into();
    config.proxy.username = hide(&config.proxy.username).into();
    config.launch_hooks = LaunchHooks {
        pre_launch: hide(&config.launch_hooks.pre_launch).into(),
        wrapper: hide(&config.launch_hooks.wrapper).into(),
        post_exit: hide(&config.launch_hooks.post_exit).into(),
    };
    config.server_defaults.players.clear();
    config
}

fn redact(text: &str, account_names: &[String]) -> String {
    static SECRETS: Lazy<[(Regex, &str); 3]> = Lazy::new(|| {
        [
            (
                Regex::new(r#"(?i)((?:access|refresh|id|session|auth)[_-]?token|password|secret|api[_-]?key|authorization)(["']?\s*[:=]\s*["']?)(?:bearer\s+)?[^\s"',;&}]+"#)
                    .unwrap(),
                "$1$2*****",
            ),
            (Regex::new(r"(?i)bearer\s+[A-Za-z0-9._~+/=-]{8,}").unwrap(), "Bearer *****"),
            (Regex::new(r"://[^/\s:@]+:[^/\s@]+@").unwrap(), "://*****@"),
        ]
    });

    let mut redacted = log_reader::replace(text).into_owned();
    for (secret, replacement) in &*SECRETS {
        redacted = secret.replace_all(&redacted, *replacement).into_owned();
    }

    let computer_user = ["USER", "USERNAME"].into_iter().find_map(|name| std::env::var(name).ok());
    for name in account_names.iter().chain(&computer_user) {
        // Too short to be told apart from the rest of the text
        if name.len() < 3 {
            continue;
        }
        let name = Regex::new(&format!(r"(?i)\b{}\b", regex::escape(name))).unwrap();
        redacted = name.replace_all(&redacted, "*****").into_owned();
    }
    redacted
}

fn read_end(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(MAX_LOG_BYTES))).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn system() -> String {
    let os = os_info::get();
    let mut text = String::new();
    let mut line = |name: &str, value: String| _ = writeln!(text, "{name}: {value}");

    line("Launcher", option_env!("PANDORA_RELEASE_VERSION").unwrap_or("development build").into());
    line("System", os.to_string());
    line("Architecture", std::env::consts::ARCH.into());
    if let Ok(cores) = std::thread::available_parallelism() {
        line("Processor threads", cores.to_string());
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(kernel) = std::fs::read_to_string("/proc/sys/kernel/osrelease") {
            line("Kernel", kernel.trim().into());
        }
        if let Some(memory) = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|info| info.lines().next().map(|total| total.replace("MemTotal:", "").trim().to_string()))
        {
            line("Memory", memory);
        }
        for name in ["XDG_SESSION_TYPE", "XDG_CURRENT_DESKTOP", "FLATPAK_ID"] {
            if let Ok(value) = std::env::var(name) {
                line(name, value);
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use schema::backend_config::{ProxyConfig, ServerDefaultPlayer};

    use super::*;

    #[test]
    fn hides_who_the_user_is_and_what_signs_them_in() {
        let names = ["CoolPlayer".to_string(), "ab".to_string()];

        for (text, expected) in [
            ("Login of coolplayer worked", "Login of ***** worked"),
            ("CoolPlayers.txt about", "CoolPlayers.txt about"),
            (r#"{"access_token": "ey.abc", "id": 5}"#, r#"{"access_token": "*****", "id": 5}"#),
            ("refreshToken=abc123&x=1", "refreshToken=*****&x=1"),
            ("Authorization: Bearer abc.def", "Authorization: *****"),
            ("sent bearer abcdefghij to it", "sent Bearer ***** to it"),
            ("via http://me:hunter2@proxy:80/", "via http://*****@proxy:80/"),
            ("/home/someone/packs", "/home/*****/packs"),
        ] {
            assert_eq!(redact(text, &names), expected);
        }
    }

    #[test]
    fn the_file_has_the_logs_but_no_private_settings() {
        let root: PathBuf = std::env::temp_dir().join(format!("pandora-debug-info-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("panic-reports")).unwrap();
        std::fs::write(root.join("launcher.log"), "Started for CoolPlayer").unwrap();
        std::fs::write(root.join("accounts.json"), "CoolPlayer").unwrap();
        std::fs::write(root.join("credentials"), "token-in-a-file").unwrap();
        std::fs::write(root.join("panic-reports/panic-1.log"), "it broke").unwrap();
        let info = DebugInfo {
            config: BackendConfig {
                proxy: ProxyConfig {
                    enabled: true,
                    host: "proxy.example".into(),
                    username: "proxy-user".into(),
                    ..Default::default()
                },
                launch_hooks: LaunchHooks {
                    post_exit: "curl https://hooks.example/private".into(),
                    ..Default::default()
                },
                server_defaults: schema::backend_config::ServerDefaults {
                    players: vec![ServerDefaultPlayer::new("Friend".into(), None)],
                    enable_whitelist: true,
                },
                ..Default::default()
            },
            account_names: vec!["CoolPlayer".into()],
            instances: vec!["instance: 1.21.1 Fabric".into()],
        };
        let output = root.join("debug.zip");

        write(info, &LauncherDirectories::new(root.clone().into()), &output).unwrap();

        let mut zip = zip::ZipArchive::new(std::fs::File::open(&output).unwrap()).unwrap();
        let mut everything = String::new();
        let mut names = Vec::new();
        for index in 0..zip.len() {
            let mut file = zip.by_index(index).unwrap();
            names.push(file.name().to_string());
            file.read_to_string(&mut everything).unwrap();
        }
        _ = std::fs::remove_dir_all(&root);

        names.sort();
        assert_eq!(
            names,
            [
                "config.json",
                "instances.txt",
                "launcher.log",
                "panic-reports/panic-1.log",
                "system.txt"
            ]
        );
        for wanted in ["Started for *****", "it broke", "1.21.1 Fabric", "enable_whitelist"] {
            assert!(everything.contains(wanted), "{wanted} is missing:\n{everything}");
        }
        for private in [
            "CoolPlayer",
            "proxy.example",
            "proxy-user",
            "hooks.example",
            "Friend",
            "token-in-a-file",
        ] {
            assert!(!everything.contains(private), "{private} is in there:\n{everything}");
        }
    }
}
