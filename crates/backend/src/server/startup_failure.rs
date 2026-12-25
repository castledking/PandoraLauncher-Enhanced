//! Works out why a server failed to start from what it printed.
//!
//! The reason is rarely the first error. Java's own notices come first on stderr, plugins log errors
//! the server carries on from, and "Failed to load datapacks" is only a warning, with the actual
//! cause in the stack trace after it. So each log message is kept together with the lines that
//! follow it, and the best explanation is picked once the server has exited.

use bridge::game_output::GameOutputLogLevel;

use super::strip_ansi_escapes;

/// Long enough for Fabric's description of an incompatible mod
const MAX_REASON_CHARS: usize = 400;
const MAX_DETAILS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StartupFailure {
    /// Completes "Server 'x' failed to start: "
    pub reason: String,
    /// Whether the server would only fail the same way if it was started again
    pub permanent: bool,
}

/// How well a message explains the failure, worst first
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    /// Something on stderr that reads like an error
    Stderr,
    /// An error the server may well have carried on from
    Error,
    /// What the server printed as it gave up
    Fatal,
    /// A known problem, with what to do about it
    Recognized,
}

/// A log message and the lines printed after it that belong to it
#[derive(Default)]
struct Entry {
    level: Option<GameOutputLogLevel>,
    text: String,
    exception: Option<Exception>,
    /// Lines that aren't part of a stack trace
    details: Vec<String>,
}

#[derive(Default, Clone)]
struct Exception {
    text: String,
    /// The last "Caused by"
    cause: Option<String>,
    /// The plugin jar closest to where it was thrown. Paper names it in the stack trace
    plugin: Option<String>,
    /// Another exception follows in the same message, so later causes aren't this one's
    ended: bool,
}

#[derive(Default)]
pub(super) struct StartupFailureDetector {
    stdout: Entry,
    stderr: Entry,
    /// The first thing in a datapack that couldn't be loaded, logged before the server gives up on it
    datapack_error: Option<Exception>,
    best: Option<(Rank, StartupFailure)>,
    /// Whether the server has got as far as logging anything itself
    logging: bool,
    stopping: bool,
}

impl StartupFailureDetector {
    /// Takes the next line of output. `level` is the one in the line's own log prefix, which `line` no
    /// longer has, or `None` if it had no prefix.
    pub fn push(&mut self, from_stderr: bool, level: Option<GameOutputLogLevel>, line: &str) {
        let line = strip_ansi_escapes(line);
        let line = line.trim_end();
        if line.is_empty() {
            return;
        }

        self.logging |= level.is_some();
        let starts_message = starts_message(line) || (!self.logging && is_java_error(line));
        let entry = if from_stderr {
            &mut self.stderr
        } else {
            &mut self.stdout
        };
        // Nothing on stderr has a prefix, so there a new message is anything that isn't clearly part of the last one
        let continues =
            level.is_none() && (!from_stderr || line.starts_with([' ', '\t']) || line.starts_with("Caused by: "));
        if continues && !starts_message {
            entry.add_line(line);
            return;
        }

        let finished = std::mem::replace(entry, Entry::new(level, line));
        self.consider(finished, from_stderr);
    }

    /// The reason the server failed, once there's no more output.
    pub fn finish(mut self) -> Option<StartupFailure> {
        let stdout = std::mem::take(&mut self.stdout);
        self.consider(stdout, false);
        let stderr = std::mem::take(&mut self.stderr);
        self.consider(stderr, true);
        self.best.map(|(_, failure)| failure)
    }

    fn consider(&mut self, entry: Entry, from_stderr: bool) {
        if entry.text.contains("Registry loading errors") {
            self.datapack_error = self.datapack_error.take().or_else(|| entry.exception.clone());
        }
        if matches!(entry.text.as_str(), "Stopping server" | "Stopping the server") {
            self.stopping = true;
        }

        let Some((rank, reason)) = self.explain(&entry, from_stderr) else {
            return;
        };
        let better = match &self.best {
            // The first failure is what stopped the server, and later ones follow from it. For ordinary
            // errors, the closer to the end the likelier it is to matter.
            Some((best, _)) => rank > *best || (rank == *best && rank < Rank::Fatal),
            None => true,
        };
        if better {
            let failure = StartupFailure {
                reason: truncate(&reason),
                permanent: rank == Rank::Recognized,
            };
            self.best = Some((rank, failure));
        }
    }

    fn explain(&self, entry: &Entry, from_stderr: bool) -> Option<(Rank, String)> {
        let text = entry.text.as_str();

        if text.starts_with("Failed to load datapacks, can't proceed") {
            return Some((Rank::Recognized, self.explain_datapacks(entry)));
        }
        if text.starts_with("Incompatible mod") {
            return Some((Rank::Recognized, explain_fabric_mods(entry)));
        }
        if text.starts_with("Missing or unsupported mandatory dependencies") {
            return Some((Rank::Recognized, explain_forge_mods(entry)));
        }
        if text.contains("This world was created by an incompatible version")
            || text.contains("This world must be opened in an older version")
        {
            return Some((Rank::Recognized, text.to_owned()));
        }

        if text.contains("Encountered an unexpected exception")
            || text.contains("Failed to start the minecraft server")
            || text.starts_with("Exception in thread ")
        {
            return Some((Rank::Fatal, entry.describe()));
        }
        // Rust's panics, for Pumpkin
        if text.contains(" panicked at ") {
            return Some((Rank::Fatal, entry.details.first().cloned().unwrap_or_else(|| text.to_owned())));
        }
        if !self.logging && is_java_error(text) {
            return Some((Rank::Fatal, entry.describe()));
        }

        if self.stopping
            || text.starts_with("This crash report has been saved to")
            || !text.contains(char::is_alphabetic)
        {
            return None;
        }
        if matches!(entry.level, Some(GameOutputLogLevel::Error | GameOutputLogLevel::Fatal)) {
            return Some((Rank::Error, entry.describe()));
        }
        (from_stderr && reads_like_an_error(text)).then(|| (Rank::Stderr, entry.describe()))
    }

    fn explain_datapacks(&self, entry: &Entry) -> String {
        if let Some(error) = &self.datapack_error {
            // "Failed to parse test:bad from pack file/broken"
            if let Some((element, pack)) = error.message().rsplit_once(" from pack ") {
                let element = element.strip_prefix("Failed to parse ").unwrap_or(element);
                let cause = error
                    .cause
                    .as_deref()
                    .map(|cause| format!(": {}", first_problem(cause)))
                    .unwrap_or_default();
                return format!(
                    "the datapack '{}' couldn't be loaded. Fix or remove it, then start the server again. The problem \
                     is in {element}{cause}",
                    pack.strip_prefix("file/").unwrap_or(pack)
                );
            }
            return format!("a datapack couldn't be loaded. {}", error.describe());
        }

        let Some(exception) = &entry.exception else {
            return entry.text.clone();
        };
        let cause = message_of(exception.cause.as_deref().unwrap_or(&exception.text));
        // The server blames datapacks for this too. Minecraft 26.1 moved these settings out of level.dat, so an
        // older version finds none of them in a world that has been opened in a newer one.
        if cause.contains("No key dimensions in MapLike[{}]") {
            return "the world's settings are missing, which usually means it was last opened in a newer Minecraft \
                    version. Switch the server back to that version, or restore a backup of the world."
                .to_owned();
        }
        if cause.contains("Overworld settings missing") {
            return "the world's settings are missing or damaged. Restore a backup of the world, or use a new one."
                .to_owned();
        }
        format!("the server couldn't load its datapacks. {}", first_problem(cause))
    }
}

impl Entry {
    fn new(level: Option<GameOutputLogLevel>, text: &str) -> Self {
        let text = text.trim();
        // Forge puts the logger's name here: "[net.minecraftforge.fml.loading.ModSorter/LOADING]: message"
        let text = text
            .strip_prefix('[')
            .and_then(|rest| rest.split_once("]: "))
            .filter(|(logger, _)| !logger.contains(char::is_whitespace))
            .map_or(text, |(_, message)| message);
        let exception = text
            .strip_prefix("Exception in thread ")
            .and_then(|rest| rest.rsplit_once("\" ").map(|(_, exception)| exception).or(Some(rest)))
            .or_else(|| is_exception(text).then_some(text))
            .map(Exception::new);
        Self {
            level,
            text: text.to_owned(),
            exception,
            details: Vec::new(),
        }
    }

    fn add_line(&mut self, line: &str) {
        if is_exception(line) {
            match &mut self.exception {
                Some(exception) => exception.ended = true,
                None => self.exception = Some(Exception::new(line)),
            }
            return;
        }

        let trimmed = line.trim_start();
        // An indented "Caused by" belongs to a suppressed exception
        if let Some(cause) = line.strip_prefix("Caused by: ") {
            if let Some(exception) = self.exception.as_mut().filter(|exception| !exception.ended) {
                exception.cause = Some(cause.to_owned());
            }
        } else if let Some(frame) = trimmed.strip_prefix("at ").filter(|_| line != trimmed) {
            if let Some(exception) = self.exception.as_mut().filter(|exception| !exception.ended)
                && exception.plugin.is_none()
                && let Some((jar, _)) = frame.split_once(".jar//")
            {
                exception.plugin = Some(format!("{jar}.jar"));
            }
        } else if !trimmed.starts_with("... ")
            && !trimmed.starts_with("Suppressed: ")
            && !trimmed.starts_with("Caused by: ")
            && self.details.len() < MAX_DETAILS
        {
            self.details.push(trimmed.to_owned());
        }
    }

    fn describe(&self) -> String {
        let is_only_a_heading = self.text.contains("Encountered an unexpected exception")
            || self.text.contains("Failed to start the minecraft server")
            || self.text.starts_with("Exception in thread ");
        match &self.exception {
            Some(exception) if is_only_a_heading || exception.text == self.text => exception.describe(),
            Some(exception) => format!("{} ({})", self.text, exception.describe()),
            None => match self.details.first() {
                Some(detail) => format!("{} {detail}", self.text),
                None => self.text.clone(),
            },
        }
    }
}

impl Exception {
    fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            ..Self::default()
        }
    }

    fn message(&self) -> &str {
        message_of(&self.text)
    }

    fn describe(&self) -> String {
        let text = without_package(&self.text);
        let mut description = match self.cause.as_deref() {
            // Wrappers that only repeat what they wrap, or say nothing
            Some(cause) if self.text.contains(cause) || !self.text.contains(": ") => without_package(cause).to_owned(),
            Some(cause) if !text.contains(message_of(cause)) => format!("{text} ({})", without_package(cause)),
            _ => text.to_owned(),
        };
        if let Some(plugin) = &self.plugin {
            description = format!("{description} (from {plugin})");
        }
        description
    }
}

/// Fabric's "Incompatible mods found!", followed by suggestions and then what is actually wrong:
/// "- Mod 'A' (a) 1.0 requires version 2 of 'B' (b), but only the wrong version is present: 1!"
fn explain_fabric_mods(entry: &Entry) -> String {
    let after_heading = entry
        .details
        .iter()
        .position(|line| line.starts_with("More details"))
        .map_or(0, |at| at + 1);
    let mut problems = entry.details[after_heading..].iter().filter_map(|line| line.strip_prefix("- "));
    match problems.next() {
        Some(first) => with_more(first, problems.count()),
        None => INCOMPATIBLE_MODS.to_owned(),
    }
}

/// Forge and NeoForge list each problem as
/// "Mod ID: 'b', Requested by: 'a', Expected range: '[2,)', Actual version: '[MISSING]'"
fn explain_forge_mods(entry: &Entry) -> String {
    let mut problems = entry.details.iter().filter(|line| line.starts_with("Mod ID: "));
    let Some(first) = problems.next() else {
        return INCOMPATIBLE_MODS.to_owned();
    };
    let values: Vec<&str> = first.split('\'').skip(1).step_by(2).collect();
    let first = match values[..] {
        [needed, by, range, actual] => {
            // "[2,)" is the usual kind of range
            let version = match range.strip_prefix('[').and_then(|range| range.strip_suffix(",)")) {
                Some(oldest) => format!("{oldest} or newer"),
                None => range.to_owned(),
            };
            let found = match actual {
                "[MISSING]" => "it isn't installed".to_owned(),
                actual => format!("{actual} is installed"),
            };
            format!("the mod '{by}' needs '{needed}' {version}, but {found}.")
        },
        _ => first.to_owned(),
    };
    with_more(&first, problems.count())
}

const INCOMPATIBLE_MODS: &str =
    "some mods are incompatible with the game or each other. See the Console tab for which ones.";

fn with_more(first: &str, more: usize) -> String {
    match more {
        0 => first.to_owned(),
        more => format!("{} ({more} more in the Console tab)", truncate_to(first, MAX_REASON_CHARS - 40)),
    }
}

/// Messages without a log prefix, which would otherwise be taken for part of the one before
fn starts_message(line: &str) -> bool {
    line.starts_with("Exception in thread ") || (line.starts_with("thread '") && line.contains(" panicked at "))
}

/// How Java reports that it couldn't start the server at all
fn is_java_error(line: &str) -> bool {
    line.starts_with("Error: ") || line.starts_with("Error occurred during initialization of VM")
}

fn reads_like_an_error(line: &str) -> bool {
    // Java's own notices, such as "Picked up JAVA_TOOL_OPTIONS: ..."
    if line.starts_with("WARNING: ") || line.starts_with("Picked up ") || line.contains(" WARN ") {
        return false;
    }
    let line = line.to_ascii_lowercase();
    ["error", "exception", "failed", "could not", "unable to", "cannot"]
        .iter()
        .any(|word| line.contains(word))
}

/// Whether a line is "some.package.SomeException: message"
fn is_exception(line: &str) -> bool {
    let class = line.split_once(": ").map_or(line, |(class, _)| class).trim_end_matches(':');
    class.contains('.')
        && !class.contains(|c: char| c.is_whitespace() || matches!(c, '/' | '(' | '\''))
        && ["Exception", "Error", "Throwable"].iter().any(|suffix| class.ends_with(suffix))
}

/// "some.package.Outer$SomeException: message" as "SomeException: message"
fn without_package(exception: &str) -> &str {
    let class_end = exception.find(':').unwrap_or(exception.len());
    let name_start = exception[..class_end].rfind(['.', '$']).map_or(0, |dot| dot + 1);
    &exception[name_start..]
}

/// The message of "some.package.SomeException: message"
fn message_of(text: &str) -> &str {
    match text.split_once(": ") {
        Some((_, message)) if is_exception(text) => message,
        _ => text,
    }
}

/// The first of the problems Minecraft lists separated by semicolons, which for a datapack is one for
/// each key it couldn't read
fn first_problem(cause: &str) -> &str {
    let message = message_of(cause);
    message.split_once("; ").map_or(message, |(first, _)| first)
}

fn truncate(text: &str) -> String {
    truncate_to(text, MAX_REASON_CHARS)
}

fn truncate_to(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds output as the launcher gets it: "E|" lines are from stderr, the rest from stdout
    fn failure(output: &str) -> Option<StartupFailure> {
        let mut detector = StartupFailureDetector::default();
        for line in output.lines() {
            let (from_stderr, line) = match line.strip_prefix("E|") {
                Some(line) => (true, line),
                None => (false, line.strip_prefix("O|").unwrap_or(line)),
            };
            let line = strip_ansi_escapes(line);
            match super::super::split_server_log_prefix(&line) {
                Some((level, text)) => detector.push(from_stderr, Some(level), text),
                None => detector.push(from_stderr, None, &line),
            }
        }
        detector.finish()
    }

    fn reason(output: &str) -> String {
        failure(output).expect("a reason").reason
    }

    /// What Java prints before the server says anything
    const JAVA_NOTICES: &str = "\
E|Picked up JAVA_TOOL_OPTIONS: -Djavax.net.ssl.trustStore=/custom_cacerts
E|2026-12-24T23:59:51.667723101Z ServerMain WARN Advanced terminal features are not available in this environment
E|WARNING: A terminally deprecated method in sun.misc.Unsafe has been called
E|WARNING: sun.misc.Unsafe::objectFieldOffset has been called by org.joml.MemUtil$MemUtilUnsafe
O|[15:59:51 INFO]: [bootstrap] Loading Paper 1.21.11-133-ver/1.21.11@55000b1 for Minecraft 1.21.11
";

    #[test]
    fn java_notices_are_not_a_reason() {
        assert_eq!(failure(JAVA_NOTICES), None);
    }

    #[test]
    fn names_the_datapack_that_could_not_be_loaded() {
        // From Paper 26.4, which colours whole lines
        let output = format!(
            "{JAVA_NOTICES}\
O|\x1b[31;1m[15:59:55 ERROR]: Registry loading errors:
O|> Errors in registry minecraft:worldgen/biome:
O|>> Errors in element test:bad:
O|java.lang.IllegalStateException: Failed to parse test:bad from pack file/broken
O|\tat net.minecraft.server.WorldLoader.load(WorldLoader.java:45)
O|Caused by: java.lang.IllegalStateException: No key features in MapLike[{{\"a\":1}}]; No key carvers in MapLike[{{}}]
O|\t... 9 more
O|>> Errors in element test:other:
O|java.lang.IllegalStateException: Failed to parse test:other from pack file/another
O|Caused by: java.lang.IllegalStateException: Not a number
O|\x1b[m\x1b[33;1m[15:59:56 WARN]: Failed to load datapacks, can't proceed with server load. You can either fix your datapacks or reset to vanilla with --safeMode
O|java.util.concurrent.ExecutionException: net.minecraft.ReportedException: Registry Loading
O|\tat java.base/java.util.concurrent.CompletableFuture.get(CompletableFuture.java:2094) ~[?:?]
O|Caused by: net.minecraft.ReportedException: Registry Loading
O|Caused by: java.lang.IllegalStateException: Failed to load registries due to errors
O|[15:59:57 INFO]: [ReobfServer] Done remapping server in 3513ms."
        );
        let failure = failure(&output).unwrap();
        assert_eq!(
            failure.reason,
            "the datapack 'broken' couldn't be loaded. Fix or remove it, then start the server again. The problem is \
             in test:bad: No key features in MapLike[{\"a\":1}]"
        );
        assert!(failure.permanent);
    }

    #[test]
    fn a_world_from_a_newer_version_is_not_blamed_on_datapacks() {
        let output = format!(
            "{JAVA_NOTICES}\
O|[15:59:56 WARN]: Missing data pack file/Terralith_v2.6.5+26.3.zip
O|[15:59:57 WARN]: Failed to load datapacks, can't proceed with server load. You can either fix your datapacks or reset to vanilla with --safeMode
O|java.util.concurrent.ExecutionException: java.lang.IllegalStateException: No key dimensions in MapLike[{{}}]; No key seed in MapLike[{{}}]
O|\tat net.minecraft.server.Main.main(Main.java:283) ~[paper-1.21.11.jar:1.21.11-133-55000b1]
O|Caused by: java.lang.IllegalStateException: No key dimensions in MapLike[{{}}]; No key seed in MapLike[{{}}]
O|\t... 4 more"
        );
        assert!(reason(&output).contains("last opened in a newer Minecraft version"));
    }

    #[test]
    fn says_which_fabric_mod_is_incompatible() {
        let output = "\
[08:04:06] [main/WARN]: Mod resolution failed
[08:04:06] [main/ERROR]: Incompatible mods found!
net.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!
A potential solution has been determined, this may resolve your problem:
\t - Replace mod 'Claims' (claims) 19.3.6 with any version that is compatible with:
\t\t - minecraft 1.21.1
More details:
\t - Mod 'Claims' (claims) 19.3.6 requires version 26.1 of 'Minecraft' (minecraft), but only the wrong version is present: 1.21.1!
\tat net.fabricmc.loader.impl.FormattedException.ofLocalized(FormattedException.java:51) ~[fabric-loader-0.20.1.jar:?]";
        assert_eq!(
            reason(output),
            "Mod 'Claims' (claims) 19.3.6 requires version 26.1 of 'Minecraft' (minecraft), but only the wrong version \
             is present: 1.21.1!"
        );
    }

    #[test]
    fn says_what_a_forge_mod_is_missing() {
        // From NeoForge 21.1
        let output = "\
O|\x1b[m\x1b[1;31m[16:03:19.524] [main/ERROR] [loading.ModSorter/LOADING]: Missing or unsupported mandatory dependencies:
O|\tMod ID: 'cloth_config', Requested by: 'needy', Expected range: '[15,)', Actual version: '[MISSING]'
O|\tMod ID: 'jade', Requested by: 'needy', Expected range: '[2,)', Actual version: '1.0'
O|\x1b[m[16:03:24] [main/ERROR] [minecraft/Main]: Failed to start the minecraft server
O|net.neoforged.fml.ModLoadingException: Loading errors encountered:";
        assert_eq!(
            reason(output),
            "the mod 'needy' needs 'cloth_config' 15 or newer, but it isn't installed. (1 more in the Console tab)"
        );
    }

    #[test]
    fn a_crash_wins_over_errors_the_server_carried_on_from() {
        let output = "\
[23:43:46] [Server thread/ERROR]: [ServerManager] Could not create permissions.yml: No such file or directory
[23:44:27] [Server thread/ERROR]: Encountered an unexpected exception
com.sk89q.worldedit.extension.platform.NoCapablePlatformException: Not all platforms have been registered yet!
\tat FastAsyncWorldEdit-Paper-2.15.3.jar//com.sk89q.worldedit.WorldEdit.getConfiguration(WorldEdit.java:910)
\tat net.minecraft.server.MinecraftServer.runServer(MinecraftServer.java:1248)
[23:44:28] [Server thread/ERROR]: This crash report has been saved to: /server/crash-reports/crash-server.txt
[23:44:28] [Server thread/INFO]: Stopping server
[23:44:28] [Server thread/ERROR]: Error occurred while disabling Example v1.0";
        let failure = failure(output).unwrap();
        assert_eq!(
            failure.reason,
            "NoCapablePlatformException: Not all platforms have been registered yet! (from \
             FastAsyncWorldEdit-Paper-2.15.3.jar)"
        );
        assert!(!failure.permanent);
    }

    #[test]
    fn falls_back_to_the_last_error_before_the_server_stopped() {
        let output = "\
[10:00:00] [Server thread/ERROR]: First problem
[10:00:01] [Server thread/ERROR]: Unable to load the world
java.io.IOException: Not in GZIP format
[10:00:02] [Server thread/ERROR]: ------------------------------
[10:00:03] [Server thread/INFO]: Stopping server
[10:00:04] [Server thread/ERROR]: Problem while stopping";
        assert_eq!(reason(output), "Unable to load the world (IOException: Not in GZIP format)");
    }

    #[test]
    fn explains_failures_before_the_server_has_a_log() {
        assert_eq!(
            reason(
                "E|Picked up JAVA_TOOL_OPTIONS: -Dx=y\nE|Error: Could not find or load main class nogui\n\
                 E|Caused by: java.lang.ClassNotFoundException: nogui"
            ),
            "Error: Could not find or load main class nogui"
        );
        assert_eq!(
            reason(
                "E|Exception in thread \"main\" java.lang.reflect.InvocationTargetException\n\
                 E|\tat java.base/java.lang.reflect.Method.invoke(Method.java:565)\n\
                 E|Caused by: java.lang.IllegalArgumentException: Unknown option"
            ),
            "IllegalArgumentException: Unknown option"
        );
    }

    #[test]
    fn a_stray_line_from_a_mod_is_not_the_reason() {
        let output = "\
[10:00:00] [main/INFO]: Loading Minecraft 1.21.1 with Fabric Loader 0.20.1
Error: no config found, using the defaults
[10:00:01] [main/ERROR]: Failed to start the minecraft server
java.lang.IllegalStateException: Something important";
        assert_eq!(reason(output), "IllegalStateException: Something important");
    }

    #[test]
    fn long_reasons_are_cut_between_characters() {
        let reason = reason(&format!("[10:00:00 ERROR]: {}", "é".repeat(1000)));
        assert_eq!(reason.chars().count(), MAX_REASON_CHARS + 1);
        assert!(reason.ends_with('…'));
    }
}
