//! Who last played Hytale on this computer, from the official game's own log.
//!
//! Each run writes one line near the top of its log with the player's public name and ID, before
//! any world is joined. The log holds no sign-in tokens, and the launcher's `account.dat`, which
//! does, is never opened. A log is a text file anybody can edit, so this is only good for asking
//! "Is this you?".

use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use bridge::hytale_character::HytaleProfile;
use uuid::Uuid;

/// The line was about 5 KB into the log up to 0.8.3. The rest can be megabytes long.
const LOG_START: u64 = 64 * 1024;
/// Runs that ended before signing in don't have the line, so a few are tried.
const LOGS: usize = 10;

pub(super) struct LastPlayer {
    pub profile: HytaleProfile,
    /// The small picture of the character the game keeps for its own menus.
    pub picture: Option<Arc<Path>>,
}

/// Looks in the official launcher's data folders, the latest log first.
pub(super) fn find(data_roots: &[PathBuf]) -> Option<LastPlayer> {
    let mut logs: Vec<(SystemTime, PathBuf, PathBuf)> = Vec::new();
    for root in data_roots {
        let user_data = root.join("UserData");
        let Ok(entries) = std::fs::read_dir(user_data.join("Logs")) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().ends_with("_client.log")
                && let Ok(metadata) = entry.metadata()
                && metadata.is_file()
                && let Ok(modified) = metadata.modified()
            {
                logs.push((modified, entry.path(), user_data.clone()));
            }
        }
    }
    logs.sort_by(|a, b| b.cmp(a));
    logs.into_iter().take(LOGS).find_map(|(_, log, user_data)| {
        let mut start = Vec::new();
        File::open(log).ok()?.take(LOG_START).read_to_end(&mut start).ok()?;
        let profile = player_in(&String::from_utf8_lossy(&start))?;
        let picture = user_data.join("CachedAvatarPreviews").join(format!("{}.png", profile.uuid));
        Some(LastPlayer {
            picture: picture.is_file().then(|| picture.into()),
            profile,
        })
    })
}

/// Reads `<time>|INFO|HytaleClient.Application.Auth.AuthManager|Auth config: mode=Authenticated,
/// uuid=<id>, name=<name>`. Any name can be used offline, so only an authenticated player counts.
fn player_in(log: &str) -> Option<HytaleProfile> {
    let config = log.lines().find_map(|line| {
        let mut parts = line.splitn(4, '|').skip(2);
        if !parts.next()?.ends_with(".AuthManager") {
            return None;
        }
        parts.next()?.strip_prefix("Auth config: ")
    })?;
    let value = |key: &str| {
        config
            .split(',')
            .filter_map(|field| field.trim().split_once('='))
            .find_map(|(name, value)| (name == key).then_some(value))
    };
    if value("mode")? != "Authenticated" {
        return None;
    }
    super::account::valid_profile(Uuid::parse_str(value("uuid")?).ok()?, value("name")?)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{File, Path, SystemTime, find, player_in};

    const ID: &str = "00000000-0000-0000-0000-000000000042";

    fn log(mode: &str, id: &str, name: &str) -> String {
        format!(
            "2026-12-28 11:26:01.5037|INFO|HytaleClient.Application.Program|HytaleClient v0.8.3 \r\n \
             CPU: something\r\n\
             2026-12-28 11:26:02.8885|INFO|HytaleClient.Application.Auth.AuthManager|Initializing authentication... \r\n\
             2026-12-28 11:26:02.8885|INFO|HytaleClient.Application.Auth.AuthManager|Auth config: mode={mode}, uuid={id}, name={name} \r\n"
        )
    }

    fn write(root: &Path, name: &str, content: &str, age: u64) {
        let logs = root.join("UserData/Logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join(name), content).unwrap();
        let time = SystemTime::now() - Duration::from_secs(age);
        File::options().write(true).open(logs.join(name)).unwrap().set_modified(time).unwrap();
    }

    #[test]
    fn reads_the_signed_in_player() {
        let profile = player_in(&log("Authenticated", ID, "Some_One")).unwrap();
        assert_eq!(&*profile.username, "Some_One");
        assert_eq!(profile.uuid.as_u128(), 0x42);
    }

    #[test]
    fn ignores_offline_players_other_lines_and_nonsense() {
        assert!(player_in("").is_none());
        assert!(player_in(&log("Offline", ID, "Someone")).is_none());
        assert!(player_in(&log("Authenticated", "not-an-id", "Someone")).is_none());
        assert!(player_in(&log("Authenticated", "00000000-0000-0000-0000-000000000000", "Someone")).is_none());
        assert!(player_in(&log("Authenticated", ID, "")).is_none());
        // Something a server or player wrote that looks like the line
        let chat = format!(
            "2026-12-28 11:26:02.8885|INFO|HytaleClient.Application.Chat|x|HytaleClient.Application.Auth.AuthManager|Auth config: mode=Authenticated, uuid={ID}, name=Fake"
        );
        assert!(player_in(&chat).is_none());
    }

    #[test]
    fn finds_the_last_player_and_their_picture() {
        let folder = std::env::temp_dir().join(format!("pandora-hytale-player-{}", std::process::id()));
        let (native, flatpak) = (folder.join("native"), folder.join("flatpak"));
        let roots = [native.clone(), flatpak.clone(), folder.join("missing")];
        assert!(find(&roots).is_none());

        let other = "00000000-0000-0000-0000-000000000043";
        write(&native, "2026-12-11_09-54-07_client.log", &log("Authenticated", other, "Older"), 300);
        write(&flatpak, "2026-12-28_11-26-01_client.log", &log("Authenticated", ID, "Latest"), 200);
        write(&native, "2026-12-28_11-30-00_client.log", "crashed early", 100);
        write(&native, "2026-12-28_11-31-00_other.txt", &log("Authenticated", other, "NotALog"), 50);
        let found = find(&roots).unwrap();
        assert_eq!(&*found.profile.username, "Latest");
        assert!(found.picture.is_none());

        let previews = flatpak.join("UserData/CachedAvatarPreviews");
        std::fs::create_dir_all(&previews).unwrap();
        std::fs::write(previews.join(format!("{ID}.png")), "png").unwrap();
        assert_eq!(find(&roots).unwrap().picture.as_deref(), Some(&*previews.join(format!("{ID}.png"))));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
