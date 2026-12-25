//! Commands of the user's own that run before, around and after a game.
//!
//! They're run directly rather than through a shell, so the same command works on every system.
//! `$INST_NAME` and friends are filled in here, and are in the command's environment too. A command
//! that does start a shell only gets them from the environment: an instance can be called anything,
//! and pasted into a script its name would be run as part of it.

use std::{
    ffi::{OsStr, OsString},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::ExitStatus,
};

use schema::instance::{InstanceConfiguration, InstanceWrapperCommandConfiguration};

/// How much of a failed hook's output goes into the error the user sees.
const ERROR_OUTPUT_LINES: usize = 8;

#[derive(thiserror::Error, Debug)]
pub enum HookError {
    #[error("Unable to run the launch hook `{program}`:\n{error}")]
    Spawn {
        program: String,
        error: std::io::Error,
    },
    #[error("The pre-launch hook failed ({status}), so the game wasn't started\n{output}")]
    Failed {
        status: ExitStatus,
        output: String,
    },
    #[error("Unable to run the launch hook:\n{0}")]
    Io(#[from] std::io::Error),
}

/// What to run once an instance's game has closed, kept with the instance until then.
#[derive(Debug)]
pub struct PostExitHook {
    pub command: String,
    pub java: PathBuf,
    pub java_args: String,
}

/// The values a hook can use, under the names other launchers give them.
#[derive(Clone, Debug)]
pub struct HookVariables([(&'static str, OsString); 6]);

impl HookVariables {
    pub fn new(name: &str, root: &Path, dot_minecraft: &Path, java: &Path, java_args: &str) -> Self {
        Self([
            ("INST_NAME", name.into()),
            ("INST_ID", root.file_name().unwrap_or_default().to_os_string()),
            ("INST_DIR", root.as_os_str().to_os_string()),
            ("INST_MC_DIR", dot_minecraft.as_os_str().to_os_string()),
            ("INST_JAVA", java.as_os_str().to_os_string()),
            ("INST_JAVA_ARGS", java_args.into()),
        ])
    }

    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &OsStr)> {
        self.0.iter().map(|(name, value)| (*name, value.as_os_str()))
    }

    fn get(&self, name: &str) -> Option<&OsStr> {
        self.iter().find(|(known, _)| *known == name).map(|(_, value)| value)
    }

    /// Splits `command` into the program and its arguments, with the variables filled in. Anything
    /// that isn't one of ours is left as it was written.
    pub fn split(&self, command: &str) -> Vec<OsString> {
        let split = split_command(command);
        if split.first().is_some_and(|program| is_shell(program)) {
            return split.into_iter().map(OsString::from).collect();
        }

        let mut parts = Vec::new();
        for part in split {
            // The one variable that holds several arguments rather than one
            if part == "$INST_JAVA_ARGS" || part == "${INST_JAVA_ARGS}" {
                let args = self.get("INST_JAVA_ARGS").unwrap_or_default().to_string_lossy();
                parts.extend(split_command(&args).into_iter().map(OsString::from));
            } else {
                parts.push(self.fill_in(&part));
            }
        }
        parts
    }

    fn fill_in(&self, part: &str) -> OsString {
        let mut filled = OsString::new();
        let mut rest = part;
        while let Some(dollar) = rest.find('$') {
            filled.push(&rest[..dollar]);
            rest = &rest[dollar..];

            let after = &rest[1..];
            let (name, length) = if let Some(braced) = after.strip_prefix('{') {
                match braced.find('}') {
                    Some(end) => (&braced[..end], end + 3),
                    None => ("", 1),
                }
            } else {
                let end = after.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(after.len());
                (&after[..end], end + 1)
            };

            match self.get(name) {
                Some(value) => filled.push(value),
                None => filled.push(&rest[..length]),
            }
            rest = &rest[length..];
        }
        filled.push(rest);
        filled
    }
}

fn is_shell(program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program).to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    matches!(
        name,
        "sh" | "bash" | "dash" | "ash" | "zsh" | "ksh" | "fish" | "cmd" | "powershell" | "pwsh"
    )
}

/// Splits a command the way a shell would. Paths are written with backslashes on Windows, so there
/// only quotes are special.
pub fn split_command(command: &str) -> Vec<String> {
    #[cfg(windows)]
    return split_on_quotes(command);

    #[cfg(not(windows))]
    match shell_words::split(command) {
        Ok(split) => split,
        Err(_) => command.split_whitespace().map(str::to_owned).collect(),
    }
}

#[cfg(any(windows, test))]
fn split_on_quotes(command: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut part: Option<String> = None;
    let mut quote = None;
    for c in command.chars() {
        match quote {
            Some(end) if c == end => quote = None,
            Some(_) => part.get_or_insert_default().push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                part.get_or_insert_default();
            },
            None if c.is_whitespace() => parts.extend(part.take()),
            None => part.get_or_insert_default().push(c),
        }
    }
    parts.extend(part);
    parts
}

/// The arguments the game's Java gets for its memory and flags, as one line.
pub fn java_args(configuration: &InstanceConfiguration) -> String {
    let mut args = Vec::new();
    if let Some(memory) = configuration.memory.as_ref().filter(|memory| memory.enabled) {
        args.push(format!("-Xms{}m", memory.min));
        args.push(format!("-Xmx{}m", memory.max.max(memory.min).max(128)));
    }
    if let Some(flags) = configuration.jvm_flags.as_ref().filter(|flags| flags.enabled) {
        let flags = flags.flags.trim();
        if !flags.is_empty() {
            args.push(flags.to_string());
        }
    }
    args.join(" ")
}

/// The command to run, if it's turned on and there is one.
pub fn command_of(hook: &Option<InstanceWrapperCommandConfiguration>) -> Option<&str> {
    hook.as_ref()
        .filter(|hook| hook.enabled)
        .map(|hook| hook.flags.trim())
        .filter(|command| !command.is_empty())
}

/// Starts a hook in the game's folder. What it prints goes to `log`, which sits with the game's own
/// logs so that the launcher lists it there. It isn't read through a pipe, as that would break when
/// the launcher closes while the hook is still going.
fn spawn(
    command: &str,
    variables: &HookVariables,
    dot_minecraft: &Path,
    log: &Path,
) -> Result<tokio::process::Child, HookError> {
    let mut parts = variables.split(command).into_iter();
    let program = parts.next().unwrap_or_default();

    if let Some(folder) = log.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let output = std::fs::File::create(log)?;

    let mut process = tokio::process::Command::new(&program);
    process
        .args(parts)
        .envs(variables.iter())
        .current_dir(dot_minecraft)
        .stdin(std::process::Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output);
    #[cfg(windows)]
    process.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);

    process.spawn().map_err(|error| HookError::Spawn {
        program: program.to_string_lossy().into_owned(),
        error,
    })
}

/// Runs the hook to the end, and fails if it did. Dropping the future stops the hook.
pub async fn run_pre_launch(command: &str, variables: &HookVariables, dot_minecraft: &Path) -> Result<(), HookError> {
    log::info!("Running pre-launch hook");
    let log = log_path(dot_minecraft, "pre-launch-hook");
    let child = spawn(command, variables, dot_minecraft, &log)?;
    let mut child = KillOnDrop(child);
    let status = child.0.wait().await?;

    log::info!("Pre-launch hook finished: {status}");
    if status.success() {
        Ok(())
    } else {
        Err(HookError::Failed {
            status,
            output: last_lines(&log),
        })
    }
}

/// Starts the hook and leaves it running, even if the launcher closes in the meantime.
pub fn start_post_exit(
    command: &str,
    variables: &HookVariables,
    dot_minecraft: &Path,
) -> Result<tokio::process::Child, HookError> {
    log::info!("Running post-exit hook");
    spawn(command, variables, dot_minecraft, &log_path(dot_minecraft, "post-exit-hook"))
}

fn log_path(dot_minecraft: &Path, name: &str) -> PathBuf {
    dot_minecraft.join("logs").join(name).with_extension("log")
}

struct KillOnDrop(tokio::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        _ = self.0.start_kill();
    }
}

/// The end of a hook's output, which is where it says what went wrong.
fn last_lines(log: &Path) -> String {
    let mut output = Vec::new();
    if let Ok(mut file) = std::fs::File::open(log) {
        let length = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        _ = file.seek(SeekFrom::Start(length.saturating_sub(4096)));
        _ = file.read_to_end(&mut output);
    }
    let output = String::from_utf8_lossy(&output);
    let lines: Vec<&str> = output.lines().map(str::trim_end).filter(|line| !line.is_empty()).collect();
    lines[lines.len().saturating_sub(ERROR_OUTPUT_LINES)..].join("\n")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use schema::instance::{InstanceJvmFlagsConfiguration, InstanceMemoryConfiguration};

    use super::*;

    fn variables() -> HookVariables {
        HookVariables::new(
            "My Pack",
            Path::new("/data/instances/My Pack"),
            Path::new("/data/instances/My Pack/.minecraft"),
            Path::new("/java/bin/java"),
            "-Xmx2048m -Dname='two words'",
        )
    }

    #[test]
    fn fills_in_the_instance_variables() {
        assert_eq!(
            variables().split("cp -r $INST_MC_DIR/saves \"${INST_DIR}/backup of $INST_NAME\" $INST_ID"),
            [
                "cp",
                "-r",
                "/data/instances/My Pack/.minecraft/saves",
                "/data/instances/My Pack/backup of My Pack",
                "My Pack",
            ]
        );
    }

    #[test]
    fn java_and_its_arguments_make_a_whole_command() {
        assert_eq!(
            variables().split("$INST_JAVA $INST_JAVA_ARGS -jar installer.jar"),
            [
                "/java/bin/java",
                "-Xmx2048m",
                "-Dname=two words",
                "-jar",
                "installer.jar"
            ]
        );
    }

    #[test]
    fn leaves_everything_else_alone() {
        assert_eq!(
            variables().split("echo $HOME $INST_NAMES ${INST_DIR 5$ $ ${OTHER}"),
            ["echo", "$HOME", "$INST_NAMES", "${INST_DIR", "5$", "$", "${OTHER}"]
        );
    }

    #[test]
    fn an_instance_name_is_never_pasted_into_a_script() {
        assert_eq!(variables().split("/bin/sh -c 'echo $INST_NAME'"), ["/bin/sh", "-c", "echo $INST_NAME"]);
        assert!(is_shell(r"C:\Windows\System32\cmd.exe"));
        assert!(!is_shell("/opt/shell/tool"));
    }

    #[test]
    fn windows_paths_keep_their_backslashes() {
        assert_eq!(
            split_on_quotes(r#""C:\Program Files\tool.exe" C:\packs 'a b' "" plain"#),
            [r"C:\Program Files\tool.exe", r"C:\packs", "a b", "", "plain"]
        );
    }

    #[test]
    fn java_arguments_only_list_what_is_turned_on() {
        let mut configuration = InstanceConfiguration::new("1.21.1".into(), schema::loader::Loader::Vanilla);
        assert_eq!(java_args(&configuration), "");

        configuration.memory = Some(InstanceMemoryConfiguration {
            enabled: true,
            min: 512,
            max: 4096,
        });
        configuration.jvm_flags = Some(InstanceJvmFlagsConfiguration {
            enabled: true,
            flags: "-XX:+UseZGC ".into(),
        });
        assert_eq!(java_args(&configuration), "-Xms512m -Xmx4096m -XX:+UseZGC");

        configuration.memory.as_mut().unwrap().enabled = false;
        assert_eq!(java_args(&configuration), "-XX:+UseZGC");
    }

    #[cfg(unix)]
    mod running {
        use std::time::Duration;

        use super::*;

        struct Folder(PathBuf);

        impl Folder {
            fn new(name: &str) -> Self {
                let folder = std::env::temp_dir().join(format!("pandora-hooks-{}-{name}", std::process::id()));
                std::fs::create_dir_all(&folder).unwrap();
                Self(folder)
            }

            fn variables(&self) -> HookVariables {
                HookVariables::new("Pack", &self.0, &self.0, Path::new("/java"), "-Xmx1m")
            }
        }

        impl Drop for Folder {
            fn drop(&mut self) {
                _ = std::fs::remove_dir_all(&self.0);
            }
        }

        #[tokio::test]
        async fn runs_in_the_game_folder_with_the_variables_set() {
            let folder = Folder::new("runs");
            let command = r#"sh -c 'echo "$INST_NAME|$INST_JAVA_ARGS" > made-by-hook; echo printed'"#;

            run_pre_launch(command, &folder.variables(), &folder.0).await.unwrap();

            assert_eq!(std::fs::read_to_string(folder.0.join("made-by-hook")).unwrap(), "Pack|-Xmx1m\n");
            assert_eq!(std::fs::read_to_string(folder.0.join("logs/pre-launch-hook.log")).unwrap(), "printed\n");
        }

        #[tokio::test]
        async fn a_failing_hook_says_why() {
            let folder = Folder::new("fails");

            let error = run_pre_launch("sh -c 'echo no network >&2; exit 3'", &folder.variables(), &folder.0)
                .await
                .unwrap_err()
                .to_string();

            assert!(error.contains("no network"), "{error}");
            assert!(error.contains('3'), "{error}");
        }

        #[tokio::test]
        async fn a_missing_program_is_named() {
            let folder = Folder::new("missing");

            let error = run_pre_launch("no-such-program-here --flag", &folder.variables(), &folder.0)
                .await
                .unwrap_err()
                .to_string();

            assert!(error.contains("no-such-program-here"), "{error}");
        }

        #[tokio::test]
        async fn cancelling_stops_the_hook() {
            let folder = Folder::new("cancel");
            let command = "sh -c 'echo $$ > pid; exec sleep 60'";

            let variables = folder.variables();
            let run = run_pre_launch(command, &variables, &folder.0);
            assert!(tokio::time::timeout(Duration::from_millis(500), run).await.is_err());

            let pid: i32 = std::fs::read_to_string(folder.0.join("pid")).unwrap().trim().parse().unwrap();
            for _ in 0..50 {
                // SAFETY: signal 0 only asks whether the process exists
                if unsafe { libc::kill(pid, 0) } != 0 {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("the hook is still running");
        }
    }
}
