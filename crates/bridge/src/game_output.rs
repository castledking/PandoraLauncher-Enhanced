#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameOutputLogLevel {
    Fatal,
    Error,
    Warn,
    Info,
    Debug,
    Trace,
    Other,
}

impl GameOutputLogLevel {
    /// The level as it is shown and copied, kept in one place so the shaped column and
    /// the text put on the clipboard can't drift apart.
    pub fn name(self) -> &'static str {
        match self {
            GameOutputLogLevel::Fatal => "FATAL",
            GameOutputLogLevel::Error => "ERROR",
            GameOutputLogLevel::Warn => "WARN",
            GameOutputLogLevel::Info => "INFO",
            GameOutputLogLevel::Debug => "DEBUG",
            GameOutputLogLevel::Trace => "TRACE",
            GameOutputLogLevel::Other => "OTHER",
        }
    }
}

/// "13:25:05", or "13:25:05.123" as NeoForge prints it
pub fn is_log_clock(text: &str) -> bool {
    let (clock, fraction) = text.split_once('.').unwrap_or((text, "0"));
    let bytes = clock.as_bytes();
    bytes.len() == 8
        && bytes[2] == b':'
        && bytes[5] == b':'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 2 || index == 5 || byte.is_ascii_digit())
        && !fraction.is_empty()
        && fraction.bytes().all(|byte| byte.is_ascii_digit())
}

/// The live console replaces this prefix with columns. Saved logs keep it and color just the level.
pub struct LogPrefix<'a> {
    pub level: GameOutputLogLevel,
    pub range: std::ops::Range<usize>,
    pub rest: &'a str,
}

pub fn log_prefix(line: &str) -> Option<LogPrefix<'_>> {
    let (label, rest) = split_prefix(line)?;
    let label = label.trim();
    let level = parse_log_level(label)?;
    let start = line[..line.len() - rest.len()].rfind(label)?;
    Some(LogPrefix {
        level,
        range: start..start + label.len(),
        rest,
    })
}

fn split_prefix(line: &str) -> Option<(&str, &str)> {
    // Up to 1.6: "2011-07-08 13:25:05 [INFO] message", which CraftBukkit prints without the date
    if line.starts_with(|c: char| c.is_ascii_digit()) {
        let (first, body) = line.split_once(' ')?;
        if is_log_clock(first) && !body.trim_start().starts_with('[') {
            return body.trim_start().split_once(char::is_whitespace);
        }
        let (time, rest) = line.split_once(" [")?;
        let clock = time.split_once(' ').map_or(time, |(_, clock)| clock);
        let (level, rest) = rest.split_once(']')?;
        return is_log_clock(clock).then_some((level, rest.strip_prefix(' ').unwrap_or(rest)));
    }

    let after_bracket = line.strip_prefix('[')?;
    let (head, rest) = after_bracket.split_once(']')?;

    // Some Forge logs include a date before the clock.
    let head = head
        .split_once(' ')
        .filter(|(date, _)| date.chars().next().is_some_and(|c| c.is_ascii_digit()) && !date.contains(':'))
        .map_or(head, |(_, time)| time);
    // Paper and Spigot: "[13:25:05 INFO]: message"
    if let Some((time, level)) = head.split_once(' ')
        && is_log_clock(time)
    {
        let rest = rest
            .strip_prefix(": ")
            .or_else(|| rest.strip_prefix(':'))
            .or_else(|| rest.strip_prefix(' '))
            .unwrap_or(rest);
        return Some((level, rest));
    }

    // log4j's default, used by vanilla, Fabric and Forge: "[13:25:05] [Server thread/INFO]: message"
    if is_log_clock(head) {
        let rest = rest.trim_start().strip_prefix('[')?;
        let (thread_and_level, rest) = rest.split_once(']')?;
        let level = thread_and_level.rsplit_once('/').map_or(thread_and_level, |(_, level)| level);
        let rest = rest
            .strip_prefix(": ")
            .or_else(|| rest.strip_prefix(':'))
            .or_else(|| rest.strip_prefix(' '))
            .unwrap_or(rest);
        return Some((level, rest));
    }

    // A logger without a timestamp may start with just "[WARN]".
    Some((head, rest.trim_start()))
}

pub fn parse_log_level(level: &str) -> Option<GameOutputLogLevel> {
    Some(match level.trim() {
        "FATAL" => GameOutputLogLevel::Fatal,
        "ERROR" | "SEVERE" => GameOutputLogLevel::Error,
        "WARN" | "WARNING" => GameOutputLogLevel::Warn,
        "INFO" => GameOutputLogLevel::Info,
        "DEBUG" => GameOutputLogLevel::Debug,
        "TRACE" => GameOutputLogLevel::Trace,
        _ => return None,
    })
}

#[test]
fn finds_the_level_in_client_server_and_plugin_logs_without_changing_the_line() {
    for (line, label, level) in [
        ("[12:34:56] [Render thread/WARN]: test", "WARN", GameOutputLogLevel::Warn),
        ("[12:34:56 ERROR]: test", "ERROR", GameOutputLogLevel::Error),
        ("2011-07-08 12:34:56 [SEVERE] test", "SEVERE", GameOutputLogLevel::Error),
        ("[28Dec2026 12:34:56.124] [main/DEBUG] [mod]: test", "DEBUG", GameOutputLogLevel::Debug),
        ("12:34:56.124  INFO test", "INFO", GameOutputLogLevel::Info),
        ("[FATAL] test", "FATAL", GameOutputLogLevel::Fatal),
    ] {
        let prefix = log_prefix(line).unwrap();
        assert_eq!(&line[prefix.range], label);
        assert_eq!(prefix.level, level);
    }
    assert!(log_prefix("a message mentioning [ERROR]").is_none());
    assert!(log_prefix("    at foo.bar()").is_none());
}
