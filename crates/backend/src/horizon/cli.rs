//! Running the launcher, and doing what it asks for when it isn't ready: signing in, installing
//! a version and preparing its files.
use std::{
    path::PathBuf,
    process::Stdio,
    time::{Duration, Instant},
};

use bridge::modal_action::{ModalAction, ModalActionVisitUrl, ProgressTracker, ProgressTrackerFinishType};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    sync::mpsc,
};
use uuid::Uuid;

use super::Context;

/// How long the launcher gets for a question it answers from its own files.
const QUERY_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the launcher and what it started get to end by themselves. A game saves its world.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a line may take to arrive once the launcher has exited.
const LAST_WORDS: Duration = Duration::from_millis(200);
/// Play says each step it takes. This long after the last one the game has the screen.
const STARTED_AFTER: Duration = Duration::from_millis(1500);
/// The same for a launcher that says nothing.
const STARTED_SILENTLY_AFTER: Duration = Duration::from_secs(5);
const PLAY_STEP: &str = "Horizon: Play: ";
const CANCELLED: &str = "Cancelled";

pub struct Horizon {
    pub path: PathBuf,
    pub java_home: Option<PathBuf>,
    /// Set for what it starts.
    pub env: Vec<(String, String)>,
    pub action: ModalAction,
}

/// Something Horizon needs before it can do what it was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Need {
    SignIn,
    Version,
    Prepared(String),
}

#[derive(Deserialize)]
struct Accounts {
    accounts: Vec<Account>,
}

#[derive(Deserialize)]
struct Account {
    name: String,
    uuid: Uuid,
    authentication: Option<Authentication>,
}

#[derive(Deserialize)]
struct Authentication {
    state: String,
}

impl Horizon {
    fn command<S: AsRef<str>>(&self, args: &[S]) -> Command {
        let mut command = Command::new(&self.path);
        if self.path.ends_with("skyline")
            && let Some(home) = self.path.parent()
        {
            command.env("SKYLINE_HOME", home);
        }
        if let Some(java) = &self.java_home {
            command.env("HORIZON_JAVA_HOME", java).env("HORIZON_1710_JAVA_HOME", java);
        }
        command.envs(self.env.iter().map(|(name, value)| (name, value)));
        command.args(args.iter().map(AsRef::as_ref)).stdin(Stdio::null());
        // What it starts can be stopped along with it then
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        command
    }

    /// The launcher's own window. It outlives Pandora.
    pub fn open(&self) -> Result<(), String> {
        let mut child = self
            .command::<&str>(&[])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(couldnt_run)?;
        tokio::spawn(async move { child.wait().await });
        Ok(())
    }

    /// A quick command's output.
    pub async fn query<S: AsRef<str>>(&self, args: &[S]) -> Result<Vec<u8>, String> {
        let output = tokio::time::timeout(QUERY_TIMEOUT, self.command(args).kill_on_drop(true).output())
            .await
            .map_err(|_| "Horizon didn’t answer. Try again.")?
            .map_err(couldnt_run)?;
        if !output.status.success() {
            return Err(plain(&failure(&String::from_utf8_lossy(&output.stderr))));
        }
        Ok(output.stdout)
    }

    /// Runs a command, showing what it says, and sees to whatever it turns out to need first.
    pub async fn with_setup<S: AsRef<str>>(&self, title: &str, args: &[S]) -> Result<String, String> {
        let mut met = Vec::new();
        loop {
            match self.step(title, args).await {
                Ok(said) => return Ok(said),
                Err(error) => self.meet(&error, &mut met, None).await?,
            }
        }
    }

    /// Does what `error` says is needed, once. Anything else is why the command failed.
    async fn meet(&self, error: &str, met: &mut Vec<Need>, account: Option<Uuid>) -> Result<(), String> {
        if self.action.has_requested_cancel() {
            return Err(CANCELLED.into());
        }
        let Some(need) = need(error).filter(|need| !met.contains(need)) else {
            return Err(plain(error));
        };
        met.push(need.clone());
        match need {
            Need::SignIn => self.sign_in(account).await,
            Need::Version => self.step("Installing Horizon", &["install", "latest"]).await.map(drop),
            Need::Prepared(version) => {
                let title = "Preparing Horizon’s game files. This happens once per version";
                let version = format!("--version={version}");
                // From a Minecraft installation on this computer, or else from Mojang
                if self.step(title, &["prepare", &version]).await.is_ok() {
                    return Ok(());
                }
                if self.action.has_requested_cancel() {
                    return Err(CANCELLED.into());
                }
                self.step(title, &["prepare", "--download", &version]).await.map(drop)
            },
        }
        .map_err(|error| plain(&error))
    }

    /// Runs a command to its end, with its latest words under `title`.
    async fn step<S: AsRef<str>>(&self, title: &str, args: &[S]) -> Result<String, String> {
        let tracker = self.action.push_tracker(title.into());
        let result = self.stream(args, |line| show(&tracker, title, line)).await;
        tracker.set_finished(ProgressTrackerFinishType::from_err(result.is_err()));
        result
    }

    /// Runs a command, handing over each line as it's said. Gives back everything it said.
    async fn stream<S: AsRef<str>>(&self, args: &[S], mut on_line: impl FnMut(&str)) -> Result<String, String> {
        let mut child = self
            .command(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(couldnt_run)?;
        let (send, mut lines) = mpsc::channel(64);
        tokio::spawn(read_lines(child.stdout.take().unwrap(), send.clone()));
        tokio::spawn(read_lines(child.stderr.take().unwrap(), send));

        let mut said = String::new();
        let mut hear = |line: String| {
            on_line(&line);
            // Building mods can go on for thousands of lines, and only the end says why
            if said.len() > 64 << 10 {
                said = tail(&said, 16 << 10).to_owned();
            }
            said.push_str(&line);
            said.push('\n');
        };
        let status = loop {
            tokio::select! {
                biased;
                _ = self.action.request_cancel.cancelled() => {
                    stop(&mut child).await;
                    return Err(CANCELLED.into());
                },
                Some(line) = lines.recv() => hear(line),
                status = child.wait() => break status.map_err(couldnt_run)?,
            }
        };
        // Its last words. A server it leaves running holds on to its output, so there may be no end
        while let Ok(Some(line)) = tokio::time::timeout(LAST_WORDS, lines.recv()).await {
            hear(line);
        }
        if status.success() {
            Ok(said)
        } else {
            Err(failure(&said))
        }
    }

    /// Signs in to Horizon with Microsoft's device code, `account` again if Horizon knows it.
    async fn sign_in(&self, account: Option<Uuid>) -> Result<(), String> {
        let title = "Sign in to Horizon with your Microsoft account";
        let tracker = self.action.push_tracker(title.into());
        let mut args = vec!["account".to_owned(), "sign-in".to_owned()];
        if let Some(account) = account {
            args.push(format!("--for={account}"));
        }
        let result = self
            .stream(&args, |line| {
                if let Some(prompt) = sign_in_prompt(line) {
                    self.action.set_visit_url(prompt);
                }
            })
            .await;
        self.action.unset_visit_url();
        tracker.set_finished(ProgressTrackerFinishType::from_err(result.is_err()));
        result.map(drop)
    }

    async fn accounts(&self) -> Result<Vec<Account>, String> {
        let output = self.query(&["--json", "account", "list"]).await?;
        Ok(parse::<Accounts>(&output)?.accounts)
    }

    /// Makes sure Horizon can play as `wanted`, or as anyone when Pandora has no account.
    pub(super) async fn ready_account(&self, wanted: Option<Uuid>) -> Result<(), String> {
        let tracker = self.action.push_tracker("Checking your Horizon sign-in".into());
        let accounts = self.accounts().await;
        tracker.set_finished(ProgressTrackerFinishType::Fast);
        let accounts = accounts?;
        let Some(wanted) = wanted else {
            if accounts.is_empty() {
                self.sign_in(None).await.map_err(|error| plain(&error))?;
            }
            return Ok(());
        };

        let known = accounts.iter().find(|account| account.uuid == wanted);
        let expired = known
            .and_then(|account| account.authentication.as_ref())
            .is_some_and(|authentication| authentication.state == "sign_in_required");
        if known.is_some() && !expired {
            return Ok(());
        }
        self.sign_in(known.map(|account| account.uuid)).await.map_err(|error| plain(&error))?;

        let after = self.accounts().await?;
        if after.iter().any(|account| account.uuid == wanted) {
            return Ok(());
        }
        let other = after.iter().find(|now| !accounts.iter().any(|before| before.uuid == now.uuid));
        Err(match other {
            Some(other) => format!(
                "You signed in to Horizon as {}, which isn’t the account selected in Pandora. Select that one here, or \
                 press Play again to sign in with this one.",
                other.name
            ),
            None => "Horizon isn’t signed in to the account selected in Pandora. Press Play to try again.".into(),
        })
    }

    /// Plays until the game exits. The modal action finishes as soon as the game has started.
    pub async fn play(
        &self,
        args: &[String],
        account: Option<Uuid>,
        context: &Context,
        guard: Option<(&str, &std::path::Path, bool)>,
    ) -> Result<(), String> {
        self.ready_account(account).await?;
        let mut met = Vec::new();
        let mut game = loop {
            // Sign-in and preparation can take minutes. Recheck the wrapper
            // immediately before each attempt, including a retry after setup.
            if let Some((id, home, no_network)) = guard {
                self.check_sandbox(id, home, no_network).await?;
            }
            match self.start_game(args, context).await {
                Ok(game) => break game,
                Err(error) => self.meet(&error, &mut met, account).await?,
            }
        };
        self.action.set_finished();

        let status = tokio::select! {
            status = game.child.wait() => status.map_err(couldnt_run)?,
            _ = self.action.request_cancel.cancelled() => {
                stop(&mut game.child).await;
                return Ok(());
            },
        };
        if !status.success() {
            let said = failure(&game.log.read());
            let error = if said == NO_REASON {
                "Horizon closed unexpectedly. Open Horizon to see its log.".to_owned()
            } else {
                format!("Horizon closed unexpectedly. {}", plain(&said))
            };
            context.send.send_error(error.as_str());
            return Err(error);
        }
        Ok(())
    }

    async fn start_game(&self, args: &[String], context: &Context) -> Result<Game, String> {
        let title = "Starting Horizon";
        let tracker = self.action.push_tracker(title.into());
        let result = self.wait_for_game(args, context, |step| show(&tracker, title, step)).await;
        tracker.set_finished(ProgressTrackerFinishType::from_err(result.is_err()));
        result
    }

    async fn wait_for_game(
        &self,
        args: &[String],
        context: &Context,
        mut on_step: impl FnMut(&str),
    ) -> Result<Game, String> {
        let log = GameLog::create(context).map_err(couldnt_run)?;
        let output = std::fs::File::create(&log.0).map_err(couldnt_run)?;
        let mut child = self.command(args).stdout(Stdio::null()).stderr(output).spawn().map_err(couldnt_run)?;

        let mut steps = String::new();
        let mut last_step = Instant::now();
        loop {
            tokio::select! {
                status = child.wait() => {
                    // Closed again before the wait was over, which is fine
                    return if status.map_err(couldnt_run)?.success() {
                        Ok(Game { child, log })
                    } else {
                        Err(failure(&log.read()))
                    };
                },
                _ = self.action.request_cancel.cancelled() => {
                    stop(&mut child).await;
                    return Err(CANCELLED.into());
                },
                _ = tokio::time::sleep(Duration::from_millis(150)) => {},
            }
            let now = play_steps(&log.read());
            if now != steps {
                steps = now;
                last_step = Instant::now();
                if let Some(step) = steps.lines().last() {
                    on_step(step);
                }
            }
            if has_started(&steps, last_step.elapsed()) {
                return Ok(Game { child, log });
            }
        }
    }
}

struct Game {
    child: Child,
    log: GameLog,
}

/// What a running game says goes to a file rather than a pipe, so it can go on saying it after
/// Pandora has closed.
struct GameLog(PathBuf);

impl GameLog {
    fn create(context: &Context) -> std::io::Result<Self> {
        std::fs::create_dir_all(&context.temp_dir)?;
        Ok(Self(context.temp_dir.join(format!("horizon-{}.log", Uuid::new_v4().simple()))))
    }

    fn read(&self) -> String {
        use std::io::{Read, Seek, SeekFrom};
        let read = || {
            let mut file = std::fs::File::open(&self.0)?;
            let length = file.metadata()?.len();
            file.seek(SeekFrom::Start(length.saturating_sub(64 << 10)))?;
            let mut bytes = Vec::new();
            file.take(64 << 10).read_to_end(&mut bytes)?;
            std::io::Result::Ok(bytes)
        };
        String::from_utf8_lossy(&read().unwrap_or_default()).into_owned()
    }
}

impl Drop for GameLog {
    fn drop(&mut self) {
        _ = std::fs::remove_file(&self.0);
    }
}

fn couldnt_run(error: std::io::Error) -> String {
    format!("Couldn’t run the Horizon launcher. {error}")
}

pub fn parse<T: DeserializeOwned>(out: &[u8]) -> Result<T, String> {
    // Only the first value: a search adds its notes after the results
    let mut values = serde_json::Deserializer::from_slice(out).into_iter::<T>();
    let value = values.next().unwrap_or_else(|| serde_json::from_slice(out));
    value.map_err(|error| {
        log::warn!("Unexpected response from Horizon: {error}");
        "This version of the Horizon launcher isn’t supported. Check it for updates.".into()
    })
}

/// Ends the launcher along with what it's running.
///
/// They're all asked to, as Ctrl+C in a terminal would. The launcher only passes that on to the
/// first of the game's processes, which ends without telling the one that has the window.
#[cfg(unix)]
async fn stop(child: &mut Child) {
    let Some(id) = child.id() else { return };
    let signal = |signal| {
        // SAFETY: only sends a signal, or with 0 none at all, to the group that `command` made
        unsafe { libc::kill(-(id as libc::pid_t), signal) == 0 }
    };
    signal(libc::SIGTERM);
    let ended = async {
        _ = child.wait().await;
        while signal(0) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    if tokio::time::timeout(STOP_TIMEOUT, ended).await.is_err() {
        signal(libc::SIGKILL);
        _ = child.wait().await;
    }
}

/// Ends the launcher along with what it's running, whose windows are asked to close first.
#[cfg(windows)]
async fn stop(child: &mut Child) {
    let Some(id) = child.id() else { return };
    let id = id.to_string();
    let mut close = Command::new("taskkill");
    close.args(["/PID", &id, "/T"]).creation_flags(0x08000000);
    _ = close.output().await;
    if tokio::time::timeout(STOP_TIMEOUT, child.wait()).await.is_err() {
        let mut kill = Command::new("taskkill");
        kill.args(["/PID", &id, "/T", "/F"]).creation_flags(0x08000000);
        _ = kill.output().await;
        _ = child.kill().await;
    }
}

/// Sends each line as it arrives. A percentage redrawn in place ends in a carriage return.
async fn read_lines(mut from: impl AsyncRead + Unpin, to: mpsc::Sender<String>) {
    let mut buffer = [0; 4096];
    let mut line = Vec::new();
    while let Ok(read) = from.read(&mut buffer).await
        && read > 0
    {
        for &byte in &buffer[..read] {
            if byte != b'\n' && byte != b'\r' {
                line.push(byte);
            } else if !line.is_empty() {
                let text = String::from_utf8_lossy(&line).into_owned();
                line.clear();
                if to.send(text).await.is_err() {
                    return;
                }
            }
        }
    }
    if !line.is_empty() {
        _ = to.send(String::from_utf8_lossy(&line).into_owned()).await;
    }
}

fn tail(text: &str, length: usize) -> &str {
    let mut start = text.len().saturating_sub(length);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Shows a line of a command's output on its tracker, and how far along it says it is.
fn show(tracker: &ProgressTracker, title: &str, line: &str) {
    if let Some(percent) = percentage(line) {
        tracker.set_total(100);
        tracker.set_count(percent);
    } else if tracker.get().1 > 0 {
        tracker.set_total(0);
    }
    if let Some(line) = readable(line).filter(|line| !title.starts_with(line.as_str())) {
        tracker.set_title(format!("{title}: {line}").into());
    }
}

fn percentage(line: &str) -> Option<usize> {
    let before = &line[..line.rfind('%')?];
    let digits = before.len() - before.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    before[before.len() - digits..].parse().ok().filter(|percent| *percent <= 100)
}

/// A line worth showing, without the parts that only mean something to Horizon's developers.
fn readable(line: &str) -> Option<String> {
    let line = line.trim().strip_prefix(PLAY_STEP).unwrap_or(line.trim());
    let line = line.split_once(" (Vanilla").map_or(line, |(line, _)| line).trim_end_matches(['…', '.']);
    // How long a finished step took is no news while the next one is under way
    let timing = line.contains(": done in ") || line.contains(": failed after ");
    if line.is_empty() || timing || line.contains(['/', '\\', '`']) || line.starts_with("error:") {
        return None;
    }
    let mut short: String = line.chars().take(90).collect();
    if short.len() < line.len() {
        short.push('…');
    }
    Some(short)
}

/// The steps Play has taken, a line each. The one under way ends in an ellipsis.
fn play_steps(said: &str) -> String {
    said.lines().filter(|line| line.starts_with(PLAY_STEP)).collect::<Vec<_>>().join("\n")
}

fn has_started(steps: &str, since_last: Duration) -> bool {
    match steps.lines().last() {
        Some(step) => !step.ends_with('…') && since_last >= STARTED_AFTER,
        None => since_last >= STARTED_SILENTLY_AFTER,
    }
}

const NO_REASON: &str = "Horizon didn’t say why. Open Horizon to see its log.";

/// The error a failed command ended with.
fn failure(said: &str) -> String {
    let lines: Vec<&str> = said
        .lines()
        .map(str::trim)
        // Horizon's word for the server's exit code, after the server has said what's wrong
        .filter(|line| !line.is_empty() && !line.starts_with("error: horizon-server exited"))
        .collect();
    // The server's own program puts its name before what's wrong
    let says_why = |line: &&str| line.starts_with("error: ") || line.starts_with("horizon-server: ");
    let message = match lines.iter().rposition(says_why) {
        // A longer one explains itself over the next lines
        Some(start) => lines[start..].iter().take(6).copied().collect::<Vec<_>>().join(" "),
        // What a game or a server was last doing isn't an error
        None if lines.last().is_some_and(|line| line.starts_with(PLAY_STEP)) => String::new(),
        None => lines.last().copied().unwrap_or_default().to_owned(),
    };
    let message = message.trim_start_matches("error: ").trim_start_matches("horizon-server: ");
    let message: String = message.chars().take(900).collect();
    if message.is_empty() { NO_REASON.into() } else { message }
}

/// What Horizon says it needs, going by the command it says to run.
fn need(error: &str) -> Option<Need> {
    if error.contains("horizon-launcher account sign-in") {
        return Some(Need::SignIn);
    }
    if let Some((_, version)) = error.split_once("horizon-launcher prepare --version ") {
        let version: String = version
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '+'))
            .collect();
        return Some(Need::Prepared(version)).filter(|_| error.contains("is not prepared"));
    }
    let no_version = error.contains("horizon-launcher install") || error.contains("Install a Horizon version first");
    no_version.then_some(Need::Version)
}

/// An error without the terminal commands in it, which Pandora runs itself or has a button for.
fn plain(error: &str) -> String {
    let kept: Vec<&str> = error
        .split_inclusive(". ")
        .filter(|sentence| !sentence.contains("horizon-launcher ") && !sentence.contains(" --"))
        .collect();
    let kept = kept.concat().trim().to_owned();
    if kept.is_empty() {
        "Horizon couldn’t do that. Open Horizon to see what it needs.".into()
    } else {
        kept
    }
}

/// The page and code to sign in with, from the line that says so. The code is copied when the
/// page is opened, and the page has to be Microsoft's.
fn sign_in_prompt(line: &str) -> Option<ModalActionVisitUrl> {
    let link = line.split_whitespace().find(|word| word.starts_with("https://"))?;
    let url = url::Url::parse(link).ok()?;
    let host = url.host_str()?;
    let microsoft = ["microsoft.com", "microsoftonline.com", "live.com"]
        .iter()
        .any(|site| host == *site || host.strip_suffix(site).is_some_and(|sub| sub.ends_with('.')));
    let code = line.split_whitespace().last()?;
    if !microsoft || !(6..=24).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    Some(ModalActionVisitUrl {
        message: format!("Copy {code} and open Microsoft").into(),
        url: url.as_str().into(),
        prevent_auto_finish: false,
        copy_on_open: Some(code.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNPREPARED: &str = "nightly-2026-12-25-0342a42 is not prepared yet. Prepare it first: \
        `horizon-launcher prepare --version nightly-2026-12-25-0342a42` uses your own Minecraft 26.4.1, or downloads \
        it from Mojang for the signed-in account that owns it.";

    #[test]
    fn does_what_horizon_says_is_missing() {
        assert_eq!(need(UNPREPARED), Some(Need::Prepared("nightly-2026-12-25-0342a42".into())));
        assert_eq!(
            need("No version is installed yet. Run `horizon-launcher install latest` to get one."),
            Some(Need::Version)
        );
        assert_eq!(
            need("Install a Horizon version first (Versions page), then prepare it."),
            Some(Need::Version)
        );
        assert_eq!(
            need(
                "Sign in with a Microsoft account that owns Minecraft: Java Edition to play. Sign in with `horizon-launcher account sign-in`."
            ),
            Some(Need::SignIn)
        );
        assert_eq!(need("The game's folder is locked."), None);
    }

    #[test]
    fn errors_dont_send_players_to_a_terminal() {
        assert_eq!(plain(UNPREPARED), "nightly-2026-12-25-0342a42 is not prepared yet.");
        assert_eq!(plain("The disk is full."), "The disk is full.");
        assert!(!plain("See `horizon-launcher account`.").contains('`'));
    }

    #[test]
    fn the_error_is_what_was_said_last() {
        assert_eq!(
            failure("Copying files\nerror: The disk is full.\nFree some space.\n"),
            "The disk is full. Free some space."
        );
        assert_eq!(failure("The port is taken.\nerror: horizon-server exited with 1\n"), "The port is taken.");
        assert_eq!(
            failure("horizon-server: no server is running\nerror: horizon-server exited with exit status: 1\n"),
            "no server is running"
        );
        assert_eq!(failure("Horizon: Play: locking the folders: done in 0ms\n"), NO_REASON);
        assert_eq!(failure(""), NO_REASON);
    }

    #[test]
    fn the_game_has_started_once_no_step_is_under_way() {
        let long = Duration::from_secs(3);
        let reading = play_steps("Horizon: Play: reading the sign-in…\n[12:00] unrelated\n");
        assert!(!has_started(&reading, long));
        let done = play_steps(
            "Horizon: Play: reading the sign-in…\nHorizon: Play: reading the sign-in: done in 2ms\n[12:00] Loading\n",
        );
        assert!(has_started(&done, long));
        assert!(!has_started(&done, Duration::from_millis(200)));
        assert!(!has_started("", long));
        assert!(has_started("", Duration::from_secs(6)));
    }

    #[test]
    fn signs_in_only_on_microsofts_page() {
        let prompt =
            sign_in_prompt("To sign in, open https://www.microsoft.com/link in a browser and enter the code ABCD1234")
                .unwrap();
        assert_eq!(&*prompt.url, "https://www.microsoft.com/link");
        assert_eq!(prompt.copy_on_open.as_deref(), Some("ABCD1234"));
        for line in [
            "To sign in, open https://microsoft.com.example.org/link in a browser and enter the code ABCD1234",
            "To sign in, open https://notmicrosoft.com/link in a browser and enter the code ABCD1234",
            "To sign in, open http://www.microsoft.com/link in a browser and enter the code ABCD1234",
            "Signed in as Player.",
        ] {
            assert!(sign_in_prompt(line).is_none(), "{line}");
        }
    }

    #[test]
    fn progress_reads_like_words() {
        assert_eq!(
            readable("Exporting mob data (VanillaMobDataExporter)").as_deref(),
            Some("Exporting mob data")
        );
        assert_eq!(
            readable("Horizon: Play: locking the game's folders…").as_deref(),
            Some("locking the game's folders")
        );
        assert_eq!(readable("Horizon: Play: reading the sign-in: done in 1ms"), None);
        assert_eq!(readable("Artifacts: /home/me/versions"), None);
        assert_eq!(percentage("Installing nightly 42%"), Some(42));
        assert_eq!(percentage("100%"), Some(100));
        assert_eq!(percentage("no%"), None);
    }

    #[test]
    fn notes_after_the_results_are_left_out() {
        assert_eq!(parse::<Vec<u8>>(b"[1, 2]\nand more\n").unwrap(), [1, 2]);
        assert!(parse::<Vec<u8>>(b"").is_err());
        assert!(parse::<Vec<u8>>(b"{}").is_err());
    }

    /// Stands in for the launcher: a script that keeps what has been done in its own folder.
    #[cfg(unix)]
    fn fake(script: &str) -> (PathBuf, Horizon, Context) {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pandora-horizon-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("horizon-launcher");
        std::fs::write(&path, format!("#!/bin/sh\ncd '{}'\necho \"$*\" >> calls\n{script}", dir.display())).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let context = Context {
            client: reqwest::Client::new(),
            temp_dir: dir.join("temp").into(),
            java_home: None,
            send: bridge::handle::create_pair().3,
        };
        let horizon = Horizon {
            path,
            java_home: None,
            env: Vec::new(),
            action: ModalAction::default(),
        };
        (dir, horizon, context)
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn delete_only_targets_the_custom_instance_that_was_confirmed() {
        use bridge::horizon::Request;

        // Renaming the main profile or giving another instance the name Horizon
        // must not change which one is protected.
        let script = r#"
case "$*" in
"--json instance list") echo '[
  {"id":"horizon","name":"Renamed","home":"game"},
  {"id":"other-default","kind":"default","name":"Main","home":"other"},
  {"id":"a","kind":"own","name":"Horizon","home":"game/instances/a"}
]';;
"instance delete -- "*) echo "$4" > removed;;
*) exit 1;;
esac"#;
        for (id, home, allowed) in [
            ("horizon", "game", false),
            ("other-default", "other", false),
            ("a", "different/instances/a", false),
            ("missing", "game/instances/missing", false),
            ("a", "game/instances/a", true),
        ] {
            let (dir, horizon, context) = fake(script);
            let request = Request::DeleteInstance {
                id: id.into(),
                home: home.into(),
            };
            let result = crate::horizon::run(Some(horizon.path), request, context, horizon.action).await;
            assert_eq!(result.is_ok(), allowed);
            let deleted = std::fs::read_to_string(dir.join("removed")).ok();
            assert_eq!(deleted.as_deref(), allowed.then_some("a\n"));
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn skyline_can_sign_in_without_starting_a_game() {
        use bridge::horizon::{Request, Response};
        let (dir, horizon, context) = fake(NEW_INSTALLATION);
        let result =
            crate::horizon::run(Some(horizon.path), Request::SignIn(Some(PLAYER)), context, horizon.action).await;
        assert!(matches!(result, Ok(Response::Done)));
        let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
        assert_eq!(
            calls.lines().collect::<Vec<_>>(),
            ["--json account list", "account sign-in", "--json account list"]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn lists_old_and_imported_builds_and_tolerates_launchers_without_versions() {
        use bridge::horizon::{Request, Response};
        for supported in [true, false] {
            let (dir, horizon, context) = fake(
                r#"
case "$*" in
"--json instance list") echo '[{"id":"world","name":"World","home":"world"}]';;
"--json versions --installed") [ -f supports-versions ] || exit 1
    echo '{"installed":["new","old","imported-local"]}';;
*) exit 1;;
esac"#,
            );
            if supported {
                std::fs::write(dir.join("supports-versions"), "").unwrap();
            }
            let action = horizon.action.clone();
            let result = crate::horizon::run(Some(horizon.path.clone()), Request::Versions, context, action).await;
            let Ok(Response::Versions(versions)) = result else {
                panic!("expected versions")
            };
            let entries = crate::horizon::instances(&horizon.query(&["--json", "instance", "list"]).await.unwrap()).unwrap();
            assert_eq!(entries[0].id, "world");
            if supported {
                assert_eq!(versions.unwrap(), ["new", "old", "imported-local"]);
            } else {
                assert_eq!(versions, None);
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn creates_then_pins_only_the_returned_instance() {
        use bridge::horizon::{Request, Response};
        let (dir, horizon, context) = fake(
            r#"
case "$*" in
"--json instance create -- My world") echo '{"id":"my-world-2"}';;
"instance version -- my-world-2 0.2.98") touch pinned;;
"--json instance list") echo '[{"id":"my-world-2","home":"/games/my-world-2","name":"My world"}]';;
*) exit 1;;
esac"#,
        );
        let request = Request::CreateInstance {
            name: "My world".into(),
            version: Some("0.2.98".into()),
        };
        let result = crate::horizon::run(Some(horizon.path), request, context, horizon.action).await;
        assert!(matches!(
            result, Ok(Response::Created { id, home }) if id == "my-world-2" && home == PathBuf::from("/games/my-world-2")
        ));
        assert!(dir.join("pinned").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn server_group_gets_the_created_directory_amid_progress_and_notes() {
        use bridge::horizon::{Request, Response};
        let (dir, horizon, context) = fake(
            r#"
echo 'Preparing {world}'
echo '{"name":"Friends","dir":"/games/Friends 2"}'
echo 'Finished'"#,
        );
        let request = Request::CreateServer {
            name: "Friends".into(),
            operator: "Player".into(),
            accept_eula: true,
            version: None,
        };
        let result = crate::horizon::run(Some(horizon.path), request, context, horizon.action).await;
        std::fs::remove_dir_all(dir).unwrap();
        assert!(matches!(result, Ok(Response::Created { home, .. }) if home == PathBuf::from("/games/Friends 2")));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_pin_reports_that_the_instance_already_exists() {
        use bridge::horizon::Request;
        let (dir, horizon, context) = fake(
            r#"
case "$*" in
"--json instance create -- Test") echo '{"id":"test"}';;
*) echo "Version removed" >&2; exit 1;;
esac"#,
        );
        let request = Request::CreateInstance {
            name: "Test".into(),
            version: Some("old".into()),
        };
        let result = crate::horizon::run(Some(horizon.path), request, context, horizon.action).await;
        assert!(matches!(result, Err(e) if e.contains("was created") && e.contains("Version removed")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn import_uses_the_chosen_base_and_keeps_paths_intact() {
        use bridge::horizon::{Request, Response};
        let (dir, horizon, context) = fake(
            r#"
[ "$#" = 6 ] && [ "$3" = "--version=older" ] && [ "$4" = "--trust-unsigned" ] && [ "$5" = "--" ] && [ "$6" = "/my files/build.zip" ] || exit 1
echo '{"imported":"local-skyline","prepared":false}'"#,
        );
        let request = |trust_unsigned| Request::ImportBuild {
            path: "/my files/build.zip".into(),
            base: "older".into(),
            trust_unsigned,
        };
        assert!(crate::horizon::args(&request(false)).is_err());
        let result = crate::horizon::run(Some(horizon.path), request(true), context, horizon.action).await;
        assert!(matches!(result, Ok(Response::Imported(tag)) if tag == "local-skyline"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn launch_options_refuse_stale_instances_and_preserve_the_external_wrapper() {
        use bridge::horizon::PlayOptions;
        let (dir, horizon, _) = fake(
            r#"
case "$*" in
"--json instance list") echo '[{"id":"a","name":"A","home":"/game/a"}]';;
"--json instance launch -- a") echo '{"instance":"a","wrapper":"nice","env":{"A":"1"},"pre_launch":"","post_exit":""}';;
*) test "$4" = '--env=A="one two" B="0"' || exit 1
if test "$5" = --gamemode=on; then shift; fi
test "$5" = -- && test "$6" = a || exit 1
echo '{"instance":"a","wrapper":"nice","env":{"A":"one two","B":"0"},"pre_launch":"","post_exit":""}';;
esac
"#,
        );
        let home = std::path::Path::new("/game/a");
        assert!(horizon.launch_settings("a", std::path::Path::new("/elsewhere/a")).await.is_err());
        let settings = horizon.launch_settings("a", home).await.unwrap();
        assert_eq!(settings.environment, "A=1");
        assert!(!settings.sandbox);
        assert!(horizon.check_sandbox("a", home, false).await.is_err());
        let options = PlayOptions::default();
        let mut stale = settings.clone();
        stale.environment.clear();
        assert!(
            horizon
                .save_launch_settings("a", home, &stale, "", &options, &settings.hooks)
                .await
                .is_err()
        );
        let saved = horizon
            .save_launch_settings("a", home, &settings, "A=one two\nB=0", &options, &settings.hooks)
            .await
            .unwrap();
        let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
        assert_eq!(saved.environment, "A=one two\nB=0");
        assert_eq!(saved.hooks, settings.hooks);
        assert_eq!(calls.matches("--env=").count(), 1);
        assert!(!calls.contains("--wrapper="));
        // The stub accepts the command but reports the old hooks. Never treat that as saved.
        let mut hooks = settings.hooks.clone();
        hooks.gamemode = true;
        assert!(
            horizon
                .save_launch_settings("a", home, &settings, "A=one two\nB=0", &options, &hooks)
                .await
                .is_err()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn skyline_wrapper_always_receives_its_own_home_and_selected_java() {
        let (dir, mut horizon, _) =
            fake("printf '%s|%s|%s' \"$SKYLINE_HOME\" \"$HORIZON_JAVA_HOME\" \"$HORIZON_1710_JAVA_HOME\"");
        let wrapper = dir.join("skyline");
        std::fs::rename(&horizon.path, &wrapper).unwrap();
        horizon.path = wrapper;
        horizon.java_home = Some("/managed java".into());
        assert_eq!(
            horizon.query(&["--version"]).await.unwrap(),
            format!("{}|/managed java|/managed java", dir.display()).as_bytes()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    const PLAYER: Uuid = Uuid::from_u128(7);

    /// Signed out, unprepared and without Minecraft on the computer, like a new installation.
    #[cfg(unix)]
    const NEW_INSTALLATION: &str = r#"
case "$*" in
"--json account list")
    if [ -f signed-in ]; then
        echo '{"accounts":[{"name":"Player","uuid":"00000000000000000000000000000007","selected":true,"authentication":{"state":"ready"}}]}'
    else echo '{"accounts":[]}'; fi;;
"account sign-in")
    echo "To sign in, open https://www.microsoft.com/link in a browser and enter the code ABCD1234" >&2
    sleep 0.3; touch signed-in;;
"prepare --version=nightly-1") echo "error: Minecraft 26.4.1 was not found." >&2; exit 1;;
"prepare --download --version=nightly-1") echo "Exporting block states (VanillaOracle)"; touch prepared;;
"play --instance=world --account=00000000-0000-0000-0000-000000000007")
    echo "Horizon: Play: reading the sign-in…" >&2
    if ! [ -f prepared ]; then
        echo "error: nightly-1 is not prepared yet. Prepare it first: \`horizon-launcher prepare --version nightly-1\` uses your own." >&2
        exit 1
    fi
    echo "Horizon: Play: reading the sign-in: done in 1ms" >&2
    trap 'touch stopped; exit 0' TERM
    if [ -f crash ]; then sleep 2; echo "error: The graphics card was lost." >&2; exit 1; fi
    while :; do sleep 0.1; done;;
*) echo "error: unexpected $*" >&2; exit 2;;
esac
"#;

    #[cfg(unix)]
    fn play_args() -> [String; 3] {
        ["play".into(), "--instance=world".into(), format!("--account={PLAYER}")]
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn play_gets_a_new_installation_ready_by_itself() {
        let (dir, horizon, context) = fake(NEW_INSTALLATION);
        let action = horizon.action.clone();
        let watch = tokio::spawn(async move {
            let mut code = None;
            while action.get_finished_at().is_none() {
                code = code.or_else(|| action.get_visit_url().and_then(|visit| visit.copy_on_open));
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(action.get_visit_url().is_none(), "the code goes once it's used");
            tokio::time::sleep(Duration::from_millis(100)).await;
            action.request_cancel.cancel();
            code
        });
        horizon.play(&play_args(), Some(PLAYER), &context, None).await.unwrap();
        assert_eq!(watch.await.unwrap().as_deref(), Some("ABCD1234"));
        assert!(horizon.action.get_error_message().is_none());
        assert!(dir.join("stopped").exists(), "stopping lets the game close itself");
        assert_eq!(std::fs::read_dir(dir.join("temp")).unwrap().count(), 0, "the log is cleaned up");

        let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
        let calls: Vec<&str> = calls.lines().collect();
        let play = "play --instance=world --account=00000000-0000-0000-0000-000000000007";
        assert_eq!(
            calls,
            [
                "--json account list",
                "account sign-in",
                "--json account list",
                play,
                "prepare --version=nightly-1",
                "prepare --download --version=nightly-1",
                play
            ]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_need_that_stays_is_an_error_rather_than_a_loop() {
        let (dir, horizon, context) = fake(&NEW_INSTALLATION.replace("; touch prepared", ""));
        std::fs::write(dir.join("signed-in"), "").unwrap();
        let error = horizon.play(&play_args(), Some(PLAYER), &context, None).await.unwrap_err();
        assert_eq!(error, "nightly-1 is not prepared yet.");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn signing_in_as_someone_else_doesnt_play_as_them() {
        let (dir, horizon, context) = fake(NEW_INSTALLATION);
        let error = horizon.play(&play_args(), Some(Uuid::from_u128(8)), &context, None).await.unwrap_err();
        assert!(error.contains("signed in to Horizon as Player"), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_game_that_crashes_says_so_after_it_has_started() {
        let (dir, horizon, context) = fake(NEW_INSTALLATION);
        for done in ["signed-in", "prepared", "crash"] {
            std::fs::write(dir.join(done), "").unwrap();
        }
        let error = horizon.play(&play_args(), Some(PLAYER), &context, None).await.unwrap_err();
        assert_eq!(error, "Horizon closed unexpectedly. The graphics card was lost.");
        assert!(horizon.action.get_finished_at().is_some(), "it had started");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The game's first process only waits for the second one, which is the one with the window.
    #[cfg(unix)]
    #[tokio::test]
    async fn stopping_reaches_the_game_behind_the_process_the_launcher_started() {
        const GAME: &str = r#"
case "$*" in
"--json account list") echo '{"accounts":[{"uuid":"00000000-0000-0000-0000-000000000007","name":"Player"}]}';;
"window") trap 'sleep 0.3; touch saved; exit 0' TERM; touch open; while :; do sleep 0.05; done;;
"game") "$0" window & wait;;
play*)
    echo "Horizon: Play: reading the sign-in: done in 1ms" >&2
    "$0" game & game=$!
    trap 'kill -TERM $game' TERM
    wait $game; wait $game;;
esac
"#;
        let (dir, horizon, context) = fake(GAME);
        let action = horizon.action.clone();
        let open = dir.join("open");
        tokio::spawn(async move {
            while !open.exists() || action.get_finished_at().is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            action.request_cancel.cancel();
        });
        horizon.play(&play_args(), Some(PLAYER), &context, None).await.unwrap();
        assert!(dir.join("saved").exists(), "it isn't over before the game has closed itself");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_ends_with_the_launcher_and_not_with_what_it_leaves_running() {
        let (dir, horizon, _) = fake("sleep 30 & echo Started; exit 0");
        let started = Instant::now();
        horizon.with_setup("Starting the server", &["servers"]).await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
