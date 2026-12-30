//! What the console needs to complete commands: a server's own `help`, asked for without it showing,
//! and the names of its players and of what its version and mods have.
use std::{
    collections::BTreeSet,
    io::Read,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use bridge::{instance::InstanceID, message::ServerNames};
use rc_zip_sync::ReadZip;

use super::write_command;
use crate::BackendState;

/// The answer is over when nothing has come for this long.
const QUIET: Duration = Duration::from_millis(150);
/// How long a server gets to answer at all.
const ANSWER: Duration = Duration::from_secs(2);

/// An answer being waited for, whose lines are kept off the console.
pub(crate) struct Asking {
    lines: Vec<String>,
    /// When the last of it came, if any has.
    last: Option<Instant>,
}

impl Asking {
    pub fn new() -> Self {
        Self {
            lines: Vec::new(),
            last: None,
        }
    }

    /// Takes a line that belongs to the answer.
    pub fn take(&mut self, line: &str) -> bool {
        let usage = line.starts_with('/');
        // Paper gives it a colour
        let nothing = line.contains("Unknown command") || line.contains("<--[HERE]");
        // Others, such as WorldEdit's `//set`, can't be sent from the console
        if usage && line[1..].starts_with(|c: char| c.is_alphanumeric()) {
            self.lines.push(line.to_owned());
        }
        if usage || nothing {
            self.last = Some(Instant::now());
        }
        usage || nothing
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
                console.asking = Some(Asking::new());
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
    pub(crate) fn server_names(&self, id: InstanceID) -> ServerNames {
        let (dir, version) = {
            let state = self.instance_state.read();
            let Some(instance) = state.instances.get(id) else {
                return ServerNames::default();
            };
            let version = instance.configuration.get_ref().minecraft_version.to_string();
            (instance.dot_minecraft_path.clone(), version)
        };
        let mut found = Found::default();
        found.game(&self.directories.libraries_dir, &dir, &version);
        for folder in ["mods", "plugins"] {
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
