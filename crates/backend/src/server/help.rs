//! What the console needs to complete commands: a server's own `help`, asked for without it showing,
//! and the names of its players and of what its version and mods have.
use std::{
    collections::BTreeSet,
    io::Read,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use bridge::{
    instance::InstanceID,
    message::{LogSource, ServerNames},
};
use rc_zip_sync::ReadZip;

use super::{strip_ansi_escapes, write_command};
use crate::BackendState;

/// The answer is over when nothing has come for this long.
const QUIET: Duration = Duration::from_millis(150);
/// How long a server gets to answer at all.
const ANSWER: Duration = Duration::from_secs(2);
const HORIZON_VERSION: &str = "26.3";

/// An answer being waited for, whose lines are kept off the console.
pub(crate) struct Asking {
    /// Empty for the initial list of all commands.
    command: Option<String>,
    lines: Vec<String>,
    /// When the last of it came, if any has.
    last: Option<Instant>,
}

impl Asking {
    fn new(about: &str) -> Self {
        Self {
            command: about.split_whitespace().next().map(str::to_owned),
            lines: Vec::new(),
            last: None,
        }
    }

    /// Only consume usage lines. Diagnostics have no request ID and can belong to a command
    /// the player entered while help was pending. They must not start the quiet timer either.
    pub(super) fn take(&mut self, line: &str) -> bool {
        let line = strip_ansi_escapes(line);
        let Some(usage) = line.strip_prefix('/') else {
            return false;
        };
        if !usage.starts_with(|c: char| c.is_alphanumeric())
            || usage.contains("<--[HERE]")
            || usage.contains("Unknown command")
            || self.command.as_deref().is_some_and(|name| usage.split_whitespace().next() != Some(name))
        {
            return false;
        }
        self.lines.push(line.into_owned());
        self.last = Some(Instant::now());
        true
    }
}

impl BackendState {
    /// The lines of `help`, or of `help` about the start of a command.
    pub(crate) async fn ask_server_help(self: &Arc<Self>, id: InstanceID, about: &str) -> Vec<String> {
        let plugins = {
            let state = self.instance_state.read();
            let server = state
                .instances
                .get(id)
                .and_then(|instance| instance.configuration.get_ref().server.as_ref());
            server.is_some_and(|server| server.platform.uses_plugins())
        };
        if !self.is_server_running(id) || about.contains(['\n', '\r']) {
            return Vec::new();
        }
        // Bukkit's own is in pages, and says nothing about arguments
        let help = if plugins { "minecraft:help" } else { "help" };
        let started = self.servers.console(id, |console| {
            let free = console.asking.is_none();
            if free {
                console.asking = Some(Asking::new(about));
            }
            free
        });
        if !started {
            return Vec::new();
        }
        self.servers
            .with(id, |server| write_command(&mut server.stdin, format!("{help} {about}").trim()));
        let asked = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_millis(25)).await;
            let over = self.servers.console(id, |console| {
                console.asking.as_ref().is_none_or(|asking| {
                    let answered = asking.last.is_some_and(|last| last.elapsed() > QUIET);
                    answered || asked.elapsed() > ANSWER
                })
            });
            if over {
                break;
            }
        }
        self.servers
            .console(id, |console| console.asking.take())
            .map_or_else(Vec::new, |asking| asking.lines)
    }

    /// The names a server's commands take, from its files.
    pub(crate) fn server_names(&self, source: &LogSource) -> ServerNames {
        let (dir, version) = match source {
            LogSource::Instance(id) => {
                let state = self.instance_state.read();
                let Some(instance) = state.instances.get(*id) else {
                    return ServerNames::default();
                };
                let version = instance.configuration.get_ref().minecraft_version.to_string();
                (instance.dot_minecraft_path.clone(), version)
            },
            LogSource::Folder(dir) => (dir.clone(), HORIZON_VERSION.to_owned()),
        };
        let mut found = Found::default();
        found.game(&self.directories.libraries_dir, &dir, &version);
        // Skyline sorts Java mods into folders such as `mods-java-fabric-1.21.1`
        let folders = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|entry| entry.file_name());
        for folder in folders.filter(|name| name == "plugins" || name.to_string_lossy().starts_with("mods")) {
            for entry in std::fs::read_dir(dir.join(folder)).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|extension| extension == "jar")
                    && let Ok(jar) = std::fs::File::open(&path)
                {
                    found.jar(&jar);
                }
            }
        }
        found.names(players(&dir))
    }
}

/// Everyone who has been on the server or is on one of its lists.
fn players(dir: &Path) -> Vec<String> {
    #[derive(serde::Deserialize)]
    struct Player {
        name: String,
    }
    let mut players = BTreeSet::new();
    for file in ["usercache.json", "whitelist.json", "ops.json"] {
        let listed: Vec<Player> = std::fs::read(dir.join(file))
            .ok()
            .and_then(|list| serde_json::from_slice(&list).ok())
            .unwrap_or_default();
        players.extend(listed.into_iter().map(|player| player.name));
    }
    players.into_iter().collect()
}

/// IDs, as the game's and the mods' own English texts have them.
#[derive(Default)]
struct Found {
    items: BTreeSet<String>,
    blocks: BTreeSet<String>,
    entities: BTreeSet<String>,
    effects: BTreeSet<String>,
    enchantments: BTreeSet<String>,
    biomes: BTreeSet<String>,
}

impl Found {
    fn game(&mut self, libraries: &Path, dir: &Path, version: &str) {
        // The client's, when Pandora has it, or else the server's, which each platform names its own way
        let client = libraries.join(format!("net/minecraft/{version}/minecraft-client-{version}.jar"));
        let unpacked = std::fs::read_dir(dir.join("versions").join(version)).into_iter().flatten().flatten();
        let unpacked = unpacked
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "jar"));
        for jar in std::iter::once(client).chain(unpacked).chain([dir.join("server.jar")]) {
            if let Ok(jar) = std::fs::File::open(jar) {
                self.jar(&jar);
            }
            if !self.items.is_empty() {
                return;
            }
        }
        // Horizon's servers have the game's files beside them, in the launcher's folder
        let prepared = dir.ancestors().nth(2).map(|launcher| {
            launcher.join(format!(
                "server-runtime/game-files/horizon-client/{version}/assets/minecraft/lang/en_us.json"
            ))
        });
        if let Some(texts) = prepared.and_then(|texts| std::fs::read(texts).ok()) {
            self.texts(&texts);
        }
    }

    fn jar(&mut self, jar: &std::fs::File) {
        let Ok(archive) = jar.read_zip() else {
            return;
        };
        for entry in archive.entries() {
            let name = entry.name.as_str();
            if name.starts_with("assets/") && name.ends_with("/lang/en_us.json") {
                let mut texts = Vec::new();
                // No texts are anywhere near this long
                if entry.reader().take(32 << 20).read_to_end(&mut texts).is_ok() {
                    self.texts(&texts);
                }
            }
        }
    }

    fn texts(&mut self, texts: &[u8]) {
        let Ok(texts) = serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(texts) else {
            return;
        };
        for key in texts.keys() {
            // `item.create.wrench`, and not what's under it, such as a line of its tooltip
            let mut parts = key.split('.');
            let (Some(kind), Some(space), Some(path), None) = (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let id = format!("{space}:{path}");
            match kind {
                "item" => _ = self.items.insert(id),
                "block" => {
                    self.items.insert(id.clone());
                    self.blocks.insert(id);
                },
                "entity" => _ = self.entities.insert(id),
                "effect" => _ = self.effects.insert(id),
                "enchantment" => _ = self.enchantments.insert(id),
                "biome" => _ = self.biomes.insert(id),
                _ => {},
            }
        }
    }

    fn names(self, players: Vec<String>) -> ServerNames {
        let list = |names: BTreeSet<String>| names.into_iter().collect();
        ServerNames {
            players,
            items: list(self.items),
            blocks: list(self.blocks),
            entities: list(self.entities),
            effects: list(self.effects),
            enchantments: list(self.enchantments),
            biomes: list(self.biomes),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::ServerConsole;
    use bridge::{game_output::GameOutputLogLevel, message::GameOutputMsg};

    #[test]
    fn command_list_keeps_usage_and_aliases_only() {
        let mut asking = Asking::new("");
        assert!(!asking.take("/typo<--[HERE]"));
        assert!(!asking.take("Unknown command"));
        assert!(asking.take("/tp -> teleport"));
        assert!(asking.take("\x1b[32m/give <targets> <item>\x1b[0m"));
        assert_eq!(asking.lines, ["/tp -> teleport", "/give <targets> <item>"]);
    }

    #[test]
    fn command_errors_reach_live_console_and_history_during_completion() {
        let (sender, mut live) = tokio::sync::mpsc::unbounded_channel();
        let mut console = ServerConsole {
            asking: Some(Asking::new("give Alex")),
            subscribers: vec![sender],
            ..Default::default()
        };
        let message = |text: &str, level| GameOutputMsg {
            time: 0,
            level,
            text: Arc::new([Arc::from(text)]),
        };
        let unrelated = [
            ("Unknown command", GameOutputLogLevel::Info),
            ("\x1b[31mUnknown command\x1b[0m", GameOutputLogLevel::Info),
            ("/give typo<--[HERE]", GameOutputLogLevel::Info),
            ("/giveaway <player>", GameOutputLogLevel::Info),
            ("<Alex> Unknown command", GameOutputLogLevel::Info),
            ("/give failed", GameOutputLogLevel::Error),
        ];
        for (line, level) in unrelated {
            console.server_output(message(line, level));
            assert_eq!(live.try_recv().unwrap().text[0].as_ref(), line);
            assert_eq!(console.history.back().unwrap().text[0].as_ref(), line);
        }
        assert!(console.asking.as_ref().unwrap().last.is_none());
        console.server_output(message("/give <targets> <item>", GameOutputLogLevel::Info));
        assert!(live.try_recv().is_err());
        assert_eq!(console.history.len(), unrelated.len());
        assert_eq!(console.asking.unwrap().lines, ["/give <targets> <item>"]);
    }
}
