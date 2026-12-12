//! The server's own `config.json`, and the public details in it that Pandora edits.
//!
//! The server reads the file when it starts and writes it back when it stops, keeping only the keys
//! it knows; it fills in defaults for any it doesn't find, so a server that has never run has no
//! file at all. Everything else in the file is kept exactly as it was: each top-level value is
//! carried through as raw text, and only the keys being changed are written anew.
//!
//! The same file turns mods on and off: `Mods` maps each mod's `Group:Name` to its settings, and
//! `DefaultModsEnabled` covers the mods it doesn't name. There's one file per server, so a switch
//! applies to every world.

use std::{collections::HashMap, io::ErrorKind, path::Path};

use bridge::hytale::{HytaleConfigRevision, HytalePropertiesPatch, HytaleServerProperties, HytaleServerPropertiesFile};
use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use sha1::{Digest, Sha1};

/// The server's settings file, in its working directory.
pub const CONFIG_FILE: &str = "config.json";

/// The format version the server writes. It migrates older files when it starts and refuses to
/// start with newer ones, so Pandora edits only this one.
const CONFIG_VERSION: i64 = 4;

const VERSION: &str = "Version";
const SERVER_NAME: &str = "ServerName";
const MOTD: &str = "MOTD";
const MAX_PLAYERS: &str = "MaxPlayers";
const MODS: &str = "Mods";
const DEFAULT_MODS_ENABLED: &str = "DefaultModsEnabled";
const ENABLED: &str = "Enabled";

/// The server's own defaults, for keys its file leaves out.
const DEFAULT_SERVER_NAME: &str = "Hytale Server";
const DEFAULT_MAX_PLAYERS: i32 = 100;

/// The file's top level, in its own order, with every value as the text it was written as.
type Document = IndexMap<String, Box<RawValue>>;

/// `Mods`: each mod's settings, kept as written apart from the switch being changed.
type ModSettings = IndexMap<String, IndexMap<String, Box<RawValue>>>;

struct Config {
    /// `None` when there's no file yet.
    document: Option<Document>,
    revision: HytaleConfigRevision,
}

fn revision_of(contents: &[u8]) -> HytaleConfigRevision {
    HytaleConfigRevision(Some(Sha1::digest(contents).into()))
}

fn load(path: &Path) -> Result<Config, String> {
    let contents = match std::fs::read(path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Ok(Config {
                document: None,
                revision: HytaleConfigRevision(None),
            });
        },
        Err(err) => return Err(format!("Unable to read {CONFIG_FILE}: {err}")),
    };

    let document: Document = serde_json::from_slice(&contents).map_err(|err| {
        format!(
            "{CONFIG_FILE} can't be read ({err}), and the server won't start with it either. Fix it, or remove it for the server to write a new one."
        )
    })?;
    match document.get(VERSION).map(|raw| serde_json::from_str::<i64>(raw.get())) {
        Some(Ok(CONFIG_VERSION)) => {},
        Some(Ok(version)) if version < CONFIG_VERSION => {
            return Err(format!(
                "{CONFIG_FILE} is in an older format (version {version}). Start the server once so it updates the file, then change these here."
            ));
        },
        Some(Ok(version)) => {
            return Err(format!(
                "{CONFIG_FILE} is in a newer format (version {version}) than Pandora knows how to edit."
            ));
        },
        _ => return Err(format!("{CONFIG_FILE} doesn't say which format it's in, so Pandora won't change it.")),
    }

    Ok(Config {
        document: Some(document),
        revision: revision_of(&contents),
    })
}

/// One of the file's values, if it has it. `null` counts as absent.
fn field<T: DeserializeOwned>(document: &Document, key: &str, expected: &str) -> Result<Option<T>, String> {
    let Some(raw) = document.get(key) else {
        return Ok(None);
    };
    serde_json::from_str::<Option<T>>(raw.get())
        .map_err(|_| format!("{key} in {CONFIG_FILE} should be {expected}, so Pandora won't change it."))
}

fn properties(document: Option<&Document>) -> Result<HytaleServerProperties, String> {
    let mut properties = HytaleServerProperties {
        server_name: DEFAULT_SERVER_NAME.into(),
        motd: "".into(),
        max_players: DEFAULT_MAX_PLAYERS,
    };
    let Some(document) = document else {
        return Ok(properties);
    };
    if let Some(name) = field::<String>(document, SERVER_NAME, "text")? {
        properties.server_name = name.into();
    }
    if let Some(motd) = field::<String>(document, MOTD, "text")? {
        properties.motd = motd.into();
    }
    if let Some(max_players) = field::<i32>(document, MAX_PLAYERS, "a whole number")? {
        properties.max_players = max_players;
    }
    Ok(properties)
}

/// Why `patch` can't be saved, if it can't, before looking at the file.
pub fn patch_error(patch: &HytalePropertiesPatch) -> Option<&'static str> {
    if let Some(name) = &patch.server_name {
        if name.trim().is_empty() {
            return Some("The server name can't be empty");
        }
        if name.trim() != &**name {
            return Some("The server name can't start or end with a space");
        }
    }
    let texts = [patch.server_name.as_deref(), patch.motd.as_deref()];
    if texts.into_iter().flatten().any(|text| text.chars().any(char::is_control)) {
        return Some("The server name and message can't contain line breaks");
    }
    if patch.max_players.is_some_and(|max_players| max_players < 1) {
        return Some("The player limit needs to be at least 1");
    }
    None
}

/// The public details in the `config.json` at `path`, read fresh.
pub fn read(path: &Path) -> Result<HytaleServerPropertiesFile, String> {
    let config = load(path)?;
    Ok(HytaleServerPropertiesFile {
        properties: properties(config.document.as_ref())?,
        revision: config.revision,
    })
}

/// Applies `patch` to the `config.json` at `path`, if it's still the file `revision` was read
/// from, and writes it back in one step. Answers with the file as saved.
///
/// The caller makes sure the server isn't running, which would write over the file when it stops.
pub fn save(
    path: &Path,
    revision: HytaleConfigRevision,
    patch: &HytalePropertiesPatch,
) -> Result<HytaleServerPropertiesFile, String> {
    if let Some(err) = patch_error(patch) {
        return Err(err.into());
    }
    let config = load(path)?;
    if config.revision != revision {
        return Err(format!(
            "{CONFIG_FILE} changed since these were read. Close this window and open it again to see what it has now."
        ));
    }
    // Checks the values this keeps are readable too, before anything is written
    let current = properties(config.document.as_ref())?;
    if patch.is_empty() {
        return Ok(HytaleServerPropertiesFile {
            properties: current,
            revision,
        });
    }

    let mut document = config.document.unwrap_or_else(new_document);
    // Existing keys keep their place; new ones go at the end
    if let Some(name) = &patch.server_name {
        document.insert(SERVER_NAME.into(), raw(name));
    }
    if let Some(motd) = &patch.motd {
        document.insert(MOTD.into(), raw(motd));
    }
    if let Some(max_players) = patch.max_players {
        document.insert(MAX_PLAYERS.into(), raw(&max_players));
    }

    let revision = write(path, &document)?;
    Ok(HytaleServerPropertiesFile {
        properties: properties(Some(&document))?,
        revision,
    })
}

/// A file with just the format version, for a server that hasn't written one yet. The server fills
/// in the rest when it starts.
fn new_document() -> Document {
    let mut document = Document::new();
    document.insert(VERSION.into(), raw(&CONFIG_VERSION));
    document
}

fn write(path: &Path, document: &Document) -> Result<HytaleConfigRevision, String> {
    // Two-space indents and no newline at the end, as the server writes it
    let contents = serde_json::to_vec_pretty(document).map_err(|err| err.to_string())?;
    crate::fs::write_safe(path, &contents).map_err(|err| format!("Unable to save {CONFIG_FILE}: {err}"))?;
    Ok(revision_of(&contents))
}

fn raw(value: &(impl serde::Serialize + ?Sized)) -> Box<RawValue> {
    serde_json::value::to_raw_value(value).expect("strings and numbers always serialize")
}

/// `value` laid out as the server writes it one level in, under a top-level key.
fn nested_raw(value: &impl serde::Serialize) -> Box<RawValue> {
    // JSON text has no line breaks inside strings, so every one starts a line to indent
    let text = serde_json::to_string_pretty(value)
        .expect("maps of raw values always serialize")
        .replace('\n', "\n  ");
    RawValue::from_string(text).expect("serde_json writes valid JSON")
}

/// Which mods the server loads, as its `config.json` says.
#[derive(Debug, Default)]
pub struct ModSwitches {
    /// Mods turned on or off by `Group:Name`.
    named: HashMap<String, bool>,
    /// `DefaultModsEnabled`, which a dedicated server takes as true when it's unset.
    default_off: bool,
}

impl ModSwitches {
    /// Whether the server loads the mod `id`. `disabled_by_default` is the mod's own manifest
    /// asking to stay off until it's turned on.
    pub fn enabled(&self, id: &str, disabled_by_default: bool) -> bool {
        match self.named.get(id) {
            Some(enabled) => *enabled,
            None => !disabled_by_default && !self.default_off,
        }
    }
}

fn mod_settings(document: &Document) -> Result<ModSettings, String> {
    let mods = field::<ModSettings>(document, MODS, "a list of mods")?.unwrap_or_default();
    for settings in mods.values() {
        // The server won't start with a switch it can't read
        if let Some(raw) = settings.get(ENABLED) {
            serde_json::from_str::<Option<bool>>(raw.get()).map_err(|_| {
                format!("A mod's {ENABLED} in {CONFIG_FILE} should be true or false, so Pandora won't change it.")
            })?;
        }
    }
    Ok(mods)
}

/// The mod switches in the `config.json` at `path`.
pub fn mod_switches(path: &Path) -> Result<ModSwitches, String> {
    let Some(document) = load(path)?.document else {
        return Ok(ModSwitches::default());
    };
    let named = mod_settings(&document)?
        .into_iter()
        .filter_map(|(id, settings)| {
            let enabled = serde_json::from_str::<Option<bool>>(settings.get(ENABLED)?.get()).ok()??;
            Some((id, enabled))
        })
        .collect();
    let default_enabled = field::<bool>(&document, DEFAULT_MODS_ENABLED, "true or false")?;
    Ok(ModSwitches {
        named,
        default_off: default_enabled == Some(false),
    })
}

/// Turns the mod `id` on or off in the `config.json` at `path`, keeping the rest of the file and the
/// mod's other settings as they are.
///
/// The caller makes sure the server isn't running, which would write over the file when it stops.
pub fn set_mod_enabled(path: &Path, id: &str, enabled: bool) -> Result<(), String> {
    let mut document = load(path)?.document.unwrap_or_else(new_document);
    let mut mods = mod_settings(&document)?;
    // Not changed, but a file the server can't start with is left for the user to fix
    field::<bool>(&document, DEFAULT_MODS_ENABLED, "true or false")?;
    mods.entry(id.to_owned()).or_default().insert(ENABLED.into(), raw(&enabled));
    document.insert(MODS.into(), nested_raw(&mods));
    write(path, &document)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use bridge::hytale::{HytaleConfigRevision, HytalePropertiesPatch};

    use super::{CONFIG_FILE, mod_switches, patch_error, read, revision_of, save, set_mod_enabled};

    /// What server 0.8.1 writes for a new server, cut down, plus a key it doesn't know.
    const SERVER_WRITTEN: &str = r#"{
  "Version": 4,
  "ServerName": "Hytale Server",
  "MOTD": "",
  "Password": "hunter2",
  "MaxPlayers": 100,
  "MaxViewRadius": 32,
  "Defaults": {
    "World": "default",
    "GameMode": "Adventure",
    "CrashRecovery": {}
  },
  "Modules": {},
  "FutureKey": [1, 2.50, "three"],
  "BanStorage": {
    "Type": "Disk",
    "Path": "bans.json"
  }
}"#;

    struct Folder(PathBuf);

    impl Folder {
        fn new(test: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("pandora-hytale-properties-{test}-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn config(&self) -> PathBuf {
            self.0.join(CONFIG_FILE)
        }

        fn write(&self, contents: &str) {
            std::fs::write(self.config(), contents).unwrap();
        }

        fn contents(&self) -> String {
            std::fs::read_to_string(self.config()).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn patch(name: Option<&str>, motd: Option<&str>, max_players: Option<i32>) -> HytalePropertiesPatch {
        HytalePropertiesPatch {
            server_name: name.map(Into::into),
            motd: motd.map(Into::into),
            max_players,
        }
    }

    #[test]
    fn only_the_changed_values_are_rewritten() {
        let folder = Folder::new("rewrite");
        folder.write(SERVER_WRITTEN);
        let before = read(&folder.config()).unwrap();
        assert_eq!(&*before.properties.server_name, "Hytale Server");
        assert_eq!(before.properties.max_players, 100);

        let saved = save(
            &folder.config(),
            before.revision,
            &patch(Some("Castle \"Keep\""), Some("Welcome! ✨"), Some(12)),
        )
        .unwrap();
        assert_eq!(&*saved.properties.server_name, "Castle \"Keep\"");
        assert_eq!(&*saved.properties.motd, "Welcome! ✨");
        assert_eq!(saved.properties.max_players, 12);

        // Byte for byte the same apart from the three values, unknown keys, number spelling and
        // the password included
        let expected = SERVER_WRITTEN
            .replace(r#""ServerName": "Hytale Server""#, r#""ServerName": "Castle \"Keep\"""#)
            .replace(r#""MOTD": """#, r#""MOTD": "Welcome! ✨""#)
            .replace(r#""MaxPlayers": 100"#, r#""MaxPlayers": 12"#);
        assert_eq!(folder.contents(), expected);
        assert_eq!(read(&folder.config()).unwrap(), saved);
    }

    #[test]
    fn a_server_that_never_ran_gets_a_small_file() {
        let folder = Folder::new("new");
        let before = read(&folder.config()).unwrap();
        assert_eq!(before.revision, HytaleConfigRevision(None));
        assert_eq!(&*before.properties.server_name, "Hytale Server");
        assert_eq!(&*before.properties.motd, "");
        assert_eq!(before.properties.max_players, 100);

        // Leaving everything as it is writes nothing
        save(&folder.config(), before.revision, &HytalePropertiesPatch::default()).unwrap();
        assert!(!folder.config().exists());

        save(&folder.config(), before.revision, &patch(None, Some("Hi"), None)).unwrap();
        assert_eq!(folder.contents(), "{\n  \"Version\": 4,\n  \"MOTD\": \"Hi\"\n}");
    }

    #[test]
    fn a_file_changed_since_it_was_read_is_not_overwritten() {
        let folder = Folder::new("stale");
        folder.write(SERVER_WRITTEN);
        let before = read(&folder.config()).unwrap();

        // The server stopped meanwhile and wrote its own values
        let changed = SERVER_WRITTEN.replace(r#""MaxPlayers": 100"#, r#""MaxPlayers": 50"#);
        folder.write(&changed);
        let err = save(&folder.config(), before.revision, &patch(None, None, Some(8))).unwrap_err();
        assert!(err.contains("changed since"), "{err}");
        assert_eq!(folder.contents(), changed);

        // A file that appeared after a read of none
        let folder = Folder::new("appeared");
        let before = read(&folder.config()).unwrap();
        folder.write(SERVER_WRITTEN);
        assert!(save(&folder.config(), before.revision, &patch(Some("X"), None, None)).is_err());
        assert_eq!(folder.contents(), SERVER_WRITTEN);
    }

    #[test]
    fn files_pandora_does_not_understand_are_left_alone() {
        let cases = [
            ("{\"Version\": 4, \"ServerName\": \"Broken\",", "can't be read"),
            ("[1, 2]", "can't be read"),
            ("{\"Version\": 5, \"MaxPlayers\": 9}", "newer format"),
            ("{\"Version\": 3, \"MaxPlayers\": 9}", "older format"),
            ("{\"ServerName\": \"No version\"}", "which format"),
            ("{\"Version\": 4, \"MaxPlayers\": \"lots\"}", "MaxPlayers"),
            ("{\"Version\": 4, \"MaxPlayers\": 3000000000}", "MaxPlayers"),
            ("{\"Version\": 4, \"ServerName\": 7}", "ServerName"),
        ];
        for (contents, expected) in cases {
            let folder = Folder::new("refused");
            folder.write(contents);
            let err = read(&folder.config()).unwrap_err();
            assert!(err.contains(expected), "{contents}: {err}");
            let revision = revision_of(contents.as_bytes());
            let err = save(&folder.config(), revision, &patch(None, None, Some(4))).unwrap_err();
            assert!(err.contains(expected), "{contents}: {err}");
            assert_eq!(folder.contents(), contents);
        }

        // Null is how a value is left unset
        let folder = Folder::new("null");
        folder.write("{\"Version\": 4, \"MOTD\": null}");
        assert_eq!(&*read(&folder.config()).unwrap().properties.motd, "");
    }

    #[test]
    fn values_are_checked_before_the_file_is_read() {
        assert_eq!(patch_error(&patch(Some("Castle"), Some(""), Some(1))), None);
        for bad in [
            patch(Some(""), None, None),
            patch(Some("  "), None, None),
            patch(Some(" padded"), None, None),
            patch(Some("two\nlines"), None, None),
            patch(None, Some("bell\u{7}"), None),
            patch(None, None, Some(0)),
            patch(None, None, Some(-5)),
        ] {
            assert!(patch_error(&bad).is_some(), "{bad:?} should be refused");
        }

        let folder = Folder::new("checked");
        folder.write(SERVER_WRITTEN);
        let before = read(&folder.config()).unwrap();
        assert!(save(&folder.config(), before.revision, &patch(None, None, Some(0))).is_err());
        assert_eq!(folder.contents(), SERVER_WRITTEN);
    }

    #[test]
    fn mod_switches_follow_the_servers_rules() {
        let folder = Folder::new("switches");
        // No file: every mod is on unless its manifest says otherwise
        let switches = mod_switches(&folder.config()).unwrap();
        assert!(switches.enabled("Castle:Walls", false));
        assert!(!switches.enabled("Castle:Walls", true));

        folder.write(
            r#"{
  "Version": 4,
  "Mods": {
    "Castle:Walls": {
      "Enabled": false
    },
    "Castle:Gate": {
      "Enabled": true
    },
    "Castle:Moat": {
      "RequiredVersion": "^1.0.0"
    }
  }
}"#,
        );
        let switches = mod_switches(&folder.config()).unwrap();
        assert!(!switches.enabled("Castle:Walls", false));
        assert!(switches.enabled("Castle:Gate", true), "turned on despite its default");
        assert!(switches.enabled("Castle:Moat", false), "settings without a switch");

        folder.write(r#"{"Version": 4, "DefaultModsEnabled": false, "Mods": {"Castle:Gate": {"Enabled": true}}}"#);
        let switches = mod_switches(&folder.config()).unwrap();
        assert!(!switches.enabled("Castle:Walls", false));
        assert!(switches.enabled("Castle:Gate", false));

        for (contents, expected) in [
            (r#"{"Version": 4, "Mods": []}"#, "Mods"),
            (r#"{"Version": 4, "Mods": {"Castle:Gate": {"Enabled": "yes"}}}"#, "Enabled"),
            (r#"{"Version": 4, "DefaultModsEnabled": 1}"#, "DefaultModsEnabled"),
            (r#"{"Version": 3, "Plugins": {}}"#, "older format"),
        ] {
            folder.write(contents);
            let err = mod_switches(&folder.config()).unwrap_err();
            assert!(err.contains(expected), "{contents}: {err}");
            assert!(set_mod_enabled(&folder.config(), "Castle:Gate", false).is_err());
            assert_eq!(folder.contents(), contents);
        }
    }

    #[test]
    fn a_mod_switch_changes_only_that_mod() {
        let folder = Folder::new("switch");
        let written = SERVER_WRITTEN.replace(
            r#""Modules": {},"#,
            r#""Modules": {},
  "Mods": {
    "Castle:Moat": {
      "Enabled": false,
      "RequiredVersion": "^1.0.0"
    }
  },"#,
        );
        folder.write(&written);

        set_mod_enabled(&folder.config(), "Castle:Moat", true).unwrap();
        assert_eq!(folder.contents(), written.replace(r#""Enabled": false"#, r#""Enabled": true"#));

        // A new entry goes at the end of the list, laid out as the server writes it
        set_mod_enabled(&folder.config(), "Castle:Gate", false).unwrap();
        let expected = written.replace(r#""Enabled": false"#, r#""Enabled": true"#).replace(
            r#""RequiredVersion": "^1.0.0"
    }"#,
            r#""RequiredVersion": "^1.0.0"
    },
    "Castle:Gate": {
      "Enabled": false
    }"#,
        );
        assert_eq!(folder.contents(), expected);
        assert!(!mod_switches(&folder.config()).unwrap().enabled("Castle:Gate", false));

        // A server that never ran gets a small file, with the list last
        let folder = Folder::new("switch-new");
        set_mod_enabled(&folder.config(), "Castle:Gate", false).unwrap();
        assert_eq!(
            folder.contents(),
            "{\n  \"Version\": 4,\n  \"Mods\": {\n    \"Castle:Gate\": {\n      \"Enabled\": false\n    }\n  }\n}"
        );
    }
}
