//! Horizon owns the per-instance environment and wrapper. Only extra play
//! arguments and the requirement to check the wrapper live in Pandora.
use std::{collections::BTreeMap, path::Path};

use bridge::horizon::{LaunchHooks, LaunchSettings, PlayOptions};
use serde::Deserialize;

use super::{Horizon, instances, parse};

pub(super) fn game_args(text: &str) -> Result<Vec<String>, String> {
    let words = shell_words::split(text).map_err(|_| "Check the quotes in the game arguments.")?;
    Ok(words.into_iter().map(|word| format!("--arg={word}")).collect())
}

/// The variable Skyline's server program takes the game's extra arguments in, one to a line.
const SERVER_ARGUMENTS: &str = "HORIZON_SERVER_ARGS";

/// What a server is started with. Horizon has no settings for it, so it's in the environment.
pub(super) fn server_environment(environment: &str, arguments: &str) -> Result<Vec<(String, String)>, String> {
    let mut vars: Vec<_> = variables(environment)?.into_iter().collect();
    let words = shell_words::split(arguments).map_err(|_| "Check the quotes in the game arguments.")?;
    if words.iter().any(|word| word.contains('\n')) {
        return Err("Game arguments can’t have line breaks in them.".into());
    }
    if !words.is_empty() {
        vars.push((SERVER_ARGUMENTS.into(), words.join("\n")));
    }
    Ok(vars)
}

#[derive(Deserialize)]
struct Profile {
    instance: String,
    env: BTreeMap<String, String>,
    wrapper: String,
    pre_launch: String,
    post_exit: String,
    // Older launchers don't have these
    #[serde(default)]
    gamemode: bool,
    #[serde(default)]
    mangohud: bool,
    #[serde(default)]
    dedicated_gpu: bool,
    #[serde(default)]
    found: Found,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Found {
    gamemode: bool,
    mangohud: bool,
}

const MARKER: &str = " --horizon-sandbox vars:";
/// Among the names of the variables, which can't have the mark in them.
const NO_NETWORK: &str = "!network";

impl Profile {
    fn original_wrapper(&self) -> Option<&str> {
        let (program, tail) = self.wrapper.split_once(MARKER)?;
        if !program.starts_with("'/") || !program.ends_with('\'') || program[1..program.len() - 1].contains('\'') {
            return None;
        }
        Some(tail.split_once(' ').map_or("", |(_, rest)| rest))
    }

    fn no_network(&self) -> bool {
        self.original_wrapper().is_some()
            && self.wrapper.split_once(MARKER).is_some_and(|(_, tail)| {
                let names = tail.split(' ').next().unwrap_or_default();
                names.split(',').any(|name| name == NO_NETWORK)
            })
    }

    fn settings(&self) -> Result<LaunchSettings, String> {
        if self.env.values().any(|v| v.contains(['\n', '\r'])) {
            return Err("Edit multiline variables in Horizon Launcher.".into());
        }
        Ok(LaunchSettings {
            environment: self.env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\n"),
            sandbox: self.original_wrapper().is_some(),
            no_network: self.no_network(),
            hooks: self.hooks(),
            has_gamemode: self.found.gamemode,
            has_mangohud: self.found.mangohud,
        })
    }

    fn hooks(&self) -> LaunchHooks {
        LaunchHooks {
            pre_launch: self.pre_launch.clone(),
            wrapper: self.original_wrapper().unwrap_or(&self.wrapper).to_owned(),
            post_exit: self.post_exit.clone(),
            gamemode: self.gamemode,
            mangohud: self.mangohud,
            dedicated_gpu: self.dedicated_gpu,
        }
    }

    fn wrapped(vars: &BTreeMap<String, String>, no_network: bool, hooks: &LaunchHooks) -> Result<String, String> {
        if !cfg!(target_os = "linux") || !command::linux_sandbox_available() {
            return Err("Sandbox unavailable. On Linux install bubblewrap and xdg-dbus-proxy, or use a kernel with Landlock inside Flatpak.".into());
        }
        if !hooks.pre_launch.is_empty() || !hooks.post_exit.is_empty() {
            return Err(
                "The pre-launch and post-exit commands run outside the sandbox. Turn them off to use it.".into()
            );
        }
        let exe = bridge::launcher::current()
            .executable
            .to_str()
            .filter(|p| p.starts_with('/') && !p.contains(['\'', '\n']))
            .ok_or("Pandora’s path cannot be represented in a Horizon wrapper.")?;
        let original = hooks.wrapper.trim();
        let names = vars.keys().map(String::as_str).chain(no_network.then_some(NO_NETWORK));
        let keys = names.collect::<Vec<_>>().join(",");
        Ok(format!("'{exe}'{MARKER}{keys} {original}").trim_end().to_string())
    }
}

fn variables(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut vars = BTreeMap::new();
    for line in text.lines().filter(|s| !s.trim().is_empty()) {
        let (key, value) = line.split_once('=').ok_or("Enter one NAME=value per line.")?;
        if key.is_empty()
            || !key
                .bytes()
                .enumerate()
                .all(|(i, c)| c == b'_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()))
        {
            return Err(
                "Use letters, digits and underscores in variable names. Start with a letter or underscore.".into(),
            );
        }
        if vars.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(format!("{key} appears more than once."));
        }
    }
    Ok(vars)
}

// Horizon parses its own quoted words. Single quotes are literal inside
// double quotes. A trailing backslash must stay outside the closing quote.
fn env_line(vars: &BTreeMap<String, String>) -> String {
    vars.iter()
        .map(|(key, value)| {
            let core = value.trim_end_matches('\\');
            format!("{key}=\"{}\"{}", core.replace('"', "\\\""), &value[core.len()..])
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Horizon {
    async fn profile(&self, id: &str, home: &Path) -> Result<Profile, String> {
        let current = instances(&self.query(&["--json", "instance", "list"]).await?)?;
        if !current.iter().any(|i| i.id == id && i.home == home) {
            return Err("The selected instance changed. Refresh the list and try again.".into());
        }
        let profile: Profile = parse(&self.query(&["--json", "instance", "launch", "--", id]).await?)?;
        if profile.instance != id {
            return Err("Horizon selected a different profile.".into());
        }
        Ok(profile)
    }

    pub(super) async fn launch_settings(&self, id: &str, home: &Path) -> Result<LaunchSettings, String> {
        self.profile(id, home).await?.settings()
    }

    pub(super) async fn save_launch_settings(
        &self,
        id: &str,
        home: &Path,
        previous: &LaunchSettings,
        environment: &str,
        options: &PlayOptions,
        hooks: &LaunchHooks,
    ) -> Result<LaunchSettings, String> {
        game_args(&options.arguments)?;
        let vars = variables(environment)?;
        let profile = self.profile(id, home).await?;
        if profile.settings()? != *previous {
            return Err("Launch settings changed. Reopen the settings before saving.".into());
        }
        let mut args = vec!["--json".to_owned(), "instance".into(), "launch".into()];
        if vars != profile.env {
            args.push(format!("--env={}", env_line(&vars)));
        }
        let wrapper = if options.sandbox {
            if id == "horizon" {
                return Err(
                    "The default game folder contains other instances. Create a separate instance to use the sandbox."
                        .into(),
                );
            }
            Profile::wrapped(&vars, options.no_network, hooks)?
        } else {
            hooks.wrapper.trim().to_owned()
        };
        if wrapper != profile.wrapper {
            args.push(format!("--wrapper={wrapper}"));
        }
        for (name, before, now) in [
            ("pre-launch", &profile.pre_launch, &hooks.pre_launch),
            ("post-exit", &profile.post_exit, &hooks.post_exit),
        ] {
            if before != now.trim() {
                args.push(format!("--{name}={}", now.trim()));
            }
        }
        for (name, before, now) in [
            ("gamemode", profile.gamemode, hooks.gamemode),
            ("mangohud", profile.mangohud, hooks.mangohud),
            ("dedicated-gpu", profile.dedicated_gpu, hooks.dedicated_gpu),
        ] {
            if before != now {
                args.push(format!("--{name}={}", if now { "on" } else { "off" }));
            }
        }
        if args.len() > 3 {
            args.extend(["--".into(), id.into()]);
            let saved: Profile = parse(&self.query(&args).await?)?;
            if saved.instance != id || saved.env != vars || saved.wrapper != wrapper || saved.hooks() != *hooks {
                return Err(
                    "Horizon did not save the requested launch settings. Reopen the settings to check them.".into()
                );
            }
            return saved.settings();
        }
        Ok(previous.clone())
    }

    pub(super) async fn check_sandbox(&self, id: &str, home: &Path, no_network: bool) -> Result<(), String> {
        let profile = self.profile(id, home).await?;
        if id == "horizon"
            || (no_network && !profile.no_network())
            || profile.wrapper != Profile::wrapped(&profile.env, profile.no_network(), &profile.hooks())?
        {
            return Err("The sandbox wrapper changed. Save the instance’s settings again before playing.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_arguments_cannot_change_the_selected_account_or_instance() {
        assert_eq!(
            game_args(r#"--server-thread "two words" --instance=else --account=other '$HOME' ";" "#).unwrap(),
            [
                "--arg=--server-thread",
                "--arg=two words",
                "--arg=--instance=else",
                "--arg=--account=other",
                "--arg=$HOME",
                "--arg=;"
            ]
        );
        assert!(game_args("'unfinished").is_err());
        assert!(game_args("  ").unwrap().is_empty());
    }

    #[test]
    fn env_is_literal_and_can_be_cleared() {
        let vars = variables("HORIZON_ACQUIRE_FENCE=0\n\nA=one two=3\nB=\nC=path\\\nD=he said \"hi\"").unwrap();
        assert_eq!(
            env_line(&vars),
            r#"A="one two=3" B="" C="path"\ D="he said \"hi\"" HORIZON_ACQUIRE_FENCE="0""#
        );
        for invalid in ["--flag", "1X=1", "A-B=1", "A=b\nA=c", "=x"] {
            assert!(variables(invalid).is_err());
        }
        assert_eq!(env_line(&variables("").unwrap()), "");
    }

    #[test]
    fn sandbox_can_be_removed_without_discarding_an_existing_wrapper() {
        let mut profile = Profile {
            instance: "test".into(),
            env: Default::default(),
            pre_launch: String::new(),
            post_exit: String::new(),
            wrapper: "'/my files/pandora' --horizon-sandbox vars:A,B nice -n 5".into(),
            gamemode: false,
            mangohud: false,
            dedicated_gpu: false,
            found: Default::default(),
        };
        assert_eq!(profile.original_wrapper(), Some("nice -n 5"));
        assert!(!profile.no_network());
        profile.wrapper = "'/my files/pandora' --horizon-sandbox vars:A,!network nice -n 5".into();
        assert!(profile.settings().unwrap().no_network);
        assert_eq!(profile.hooks().wrapper, "nice -n 5");
        profile.wrapper = "'/app/bin/pandora_launcher' --horizon-sandbox vars:".into();
        assert_eq!(profile.original_wrapper(), Some(""));
        profile.wrapper = "nice -n 5".into();
        assert_eq!(profile.original_wrapper(), None);
    }
}
