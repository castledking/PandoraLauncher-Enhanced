//! Whether the official Hytale is open. Its launcher starts the game rather than Pandora, so both
//! are looked for among what's running.

use std::time::{Duration, Instant};

use command::{ask_to_close, running_programs};

/// How long the game gets to save its world and close, and its launcher after it.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(30);
const CLOSE_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Program {
    Game,
    Launcher,
}

impl Program {
    /// By its executable, `HytaleClient` or `hytale-launcher`, however a platform writes that.
    fn of(executable: &str) -> Option<Self> {
        let name = executable.to_ascii_lowercase().replace(['-', '_', ' '], "");
        match name.strip_suffix(".exe").unwrap_or(&name) {
            "hytaleclient" => Some(Self::Game),
            "hytalelauncher" => Some(Self::Launcher),
            _ => None,
        }
    }

    fn running(self) -> Vec<u32> {
        let programs = running_programs().into_iter();
        programs
            .filter(|program| Self::of(&program.name) == Some(self))
            .map(|program| program.pid)
            .collect()
    }

    /// Asks it to close and waits until it has, answering whether it did. It's never forced to,
    /// as that could cost the player what the game was still saving.
    async fn close(self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut asked = Vec::new();
        loop {
            let running = tokio::task::spawn_blocking(move || self.running()).await.unwrap_or_default();
            if running.is_empty() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            for pid in running {
                if asked.contains(&pid) {
                    continue;
                }
                asked.push(pid);
                if let Err(error) = ask_to_close(pid) {
                    log::warn!("Couldn't ask Hytale ({self:?}) to close: {error}");
                }
            }
            tokio::time::sleep(CLOSE_INTERVAL).await;
        }
    }
}

pub(crate) fn is_open() -> bool {
    running_programs().iter().any(|program| Program::of(&program.name).is_some())
}

/// Closes the game, then its launcher, whichever of them are open. Answers whether both are closed.
pub(crate) async fn close() -> bool {
    Program::Game.close(CLOSE_TIMEOUT).await && Program::Launcher.close(CLOSE_TIMEOUT).await
}

#[cfg(test)]
mod tests {
    use super::Program;

    #[test]
    fn knows_the_game_and_its_launcher_on_every_platform() {
        for name in ["HytaleClient", "HytaleClient.exe"] {
            assert_eq!(Program::of(name), Some(Program::Game), "{name}");
        }
        for name in [
            "hytale-launcher",
            "hytale-launcher.exe",
            "Hytale Launcher",
            "HytaleLauncher.EXE",
        ] {
            assert_eq!(Program::of(name), Some(Program::Launcher), "{name}");
        }
    }

    #[test]
    fn nothing_else_counts() {
        for name in [
            "",
            "java",
            "hytale-launcher-installer.exe",
            "hytale-downloader",
            "pandora_launcher",
            "bwrap",
        ] {
            assert_eq!(Program::of(name), None, "{name}");
        }
    }
}
