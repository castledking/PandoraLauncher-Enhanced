//! Linux display preflight and recovery for client launches.
//!
//! The Java child normally inherits Pandora's whole process environment. That
//! environment can be older than the graphical session because a second
//! Pandora launch hands over to an already-running process. This module
//! validates the display actually reachable at game-launch time and only
//! repairs missing or demonstrably stale values.

use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs,
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    os::{
        linux::net::SocketAddrExt,
        unix::{
            ffi::OsStringExt,
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    time::Duration,
};

use schema::{
    instance::{AUTO_LIBRARY_PATH_GLFW, InstanceConfiguration, LinuxGraphicsBackend, LwjglLibraryPath},
    version::MinecraftVersion,
};

const KEYS: [&str; 5] = [
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_TYPE",
];
const PROBE_TIMEOUT: Duration = Duration::from_millis(750);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SessionEnv {
    display: Option<OsString>,
    wayland_display: Option<OsString>,
    xauthority: Option<OsString>,
    xdg_runtime_dir: Option<OsString>,
    xdg_session_type: Option<OsString>,
}

impl SessionEnv {
    fn from_process() -> Self {
        Self {
            display: present_env("DISPLAY"),
            wayland_display: present_env("WAYLAND_DISPLAY"),
            xauthority: present_env("XAUTHORITY"),
            xdg_runtime_dir: present_env("XDG_RUNTIME_DIR"),
            xdg_session_type: present_env("XDG_SESSION_TYPE"),
        }
    }

    fn get(&self, key: &str) -> Option<&OsString> {
        match key {
            "DISPLAY" => self.display.as_ref(),
            "WAYLAND_DISPLAY" => self.wayland_display.as_ref(),
            "XAUTHORITY" => self.xauthority.as_ref(),
            "XDG_RUNTIME_DIR" => self.xdg_runtime_dir.as_ref(),
            "XDG_SESSION_TYPE" => self.xdg_session_type.as_ref(),
            _ => None,
        }
    }

    fn set(&mut self, key: &str, value: Option<OsString>) {
        match key {
            "DISPLAY" => self.display = value,
            "WAYLAND_DISPLAY" => self.wayland_display = value,
            "XAUTHORITY" => self.xauthority = value,
            "XDG_RUNTIME_DIR" => self.xdg_runtime_dir = value,
            "XDG_SESSION_TYPE" => self.xdg_session_type = value,
            _ => {},
        }
    }

    fn describe(&self) -> String {
        KEYS.iter()
            .map(|key| format!("{key}={}", self.get(key).map(|v| v.to_string_lossy()).unwrap_or_default()))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn present_env(key: &str) -> Option<OsString> {
    std::env::var_os(key).filter(|value| !value.is_empty())
}

fn parse_systemd_environment(bytes: &[u8]) -> SessionEnv {
    let mut env = SessionEnv::default();
    for line in bytes.split(|byte| *byte == b'\n') {
        let Some(eq) = line.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let Ok(key) = std::str::from_utf8(&line[..eq]) else {
            continue;
        };
        if KEYS.contains(&key) {
            let value = OsString::from_vec(line[eq + 1..].to_vec());
            if !value.is_empty() {
                env.set(key, Some(value));
            }
        }
    }
    env
}

fn systemd_user_environment() -> Option<SessionEnv> {
    if !command::is_command_available("systemctl") {
        return None;
    }
    let output = std::process::Command::new("systemctl")
        .args(["--user", "show-environment"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let env = parse_systemd_environment(&output.stdout);
    (env.display.is_some() || env.wayland_display.is_some() || env.xdg_runtime_dir.is_some()).then_some(env)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Probe {
    Healthy,
    NotConfigured,
    Missing(String),
    AuthFailed(String),
    Failed(String),
    Unsupported(String),
}

impl Probe {
    fn healthy(&self) -> bool {
        matches!(self, Self::Healthy)
    }

    fn describe(&self) -> String {
        match self {
            Self::Healthy => "healthy".to_owned(),
            Self::NotConfigured => "not configured".to_owned(),
            Self::Missing(detail) => format!("missing ({detail})"),
            Self::AuthFailed(detail) => format!("authentication failed ({detail})"),
            Self::Failed(detail) => format!("unreachable ({detail})"),
            Self::Unsupported(detail) => format!("unsupported ({detail})"),
        }
    }
}

fn hostname() -> String {
    fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_owned())
        .unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct XAuthCookie {
    name: Vec<u8>,
    data: Vec<u8>,
}

fn take_card16(input: &mut &[u8]) -> Option<usize> {
    let (bytes, rest) = input.split_at_checked(2)?;
    *input = rest;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]) as usize)
}

fn take_bytes<'a>(input: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let (bytes, rest) = input.split_at_checked(len)?;
    *input = rest;
    Some(bytes)
}

/// Finds an `MIT-MAGIC-COOKIE-1` (or any named) cookie for a local display in
/// the classic big-endian card16 Xauthority record format.
fn cookie_for_display(
    bytes: &[u8],
    display_number: Option<u32>,
    local_hostname: &str,
    local: bool,
) -> Option<XAuthCookie> {
    let mut rest = bytes;
    while !rest.is_empty() {
        let family = take_card16(&mut rest)?;
        let address_len = take_card16(&mut rest)?;
        let address = take_bytes(&mut rest, address_len)?;
        let display_len = take_card16(&mut rest)?;
        let display = take_bytes(&mut rest, display_len)?;
        let name_len = take_card16(&mut rest)?;
        let name = take_bytes(&mut rest, name_len)?;
        let data_len = take_card16(&mut rest)?;
        let data = take_bytes(&mut rest, data_len)?;

        let display_matches = display.is_empty()
            || std::str::from_utf8(display).ok().and_then(|text| text.parse::<u32>().ok()) == display_number;
        let family_matches = match family {
            65535 => true,                                                                // FamilyWild
            256 => local && (address.is_empty() || address == local_hostname.as_bytes()), // FamilyLocal
            252 => local,                                                                 // FamilyLocalHost
            0 => !local, // FamilyInternet; address bytes are a binary IP
            _ => false,
        };
        if display_matches && family_matches && !name.is_empty() {
            return Some(XAuthCookie {
                name: name.to_vec(),
                data: data.to_vec(),
            });
        }
    }
    None
}

fn load_xauth_cookie(path: &Path, display_number: Option<u32>, local: bool) -> Option<XAuthCookie> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > 1_000_000 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    cookie_for_display(&bytes, display_number, &hostname(), local)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum X11Transport {
    Local(Option<u32>),
    Tcp {
        host: String,
        port: u16,
        number: Option<u32>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedDisplay {
    transport: X11Transport,
    number: Option<u32>,
}

impl ParsedDisplay {
    fn is_local(&self) -> bool {
        matches!(self.transport, X11Transport::Local(_))
    }
}

fn parse_display(raw: &str) -> Result<ParsedDisplay, Probe> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(Probe::NotConfigured);
    }
    if raw.contains("::") {
        return Err(Probe::Unsupported(format!("DISPLAY {raw:?} uses an unsupported transport")));
    }
    let Some((host, rest)) = raw.rsplit_once(':') else {
        return Err(Probe::Unsupported(format!("DISPLAY {raw:?} has no display number")));
    };
    let number_text = rest.split('.').next().unwrap_or_default();
    if number_text.is_empty() || !number_text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Probe::Unsupported(format!("DISPLAY {raw:?} has no numeric display")));
    }
    let number = number_text.parse::<u32>().ok();
    if host.is_empty() || host == "unix" {
        return Ok(ParsedDisplay {
            transport: X11Transport::Local(number),
            number,
        });
    }
    let Some(port) = number.and_then(|n| 6000u32.checked_add(n)).and_then(|p| u16::try_from(p).ok()) else {
        return Err(Probe::Unsupported(format!("DISPLAY {raw:?} display number is out of range")));
    };
    Ok(ParsedDisplay {
        transport: X11Transport::Tcp {
            host: host.to_owned(),
            port,
            number,
        },
        number,
    })
}

fn padded_len(len: usize) -> usize {
    len.div_ceil(4) * 4
}

fn x11_handshake<S: Read + Write>(stream: &mut S, auth: Option<&XAuthCookie>) -> Probe {
    let (name, data): (&[u8], &[u8]) =
        auth.map(|cookie| (cookie.name.as_slice(), cookie.data.as_slice())).unwrap_or((&[], &[]));
    let mut request = Vec::with_capacity(12 + padded_len(name.len()) + padded_len(data.len()));
    request.push(b'l');
    request.push(0);
    request.extend_from_slice(&11u16.to_le_bytes());
    request.extend_from_slice(&0u16.to_le_bytes());
    request.extend_from_slice(&(name.len() as u16).to_le_bytes());
    request.extend_from_slice(&(data.len() as u16).to_le_bytes());
    request.extend_from_slice(&[0, 0]);
    request.extend_from_slice(name);
    request.resize(12 + padded_len(name.len()), 0);
    let data_offset = request.len();
    request.extend_from_slice(data);
    request.resize(data_offset + padded_len(data.len()), 0);

    if let Err(error) = stream.write_all(&request).and_then(|_| stream.flush()) {
        return Probe::Failed(format!("could not send X11 setup request: {error}"));
    }
    let mut header = [0u8; 8];
    if let Err(error) = stream.read_exact(&mut header) {
        return Probe::Failed(format!("could not read X11 setup reply: {error}"));
    }
    match header[0] {
        1 => Probe::Healthy,
        0 => {
            let reason_len = header[1] as usize;
            let mut reason = vec![0u8; reason_len];
            let _ = stream.read_exact(&mut reason);
            let reason = String::from_utf8_lossy(&reason).trim().to_owned();
            if reason.is_empty() {
                Probe::AuthFailed("X server rejected the setup request".to_owned())
            } else {
                Probe::AuthFailed(reason)
            }
        },
        2 => Probe::AuthFailed("X server requested additional authentication".to_owned()),
        other => Probe::Failed(format!("unexpected X11 setup reply status {other}")),
    }
}

fn classify_connect_error(error: &std::io::Error, subject: &str) -> Probe {
    match error.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
            Probe::Missing(format!("{subject} is not accepting connections: {error}"))
        },
        std::io::ErrorKind::PermissionDenied => Probe::Failed(format!("{subject} is not accessible: {error}")),
        std::io::ErrorKind::TimedOut => Probe::Failed(format!("timed out connecting to {subject}")),
        _ => Probe::Failed(format!("could not connect to {subject}: {error}")),
    }
}

fn probe_x11_display(display: &OsStr, xauthority: Option<&OsStr>) -> (Probe, Option<PathBuf>) {
    let Some(display_text) = display.to_str() else {
        return (Probe::Unsupported("DISPLAY is not valid UTF-8".to_owned()), None);
    };
    let parsed = match parse_display(display_text) {
        Ok(parsed) => parsed,
        Err(probe) => return (probe, None),
    };

    let auth_path = xauthority.map(PathBuf::from).filter(|path| path.is_file()).or_else(|| {
        present_env("HOME")
            .map(|home| PathBuf::from(home).join(".Xauthority"))
            .filter(|path| path.is_file())
    });
    let cookie = auth_path
        .as_deref()
        .and_then(|path| load_xauth_cookie(path, parsed.number, parsed.is_local()));
    let used_auth_path = cookie.as_ref().map(|_| auth_path.clone()).unwrap_or_default();

    let result = match &parsed.transport {
        X11Transport::Local(number) => {
            let Some(number) = number else {
                return (Probe::Unsupported("local DISPLAY has no display number".to_owned()), None);
            };
            let socket_path = PathBuf::from(format!("/tmp/.X11-unix/X{number}"));
            let mut last_error = None;
            let mut connected = None;
            if socket_path.exists() {
                match UnixStream::connect(&socket_path) {
                    Ok(stream) => connected = Some(stream),
                    Err(error) => last_error = Some(error),
                }
            }
            if connected.is_none() {
                match std::os::unix::net::SocketAddr::from_abstract_name(format!("/tmp/.X11-unix/X{number}").as_bytes())
                {
                    Ok(address) => match UnixStream::connect_addr(&address) {
                        Ok(stream) => connected = Some(stream),
                        Err(error) => last_error = Some(error),
                    },
                    Err(error) => last_error = Some(error),
                }
            }
            match connected {
                Some(mut stream) => {
                    let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(PROBE_TIMEOUT));
                    x11_handshake(&mut stream, cookie.as_ref())
                },
                None => last_error
                    .as_ref()
                    .map(|error| classify_connect_error(error, &format!("X11 display {display_text}")))
                    .unwrap_or_else(|| Probe::Missing(format!("no X11 socket for display {display_text}"))),
            }
        },
        X11Transport::Tcp { host, port, .. } => {
            let addresses = match (host.as_str(), *port).to_socket_addrs() {
                Ok(mut iter) => iter.next(),
                Err(error) => {
                    return (Probe::Failed(format!("could not resolve X11 host {host}: {error}")), used_auth_path);
                },
            };
            match addresses {
                Some(address) => match TcpStream::connect_timeout(&address, PROBE_TIMEOUT) {
                    Ok(mut stream) => {
                        let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
                        let _ = stream.set_write_timeout(Some(PROBE_TIMEOUT));
                        x11_handshake(&mut stream, cookie.as_ref())
                    },
                    Err(error) => classify_connect_error(&error, &format!("X11 display {display_text}")),
                },
                None => Probe::Failed(format!("X11 host {host} resolved to no addresses")),
            }
        },
    };
    (result, used_auth_path)
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

fn runtime_dir_problem(path: &Path) -> Option<String> {
    if !path.is_absolute() {
        return Some(format!("XDG_RUNTIME_DIR {} is not absolute", path.display()));
    }
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => return Some(format!("XDG_RUNTIME_DIR {} is unavailable: {error}", path.display())),
    };
    if !metadata.is_dir() {
        return Some(format!("XDG_RUNTIME_DIR {} is not a directory", path.display()));
    }
    if metadata.uid() != uid() {
        return Some(format!(
            "XDG_RUNTIME_DIR {} is owned by uid {}, not {}",
            path.display(),
            metadata.uid(),
            uid()
        ));
    }
    if metadata.mode() & 0o077 != 0 {
        return Some(format!("XDG_RUNTIME_DIR {} is accessible by other users", path.display()));
    }
    None
}

fn wayland_socket_path(env: &SessionEnv) -> Option<PathBuf> {
    let display = env.wayland_display.as_ref()?;
    let display_path = PathBuf::from(display);
    if display_path.is_absolute() {
        return Some(display_path);
    }
    env.xdg_runtime_dir.as_ref().map(|runtime| PathBuf::from(runtime).join(display_path))
}

fn probe_wayland_env(env: &SessionEnv) -> Probe {
    let Some(display) = &env.wayland_display else {
        return Probe::NotConfigured;
    };
    let Some(path) = wayland_socket_path(env) else {
        return Probe::Missing("WAYLAND_DISPLAY is relative but XDG_RUNTIME_DIR is not set".to_owned());
    };
    let metadata = match fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Probe::Missing(format!("Wayland socket {} does not exist", path.display()));
        },
        Err(error) => return Probe::Failed(format!("could not inspect Wayland socket {}: {error}", path.display())),
    };
    if !metadata.file_type().is_socket() {
        return Probe::Missing(format!("{} is not a Wayland socket", path.display()));
    }
    match UnixStream::connect(&path) {
        Ok(stream) => {
            drop(stream);
            let _ = display;
            Probe::Healthy
        },
        Err(error) => classify_connect_error(&error, &format!("Wayland display {}", display.to_string_lossy())),
    }
}

fn parse_proc_display_numbers(contents: &str) -> BTreeSet<u32> {
    let mut numbers = BTreeSet::new();
    for token in contents.split_whitespace() {
        let path = token.trim_start_matches('@');
        let Some(rest) = path.strip_prefix("/tmp/.X11-unix/X") else {
            continue;
        };
        let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        if !digits.is_empty()
            && rest[digits.len()..]
                .chars()
                .next()
                .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_')
            && let Ok(number) = digits.parse()
        {
            numbers.insert(number);
        }
    }
    numbers
}

fn discovered_display_numbers() -> Vec<u32> {
    let mut numbers = BTreeSet::new();
    if let Ok(entries) = fs::read_dir("/tmp/.X11-unix") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(rest) = name.strip_prefix('X')
                && !rest.is_empty()
                && rest.bytes().all(|byte| byte.is_ascii_digit())
                && let Ok(number) = rest.parse()
            {
                numbers.insert(number);
            }
        }
    }
    if let Ok(proc) = fs::read_to_string("/proc/net/unix") {
        numbers.extend(parse_proc_display_numbers(&proc));
    }
    numbers.into_iter().take(32).collect()
}

#[derive(Clone, Debug)]
struct Assessment {
    env: SessionEnv,
    x11: Probe,
    wayland: Probe,
}

fn assess(env: &SessionEnv) -> Assessment {
    let x11 = match &env.display {
        Some(display) => probe_x11_display(display, env.xauthority.as_deref()).0,
        None => Probe::NotConfigured,
    };
    Assessment {
        env: env.clone(),
        x11,
        wayland: probe_wayland_env(env),
    }
}

struct DiscoveredX11 {
    display: OsString,
    xauthority: Option<PathBuf>,
    probe: Probe,
}

fn discover_x11(candidates: &[&SessionEnv]) -> Option<DiscoveredX11> {
    let mut auth_sources: Vec<Option<OsString>> = Vec::new();
    for candidate in candidates {
        if let Some(auth) = &candidate.xauthority
            && !auth_sources.iter().flatten().any(|existing| existing == auth)
        {
            auth_sources.push(Some(auth.clone()));
        }
    }
    auth_sources.push(None);

    for number in discovered_display_numbers() {
        let display = OsString::from(format!(":{number}"));
        for auth in &auth_sources {
            let (probe, used_auth) = probe_x11_display(&display, auth.as_deref());
            if probe.healthy() {
                return Some(DiscoveredX11 {
                    display,
                    xauthority: used_auth,
                    probe,
                });
            }
        }
    }
    None
}

fn discover_wayland(candidates: &[&SessionEnv]) -> Option<(SessionEnv, Probe)> {
    let mut runtime_dirs: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        if let Some(runtime) = &candidate.xdg_runtime_dir {
            let path = PathBuf::from(runtime);
            if !runtime_dirs.contains(&path) {
                runtime_dirs.push(path);
            }
        }
    }
    let user_runtime = PathBuf::from(format!("/run/user/{}", uid()));
    if !runtime_dirs.contains(&user_runtime) {
        runtime_dirs.push(user_runtime);
    }

    for runtime in runtime_dirs {
        let Ok(entries) = fs::read_dir(&runtime) else {
            continue;
        };
        let mut names: Vec<OsString> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let text = name.to_string_lossy();
                (text.starts_with("wayland-") && !text.ends_with(".lock")).then_some(name)
            })
            .collect();
        names.sort();
        for name in names {
            let mut env = candidates.first().map(|env| (*env).clone()).unwrap_or_default();
            env.xdg_runtime_dir = Some(runtime.as_os_str().to_owned());
            env.wayland_display = Some(name);
            env.xdg_session_type = Some("wayland".into());
            let probe = probe_wayland_env(&env);
            if probe.healthy() {
                return Some((env, probe));
            }
        }
    }
    None
}

struct RepairedEnvironment {
    env: SessionEnv,
    x11: Probe,
    wayland: Probe,
    runtime_problem: Option<String>,
    recovered: bool,
}

fn repair_environment(inherited: SessionEnv, systemd: Option<SessionEnv>) -> RepairedEnvironment {
    let inherited_assessment = assess(&inherited);
    let systemd_assessment = systemd.as_ref().map(|env| assess(env));

    let mut env = if inherited_assessment.x11.healthy() || inherited_assessment.wayland.healthy() {
        inherited.clone()
    } else if let Some(systemd_env) = &systemd {
        systemd_env.clone()
    } else {
        inherited.clone()
    };

    let x11;
    if inherited_assessment.x11.healthy() {
        env.display = inherited.display.clone();
        env.xauthority = inherited.xauthority.clone();
        x11 = inherited_assessment.x11.clone();
    } else if let Some(assessment) = &systemd_assessment
        && assessment.x11.healthy()
    {
        env.display = assessment.env.display.clone();
        env.xauthority = assessment.env.xauthority.clone();
        x11 = assessment.x11.clone();
    } else {
        let mut candidate_refs: Vec<&SessionEnv> = vec![&inherited];
        if let Some(env) = &systemd {
            candidate_refs.push(env);
        }
        if let Some(found) = discover_x11(&candidate_refs) {
            env.display = Some(found.display);
            if let Some(auth) = found.xauthority {
                env.xauthority = Some(auth.into_os_string());
            }
            x11 = found.probe;
        } else if let Some(assessment) = &systemd_assessment {
            x11 = assessment.x11.clone();
        } else {
            x11 = inherited_assessment.x11.clone();
        }
    }

    let wayland;
    if inherited_assessment.wayland.healthy() {
        env.wayland_display = inherited.wayland_display.clone();
        env.xdg_runtime_dir = inherited.xdg_runtime_dir.clone();
        wayland = inherited_assessment.wayland.clone();
    } else if let Some(assessment) = &systemd_assessment
        && assessment.wayland.healthy()
    {
        env.wayland_display = assessment.env.wayland_display.clone();
        env.xdg_runtime_dir = assessment.env.xdg_runtime_dir.clone();
        env.xdg_session_type = assessment.env.xdg_session_type.clone();
        wayland = assessment.wayland.clone();
    } else {
        let mut candidate_refs: Vec<&SessionEnv> = vec![&env, &inherited];
        if let Some(env) = &systemd {
            candidate_refs.push(env);
        }
        if let Some((found, probe)) = discover_wayland(&candidate_refs) {
            env.wayland_display = found.wayland_display;
            env.xdg_runtime_dir = found.xdg_runtime_dir;
            env.xdg_session_type = found.xdg_session_type;
            wayland = probe;
        } else {
            wayland = probe_wayland_env(&env);
        }
    }

    let recovered = env != inherited;
    let runtime_problem = env.xdg_runtime_dir.as_deref().and_then(|runtime| runtime_dir_problem(Path::new(runtime)));
    RepairedEnvironment {
        env,
        x11,
        wayland,
        runtime_problem,
        recovered,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum WindowingStack {
    Lwjgl2,
    GlfwSeparate,
    GlfwUnified,
    GlfwDebugProperties,
    Sdl,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum NativeCapability {
    Unsupported,
    Sdl,
    DebugProperties,
    BundledWaylandGlfw,
    SystemWaylandGlfw(PathBuf),
    ExistingGlfwOverride,
}

impl NativeCapability {
    fn eligible(&self) -> bool {
        !matches!(self, Self::Unsupported)
    }

    fn describe(&self) -> String {
        match self {
            Self::Unsupported => "this Minecraft version has no launcher-selectable native Wayland path".to_owned(),
            Self::Sdl => "SDL".to_owned(),
            Self::DebugProperties => "Minecraft debug properties".to_owned(),
            Self::BundledWaylandGlfw => "bundled libglfw_wayland.so".to_owned(),
            Self::SystemWaylandGlfw(path) => format!("validated system GLFW at {}", path.display()),
            Self::ExistingGlfwOverride => "your configured GLFW override".to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectedBackend {
    X11,
    NativeWayland,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeMechanism {
    None,
    Sdl,
    DebugProperties,
    BundledWaylandGlfw,
    SystemWaylandGlfw(PathBuf),
    ExistingGlfwOverride,
}

#[derive(Clone, Debug)]
pub struct LinuxDisplayPlan {
    pub selected: SelectedBackend,
    pub mechanism: NativeMechanism,
    pub env: Vec<(OsString, OsString)>,
    pub warning: Option<String>,
    pub summary: String,
}

fn version_numbers(text: &str) -> Vec<u32> {
    let mut numbers = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            current.push(ch);
        } else if !current.is_empty() {
            if let Ok(number) = current.parse() {
                numbers.push(number);
            }
            current.clear();
            if numbers.len() >= 4 {
                break;
            }
        }
    }
    if numbers.len() < 4
        && !current.is_empty()
        && let Ok(number) = current.parse()
    {
        numbers.push(number);
    }
    numbers
}

fn version_at_least(actual: &[u32], required: &[u32]) -> bool {
    for index in 0..required.len() {
        let actual_part = actual.get(index).copied().unwrap_or_default();
        match actual_part.cmp(&required[index]) {
            std::cmp::Ordering::Greater => return true,
            std::cmp::Ordering::Less => return false,
            std::cmp::Ordering::Equal => {},
        }
    }
    true
}

fn library_version_from_names<'a>(names: &[&'a str], prefix: &str) -> Option<&'a str> {
    names.iter().find_map(|name| name.strip_prefix(prefix))
}

fn classify_windowing_stack_from_names(
    names: &[&str],
    minecraft_version: &str,
    has_legacy_arguments: bool,
) -> WindowingStack {
    if library_version_from_names(names, "org.lwjgl:lwjgl-sdl:").is_some() {
        return WindowingStack::Sdl;
    }
    if let Some(glfw_version) = library_version_from_names(names, "org.lwjgl:lwjgl-glfw:") {
        let numbers = version_numbers(glfw_version);
        if version_at_least(&numbers, &[3, 4]) {
            let minecraft_numbers = version_numbers(minecraft_version);
            if version_at_least(&minecraft_numbers, &[26, 1]) {
                return WindowingStack::GlfwDebugProperties;
            }
            return WindowingStack::GlfwUnified;
        }
        if version_at_least(&numbers, &[3, 3]) {
            return WindowingStack::GlfwUnified;
        }
        if version_at_least(&numbers, &[3, 2]) {
            return WindowingStack::GlfwSeparate;
        }
        return WindowingStack::Unknown;
    }
    if library_version_from_names(names, "org.lwjgl.lwjgl:lwjgl:").is_some() || has_legacy_arguments {
        return WindowingStack::Lwjgl2;
    }
    WindowingStack::Unknown
}

fn classify_windowing_stack(configuration: &InstanceConfiguration, version: &MinecraftVersion) -> WindowingStack {
    let names: Vec<&str> = version.libraries.iter().map(|library| library.name.as_str()).collect();
    classify_windowing_stack_from_names(
        &names,
        configuration.minecraft_version.as_str(),
        version.minecraft_arguments.is_some(),
    )
}

fn has_glfw_linux_natives(version: &MinecraftVersion) -> bool {
    version.libraries.iter().any(|library| {
        let name = library.name.as_str();
        name.starts_with("org.lwjgl:lwjgl-glfw:")
            && (name.contains(":natives-linux")
                || library
                    .downloads
                    .classifiers
                    .as_ref()
                    .is_some_and(|classifiers| classifiers.keys().any(|key| key.as_str().contains("natives-linux"))))
    })
}

fn bytes_contain(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|window| window == needle)
}

fn glfw_library_supports_wayland(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() > 128 * 1024 * 1024 {
        return false;
    }
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    bytes_contain(&bytes, b"libwayland-client.so")
        || bytes_contain(&bytes, b"libwayland-cursor.so")
        || bytes_contain(&bytes, b"libwayland-egl.so")
}

fn configured_glfw_path(configuration: &InstanceConfiguration) -> Option<(PathBuf, bool)> {
    let libraries = configuration.system_libraries.as_ref()?;
    let auto = AUTO_LIBRARY_PATH_GLFW.as_deref();
    match &libraries.glfw {
        LwjglLibraryPath::Auto => auto.map(|path| (path.to_path_buf(), false)),
        LwjglLibraryPath::AutoPreferred(path) => Some((
            if path.exists() {
                path.to_path_buf()
            } else {
                auto?.to_path_buf()
            },
            path.exists(),
        )),
        LwjglLibraryPath::Explicit(path) => Some((path.to_path_buf(), true)),
    }
}

fn native_capability(
    configuration: &InstanceConfiguration,
    version: &MinecraftVersion,
    stack: &WindowingStack,
) -> NativeCapability {
    match stack {
        WindowingStack::Sdl => NativeCapability::Sdl,
        WindowingStack::GlfwDebugProperties => NativeCapability::DebugProperties,
        WindowingStack::GlfwSeparate if has_glfw_linux_natives(version) => NativeCapability::BundledWaylandGlfw,
        WindowingStack::GlfwSeparate | WindowingStack::GlfwUnified => {
            let override_enabled =
                configuration.system_libraries.as_ref().is_some_and(|libraries| libraries.override_glfw);
            match configured_glfw_path(configuration) {
                Some((_, true)) if override_enabled => NativeCapability::ExistingGlfwOverride,
                Some((path, _)) if glfw_library_supports_wayland(&path) => NativeCapability::SystemWaylandGlfw(path),
                _ => NativeCapability::Unsupported,
            }
        },
        WindowingStack::Lwjgl2 | WindowingStack::Unknown => NativeCapability::Unsupported,
    }
}

/// Whether Minecraft will draw with OpenGL instead of Vulkan: the Graphics API picked in its video
/// settings, or else the version's default, which became Vulkan in 26.4
fn renders_with_opengl(minecraft_version: &str, options: &str) -> bool {
    let picked = options.lines().find_map(|line| line.strip_prefix("preferredGraphicsBackend:"));
    match picked.map(|value| value.trim().trim_matches('"')) {
        Some("opengl") => true,
        Some("vulkan") => false,
        _ => !version_at_least(&version_numbers(minecraft_version), &[26, 4]),
    }
}

/// The SDL video driver to ask for, or `None` to leave the choice to SDL
fn sdl_video_driver(
    preference: LinuxGraphicsBackend,
    selected: SelectedBackend,
    nvidia_offload: bool,
) -> Option<&'static str> {
    if preference == LinuxGraphicsBackend::Automatic && !nvidia_offload {
        return None;
    }
    match selected {
        SelectedBackend::X11 => Some("x11"),
        SelectedBackend::NativeWayland => Some("wayland"),
    }
}

struct BackendChoice {
    selected: SelectedBackend,
    mechanism: NativeMechanism,
    warning: Option<String>,
}

fn mechanism_for(capability: &NativeCapability) -> NativeMechanism {
    match capability {
        NativeCapability::Unsupported => NativeMechanism::None,
        NativeCapability::Sdl => NativeMechanism::Sdl,
        NativeCapability::DebugProperties => NativeMechanism::DebugProperties,
        NativeCapability::BundledWaylandGlfw => NativeMechanism::BundledWaylandGlfw,
        NativeCapability::SystemWaylandGlfw(path) => NativeMechanism::SystemWaylandGlfw(path.clone()),
        NativeCapability::ExistingGlfwOverride => NativeMechanism::ExistingGlfwOverride,
    }
}

fn choose_backend(
    preference: LinuxGraphicsBackend,
    stack: &WindowingStack,
    capability: &NativeCapability,
    x11_ok: bool,
    wayland_ok: bool,
    nvidia_offload: bool,
) -> Option<BackendChoice> {
    let native = capability.eligible() && wayland_ok;
    let choose_native = |warning: Option<String>| BackendChoice {
        selected: SelectedBackend::NativeWayland,
        mechanism: mechanism_for(capability),
        warning,
    };
    let choose_x11 = |warning: Option<String>| BackendChoice {
        selected: SelectedBackend::X11,
        mechanism: if matches!(stack, WindowingStack::Sdl) {
            NativeMechanism::Sdl
        } else {
            NativeMechanism::None
        },
        warning,
    };

    match preference {
        LinuxGraphicsBackend::X11 => {
            if x11_ok {
                Some(choose_x11(None))
            } else if native {
                Some(choose_native(Some(
                    "Pandora could not use X11/XWayland for this launch, so it is using native Wayland for this instance instead.".to_owned(),
                )))
            } else {
                None
            }
        },
        LinuxGraphicsBackend::NativeWayland => {
            if native {
                Some(choose_native(None))
            } else if x11_ok {
                Some(choose_x11(Some(format!(
                    "Native Wayland is unavailable for this launch ({}), so Pandora is using X11/XWayland instead.",
                    if wayland_ok {
                        capability.describe()
                    } else {
                        "no usable Wayland socket".to_owned()
                    }
                ))))
            } else {
                None
            }
        },
        LinuxGraphicsBackend::Automatic => {
            if matches!(stack, WindowingStack::Sdl) && wayland_ok && !(nvidia_offload && x11_ok) {
                // SDL-era Minecraft already prefers native Wayland upstream. The exception is OpenGL on an
                // NVIDIA GPU that isn't driving the display: on native Wayland, NVIDIA's EGL needs its
                // external platform library, and when it can't find that the game silently ends up on the
                // integrated GPU. XWayland doesn't need it, and Vulkan picks its GPU itself.
                Some(choose_native(None))
            } else if x11_ok {
                Some(choose_x11(None))
            } else if native {
                Some(choose_native(Some(
                    "Pandora could not use X11/XWayland for this launch, so it is using native Wayland for this instance instead.".to_owned(),
                )))
            } else {
                None
            }
        },
    }
}

/// A custom wrapper command can provide a display Pandora cannot see in
/// advance (`gamescope`, `xvfb-run`, an `env` assignment, ...). When one is
/// enabled and no backend could be proven, continue with the least surprising
/// backend and warn instead of vetoing a setup Pandora cannot model.
fn wrapper_fallback_choice(
    preference: LinuxGraphicsBackend,
    stack: &WindowingStack,
    capability: &NativeCapability,
) -> BackendChoice {
    let warning = Some(
        "Pandora could not verify a usable display before launch. Continuing because this instance uses a custom wrapper command, which may provide its own display.".to_owned(),
    );
    if preference == LinuxGraphicsBackend::NativeWayland && capability.eligible() {
        BackendChoice {
            selected: SelectedBackend::NativeWayland,
            mechanism: mechanism_for(capability),
            warning,
        }
    } else {
        BackendChoice {
            selected: SelectedBackend::X11,
            mechanism: if matches!(stack, WindowingStack::Sdl) {
                NativeMechanism::Sdl
            } else {
                NativeMechanism::None
            },
            warning,
        }
    }
}

fn display_error(
    preference: LinuxGraphicsBackend,
    capability: &NativeCapability,
    repaired: &RepairedEnvironment,
) -> String {
    let mut message = format!(
        "Pandora could not find a usable display for Minecraft.\n\n\
         Graphics Backend preference: {preference:?}\n\
         Environment after recovery checks: {}\n\
         X11: {}\n\
         Wayland: {}\n\
         Native Wayland support: {}",
        repaired.env.describe(),
        repaired.x11.describe(),
        repaired.wayland.describe(),
        capability.describe(),
    );
    if let Some(problem) = &repaired.runtime_problem {
        message.push_str(&format!("\nRuntime directory: {problem}"));
    }
    message.push_str(
        "\n\nStart Pandora from your current graphical desktop session, make sure XWayland is enabled \
         if this Minecraft version needs X11, then try again. If you launched Pandora from a service, \
         SSH session or an older desktop session, fully quit Pandora and reopen it from the desktop. \
         You can also try the Graphics Backend setting in this instance's Linux settings.",
    );
    message
}

pub fn plan_launch(
    configuration: &InstanceConfiguration,
    version: &MinecraftVersion,
    game_dir: &Path,
) -> Result<LinuxDisplayPlan, String> {
    let preference = configuration.linux_wrapper.map(|wrapper| wrapper.graphics_backend).unwrap_or_default();
    let stack = classify_windowing_stack(configuration, version);
    let capability = native_capability(configuration, version, &stack);
    let inherited = SessionEnv::from_process();
    let repaired = repair_environment(inherited.clone(), systemd_user_environment());
    // Only matters when nothing else decides: a driver set in the environment is the user's own choice
    let nvidia_offload = matches!(stack, WindowingStack::Sdl)
        && preference == LinuxGraphicsBackend::Automatic
        && present_env("SDL_VIDEO_DRIVER").is_none()
        && configuration.linux_wrapper.unwrap_or_default().use_discrete_gpu
        && renders_with_opengl(
            configuration.minecraft_version.as_str(),
            &fs::read_to_string(game_dir.join("options.txt")).unwrap_or_default(),
        )
        && super::linux_gpu::offloads_to_nvidia();

    let choice = match choose_backend(
        preference,
        &stack,
        &capability,
        repaired.x11.healthy(),
        repaired.wayland.healthy(),
        nvidia_offload,
    ) {
        Some(choice) => choice,
        None if configuration.wrapper_command.as_ref().is_some_and(|wrapper| wrapper.enabled) => {
            wrapper_fallback_choice(preference, &stack, &capability)
        },
        None => return Err(display_error(preference, &capability, &repaired)),
    };

    let mut env = Vec::new();
    for key in KEYS {
        if repaired.env.get(key) != inherited.get(key)
            && let Some(value) = repaired.env.get(key)
        {
            env.push((OsString::from(key), value.clone()));
        }
    }

    if matches!(stack, WindowingStack::Sdl)
        && let Some(driver) = sdl_video_driver(preference, choice.selected, nvidia_offload)
    {
        env.push((OsString::from("SDL_VIDEO_DRIVER"), OsString::from(driver)));
    }

    let selected_name = match choice.selected {
        SelectedBackend::X11 => "X11/XWayland",
        SelectedBackend::NativeWayland => "native Wayland",
    };
    let summary = format!(
        "Linux display plan: backend={selected_name}, X11={}, Wayland={}, NVIDIA OpenGL offload={nvidia_offload}, recovered={}, env={}",
        repaired.x11.describe(),
        repaired.wayland.describe(),
        repaired.recovered,
        repaired.env.describe(),
    );

    Ok(LinuxDisplayPlan {
        selected: choice.selected,
        mechanism: choice.mechanism,
        env,
        warning: choice.warning,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        os::unix::net::{UnixListener, UnixStream},
        thread,
    };

    use super::*;

    fn card16(value: usize) -> [u8; 2] {
        (value as u16).to_be_bytes()
    }

    fn xauth_record(family: u16, address: &[u8], display: &[u8], name: &[u8], data: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(family.to_be_bytes());
        bytes.extend(card16(address.len()));
        bytes.extend(address);
        bytes.extend(card16(display.len()));
        bytes.extend(display);
        bytes.extend(card16(name.len()));
        bytes.extend(name);
        bytes.extend(card16(data.len()));
        bytes.extend(data);
        bytes
    }

    #[test]
    fn parses_only_display_variables_from_systemd_environment() {
        let env = parse_systemd_environment(
            b"DISPLAY=:2\nWAYLAND_DISPLAY=wayland-1\nXAUTHORITY=/tmp/xauth\nXDG_RUNTIME_DIR=/run/user/1000\nXDG_SESSION_TYPE=wayland\nOTHER=ignored\n",
        );
        assert_eq!(env.display.as_deref(), Some(OsStr::new(":2")));
        assert_eq!(env.wayland_display.as_deref(), Some(OsStr::new("wayland-1")));
        assert_eq!(env.xauthority.as_deref(), Some(OsStr::new("/tmp/xauth")));
        assert_eq!(env.xdg_session_type.as_deref(), Some(OsStr::new("wayland")));
    }

    #[test]
    fn parses_local_and_tcp_displays_without_assuming_zero() {
        assert_eq!(parse_display(":12.1").unwrap().number, Some(12));
        assert!(parse_display(":12.1").unwrap().is_local());
        let tcp = parse_display("workstation:3").unwrap();
        assert!(!tcp.is_local());
        assert!(matches!(tcp.transport, X11Transport::Tcp { port: 6003, .. }));
        assert!(parse_display("not-a-display").is_err());
    }

    #[test]
    fn proc_display_discovery_ignores_lock_entries() {
        let numbers = parse_proc_display_numbers(
            "1 @/tmp/.X11-unix/X1 2 /tmp/.X11-unix/X2 3 @/tmp/.X11-unix/X2_ 4 @/tmp/.X11-unix/X10",
        );
        assert_eq!(numbers.into_iter().collect::<Vec<_>>(), [1, 2, 10]);
    }

    #[test]
    fn xauthority_cookie_matches_display_and_local_family() {
        let mut bytes = xauth_record(256, b"myhost", b"2", b"MIT-MAGIC-COOKIE-1", &[7u8; 16]);
        bytes.extend(xauth_record(256, b"other", b"1", b"MIT-MAGIC-COOKIE-1", &[9u8; 16]));
        let cookie = cookie_for_display(&bytes, Some(2), "myhost", true).unwrap();
        assert_eq!(cookie.data, [7u8; 16]);
        assert!(cookie_for_display(&bytes, Some(9), "myhost", true).is_none());
    }

    #[test]
    fn x11_handshake_distinguishes_success_from_authentication_failure() {
        for (response, expected_healthy) in [
            (vec![1, 0, 11, 0, 0, 0, 0, 0], true),
            (
                {
                    let mut response = vec![0, 4, 11, 0, 0, 0, 1, 0];
                    response.extend_from_slice(b"auth");
                    response
                },
                false,
            ),
        ] {
            let (mut client, mut server) = UnixStream::pair().unwrap();
            let server_thread = thread::spawn(move || {
                let mut request = [0u8; 12];
                server.read_exact(&mut request).unwrap();
                assert_eq!(request[0], b'l');
                server.write_all(&response).unwrap();
            });
            let probe = x11_handshake(&mut client, None);
            assert_eq!(probe.healthy(), expected_healthy, "{probe:?}");
            server_thread.join().unwrap();
        }
    }

    #[test]
    fn wayland_probe_connects_to_a_live_socket_and_rejects_a_missing_one() {
        let runtime = std::env::temp_dir().join(format!("pandora-display-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&runtime);
        fs::create_dir_all(&runtime).unwrap();
        let _listener = UnixListener::bind(runtime.join("wayland-9")).unwrap();
        let mut env = SessionEnv::default();
        env.xdg_runtime_dir = Some(runtime.as_os_str().to_owned());
        env.wayland_display = Some("wayland-9".into());
        assert!(probe_wayland_env(&env).healthy());
        env.wayland_display = Some("wayland-missing".into());
        assert!(matches!(probe_wayland_env(&env), Probe::Missing(_)));
        let _ = fs::remove_dir_all(runtime);
    }

    #[test]
    fn classifies_windowing_eras_from_resolved_library_names() {
        assert_eq!(
            classify_windowing_stack_from_names(&["org.lwjgl:lwjgl-sdl:3.4.1-snapshot"], "26.3", false),
            WindowingStack::Sdl
        );
        assert_eq!(
            classify_windowing_stack_from_names(&["org.lwjgl:lwjgl-glfw:3.4.1-snapshot"], "26.1.2", false),
            WindowingStack::GlfwDebugProperties
        );
        assert_eq!(
            classify_windowing_stack_from_names(&["org.lwjgl:lwjgl-glfw:3.3.3"], "1.21.4", false),
            WindowingStack::GlfwUnified
        );
        assert_eq!(
            classify_windowing_stack_from_names(&["org.lwjgl:lwjgl-glfw:3.2.2"], "1.16.5", false),
            WindowingStack::GlfwSeparate
        );
        assert_eq!(
            classify_windowing_stack_from_names(&["org.lwjgl.lwjgl:lwjgl:2.9.4"], "1.7.10", true),
            WindowingStack::Lwjgl2
        );
    }

    #[test]
    #[ignore = "uses the live desktop session; run explicitly on a graphical Linux host"]
    fn live_session_recovery_finds_a_usable_display() {
        let repaired = repair_environment(SessionEnv::from_process(), systemd_user_environment());
        assert!(
            repaired.x11.healthy() || repaired.wayland.healthy(),
            "X11={}, Wayland={}, env={}",
            repaired.x11.describe(),
            repaired.wayland.describe(),
            repaired.env.describe(),
        );
    }

    #[test]
    fn backend_choice_is_capability_aware_without_a_dead_end() {
        let unsupported = NativeCapability::Unsupported;
        let auto = choose_backend(
            LinuxGraphicsBackend::Automatic,
            &WindowingStack::GlfwUnified,
            &unsupported,
            true,
            true,
            false,
        )
        .unwrap();
        assert_eq!(auto.selected, SelectedBackend::X11);

        let native_request = choose_backend(
            LinuxGraphicsBackend::NativeWayland,
            &WindowingStack::Lwjgl2,
            &unsupported,
            true,
            true,
            false,
        )
        .unwrap();
        assert_eq!(native_request.selected, SelectedBackend::X11);
        assert!(native_request.warning.is_some());

        let sdl = choose_backend(
            LinuxGraphicsBackend::Automatic,
            &WindowingStack::Sdl,
            &NativeCapability::Sdl,
            false,
            true,
            false,
        )
        .unwrap();
        assert_eq!(sdl.selected, SelectedBackend::NativeWayland);

        assert!(
            choose_backend(LinuxGraphicsBackend::Automatic, &WindowingStack::Lwjgl2, &unsupported, false, true, false)
                .is_none()
        );

        let wrapper = wrapper_fallback_choice(LinuxGraphicsBackend::Automatic, &WindowingStack::Lwjgl2, &unsupported);
        assert_eq!(wrapper.selected, SelectedBackend::X11);
        assert!(wrapper.warning.unwrap().contains("custom wrapper command"));
    }

    #[test]
    fn opengl_is_expected_by_version_unless_the_player_picked_an_api() {
        // No options.txt yet, or one that leaves it to the game
        for options in ["", "version:4790\npreferredGraphicsBackend:\"default\"\nfov:0.0\n"] {
            assert!(renders_with_opengl("26.3", options));
            assert!(!renders_with_opengl("26.4", options));
            assert!(!renders_with_opengl("26.4.1", options));
            assert!(!renders_with_opengl("27.1", options));
        }
        assert!(renders_with_opengl("26.4.1", "preferredGraphicsBackend:\"opengl\"\r\n"));
        assert!(!renders_with_opengl("26.3", "preferredGraphicsBackend:\"vulkan\"\n"));
    }

    #[test]
    fn sdl_games_offloaded_to_nvidia_avoid_native_wayland_only_on_automatic() {
        use LinuxGraphicsBackend::{Automatic, NativeWayland, X11};
        let plan = |preference, x11_ok, wayland_ok, offload| {
            let choice =
                choose_backend(preference, &WindowingStack::Sdl, &NativeCapability::Sdl, x11_ok, wayland_ok, offload)
                    .unwrap();
            (choice.selected, sdl_video_driver(preference, choice.selected, offload))
        };

        assert_eq!(plan(Automatic, true, true, true), (SelectedBackend::X11, Some("x11")));
        // Without the offload, SDL still decides
        assert_eq!(plan(Automatic, true, true, false), (SelectedBackend::NativeWayland, None));
        // No X11 to move to
        assert_eq!(plan(Automatic, false, true, true), (SelectedBackend::NativeWayland, Some("wayland")));
        // The setting is always followed
        assert_eq!(plan(NativeWayland, true, true, false), (SelectedBackend::NativeWayland, Some("wayland")));
        assert_eq!(plan(X11, true, true, false), (SelectedBackend::X11, Some("x11")));
    }
}
