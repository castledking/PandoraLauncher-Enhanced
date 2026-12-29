//! Per-instance sandboxing with Landlock, used when the launcher itself runs
//! inside a Flatpak.
//!
//! A nested `bwrap` cannot work there: Flatpak's seccomp filter rejects the
//! namespace creation it needs. Landlock needs no namespaces and no new
//! Flatpak permissions, and the restrictions are inherited across `exec`, so
//! the game (and anything it spawns) can only reach the same paths the
//! `bwrap` sandbox in [`super::bwrap`] would expose: its own instance
//! writable, the shared libraries/assets and Java runtime readable, and
//! nothing else under the launcher directory or the user's home.
//!
//! This is weaker than `bwrap` in some ways: there is no private `/tmp`,
//! mount namespace or D-Bus proxy of its own, and `/proc` stays readable.
//! Inside a Flatpak the outer sandbox already provides the mount namespace,
//! private `/tmp`, D-Bus filtering and a seccomp filter, so Landlock only
//! adds the per-instance filesystem boundary that was missing.

use std::{
    ffi::CString,
    io::{Error, ErrorKind},
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use crate::{
    PandoraChild, PandoraCommand, PandoraSandbox,
    spawner::SpawnContext,
    unix::{
        linux::bwrap::{DEV_BINDS, local_display_number, should_pass_env_var},
        unix_helpers::cvt,
    },
};

const EXECUTE: u64 = 1 << 0;
const WRITE_FILE: u64 = 1 << 1;
const READ_FILE: u64 = 1 << 2;
const READ_DIR: u64 = 1 << 3;
const REMOVE_DIR: u64 = 1 << 4;
const REMOVE_FILE: u64 = 1 << 5;
const MAKE_CHAR: u64 = 1 << 6;
const MAKE_DIR: u64 = 1 << 7;
const MAKE_REG: u64 = 1 << 8;
const MAKE_SOCK: u64 = 1 << 9;
const MAKE_FIFO: u64 = 1 << 10;
const MAKE_BLOCK: u64 = 1 << 11;
const MAKE_SYM: u64 = 1 << 12;
const REFER: u64 = 1 << 13;
const TRUNCATE: u64 = 1 << 14;
const IOCTL_DEV: u64 = 1 << 15;
const RESOLVE_UNIX: u64 = 1 << 16;

const CREATE_RULESET_VERSION: u64 = 1 << 0;
const RULE_PATH_BENEATH: u64 = 1;

const NET_BIND_TCP: u64 = 1 << 0;
const NET_CONNECT_TCP: u64 = 1 << 1;
const NET_BIND_UDP: u64 = 1 << 2;
const NET_CONNECT_SEND_UDP: u64 = 1 << 3;

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
}

#[repr(C, packed)]
struct PathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

/// The highest Landlock ABI version the kernel supports, if Landlock is usable.
fn abi_version() -> Option<u64> {
    static ABI: OnceLock<Option<u64>> = OnceLock::new();
    *ABI.get_or_init(|| unsafe {
        let ret = libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0,
            CREATE_RULESET_VERSION,
        );
        (ret > 0).then_some(ret as u64)
    })
}

pub fn available() -> bool {
    abi_version().is_some()
}

/// Rights this kernel's Landlock ABI understands; asking for more is EINVAL.
fn handled_mask(abi: u64) -> u64 {
    let mut handled = EXECUTE
        | WRITE_FILE
        | READ_FILE
        | READ_DIR
        | REMOVE_DIR
        | REMOVE_FILE
        | MAKE_DIR
        | MAKE_REG
        | MAKE_SOCK
        | MAKE_FIFO
        | MAKE_SYM;
    if abi >= 2 {
        handled |= REFER | MAKE_CHAR | MAKE_BLOCK;
    }
    if abi >= 3 {
        handled |= TRUNCATE;
    }
    if abi >= 5 {
        handled |= IOCTL_DEV;
    }
    if abi >= 9 {
        handled |= RESOLVE_UNIX;
    }
    handled
}

fn create_ruleset(handled: u64, handled_net: u64) -> std::io::Result<OwnedFd> {
    let attr = RulesetAttr {
        handled_access_fs: handled,
        handled_access_net: handled_net,
    };
    // Only pass the net field when handling network rights (Landlock ABI 4+).
    let attr_size = if handled_net != 0 {
        std::mem::size_of::<RulesetAttr>()
    } else {
        std::mem::size_of::<u64>()
    };
    let fd = unsafe {
        cvt(libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &attr as *const RulesetAttr,
            attr_size,
            0,
        ))?
    };
    Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

fn add_rule(ruleset: &OwnedFd, path: &Path, access: u64) -> std::io::Result<()> {
    let Ok(c_path) = CString::new(path.as_os_str().as_encoded_bytes()) else {
        return Ok(());
    };
    // Missing paths are skipped, as `bwrap`'s `--*-bind-try` would skip them.
    let Ok(parent_fd) = (unsafe { cvt(libc::open(c_path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC)) }) else {
        return Ok(());
    };
    // The kernel rejects rights that cannot apply to this inode type
    // (e.g. READ_DIR on a device node), so trim the mask to what the type
    // can hold. Directories keep the full mask: it applies to their subtree.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    let access = if unsafe { libc::fstat(parent_fd, &mut stat) } != 0 {
        access
    } else {
        match stat.st_mode & libc::S_IFMT {
            libc::S_IFDIR => access,
            libc::S_IFREG => access & (EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE),
            libc::S_IFCHR | libc::S_IFBLK => access & (READ_FILE | WRITE_FILE | IOCTL_DEV),
            libc::S_IFSOCK => access & (READ_FILE | WRITE_FILE | RESOLVE_UNIX),
            _ => access & (READ_FILE | WRITE_FILE),
        }
    };
    if access == 0 {
        unsafe { libc::close(parent_fd) };
        return Ok(());
    }
    let attr = PathBeneathAttr {
        allowed_access: access,
        parent_fd,
    };
    // SAFETY: `attr` is fully initialized and outlives the call.
    let result = unsafe {
        cvt(libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset.as_raw_fd(),
            RULE_PATH_BENEATH,
            &attr as *const PathBeneathAttr,
            0,
        ))
    };
    unsafe { libc::close(parent_fd) };
    result.inspect_err(|e| log::warn!("landlock add_rule {path:?} access={access:#x}: {e:?}"))?;
    Ok(())
}

/// Applies the ruleset in a forked child, just before `exec`. The child is
/// single-threaded at this point, matching the other pre-exec setup.
pub(crate) fn apply_in_child(fd: RawFd) -> std::io::Result<()> {
    unsafe {
        cvt(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))?;
        cvt(libc::syscall(libc::SYS_landlock_restrict_self, fd, 0))?;
        libc::close(fd);
        Ok(())
    }
}

fn push_unique(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.contains(&path) {
        paths.push(path);
    }
}

pub fn spawn(
    mut command: PandoraCommand,
    sandbox: PandoraSandbox,
    _context: &mut SpawnContext,
) -> std::io::Result<PandoraChild> {
    let Some(abi) = abi_version() else {
        return Err(Error::new(ErrorKind::NotFound, "Landlock unavailable for sandboxing inside Flatpak"));
    };
    let handled = handled_mask(abi);
    let read_mask = handled & (READ_FILE | READ_DIR | EXECUTE);
    let write_mask = handled
        & (WRITE_FILE
            | READ_FILE
            | READ_DIR
            | REMOVE_DIR
            | REMOVE_FILE
            | MAKE_DIR
            | MAKE_REG
            | MAKE_SOCK
            | MAKE_FIFO
            | MAKE_SYM
            | EXECUTE
            | REFER
            | MAKE_CHAR
            | MAKE_BLOCK
            | TRUNCATE);
    let socket_mask = handled & (READ_FILE | WRITE_FILE | RESOLVE_UNIX);
    let device_mask = handled & (READ_FILE | WRITE_FILE | READ_DIR | IOCTL_DEV);

    let mut read_paths: Vec<PathBuf> = Vec::new();
    let mut write_paths: Vec<PathBuf> = Vec::new();
    let mut socket_paths: Vec<PathBuf> = Vec::new();
    let mut device_paths: Vec<PathBuf> = Vec::new();
    // Paths granted a narrower mask than their list's usual one.
    let mut extra_rules: Vec<(PathBuf, u64)> = Vec::new();

    // System files the JVM, its loader and graphics/audio stacks read.
    for path in [
        "/usr", "/lib", "/lib32", "/lib64", "/bin", "/sbin", "/etc", "/proc", "/sys",
    ] {
        push_unique(&mut read_paths, PathBuf::from(path));
    }
    for path in &sandbox.allow_read {
        push_unique(&mut read_paths, (**path).to_path_buf());
    }
    for path in &sandbox.allow_write {
        push_unique(&mut write_paths, (**path).to_path_buf());
    }

    let Some(directories) = directories::BaseDirs::new() else {
        return Err(Error::new(ErrorKind::NotFound, "unable to determine base directories"));
    };

    // Sandboxed XDG directories and a private temp dir, as in `bwrap::spawn`.
    let sandbox_cache = sandbox.sandbox_dir.join("cache");
    let sandbox_config = sandbox.sandbox_dir.join("config");
    let sandbox_data = sandbox.sandbox_dir.join("data");
    let sandbox_tmp = sandbox.sandbox_dir.join("tmp");
    for dir in [&sandbox_cache, &sandbox_config, &sandbox_data, &sandbox_tmp] {
        _ = std::fs::create_dir_all(dir);
        push_unique(&mut write_paths, dir.clone());
    }
    command.env("XDG_CACHE_HOME", sandbox_cache);
    command.env("XDG_CONFIG_HOME", sandbox_config);
    command.env("XDG_DATA_HOME", sandbox_data);
    command.env("TMPDIR", sandbox_tmp.clone());
    if sandbox.is_jvm {
        // OpenJDK ignores TMPDIR and defaults java.io.tmpdir to /tmp, which
        // is intentionally not readable here (see the /tmp rule below). Point
        // it at the sandboxed temp dir; a user JVM flag later in the command
        // line still wins.
        command.args.insert(0, format!("-Djava.io.tmpdir={}", sandbox_tmp.display()).into());
    }
    // `/tmp` and `/dev/shm` are shared with other instances (unlike the
    // private tmpfs `bwrap` gives each game), so grant writing without
    // listing them: a game cannot enumerate another instance's temp files.
    // Well-behaved temp users land in the sandboxed temp dir above instead.
    let tmp_mask = handled
        & (WRITE_FILE | REMOVE_DIR | REMOVE_FILE | MAKE_DIR | MAKE_REG | MAKE_SOCK | MAKE_FIFO | MAKE_SYM | TRUNCATE);
    if sandbox.private_tmp {
        // A native client creates these JVMs itself, so there is no java
        // argv here. JAVA_TOOL_OPTIONS is read by each child VM.
        let mut options = command
            .env
            .get(&crate::PandoraArg::from("JAVA_TOOL_OPTIONS"))
            .map(|v| v.0.to_os_string())
            .unwrap_or_default();
        options.push(" -Djava.io.tmpdir=\"");
        options.push(&sandbox_tmp);
        options.push("\"");
        command.env("JAVA_TOOL_OPTIONS", options);
    } else {
        extra_rules.push((PathBuf::from("/tmp"), tmp_mask));
    }
    extra_rules.push((PathBuf::from("/dev/shm"), tmp_mask | (handled & (READ_FILE | WRITE_FILE))));

    for path in DEV_BINDS {
        push_unique(&mut device_paths, PathBuf::from(path));
    }
    if let Ok(read_dir) = std::fs::read_dir("/dev") {
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b"nvidia")) {
                push_unique(&mut device_paths, path);
            }
        }
    }

    push_unique(&mut read_paths, directories.config_dir().join("pulse"));
    push_unique(&mut read_paths, directories.home_dir().join(".pulse"));
    push_unique(&mut read_paths, directories.home_dir().join(".asoundrc"));
    if let Some(pulse_clientconfig) = command.env_or_process("PULSE_CLIENTCONFIG") {
        push_unique(&mut read_paths, PathBuf::from(pulse_clientconfig));
    }

    // Display, audio and session bus sockets, by the same effective
    // environment `bwrap::spawn` reads.
    let effective_runtime_dir = command
        .env_or_process("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| directories.runtime_dir().map(Path::to_path_buf));
    if let Some(runtime_dir) = effective_runtime_dir.as_deref() {
        if let Some(wayland_display) = command.env_or_process("WAYLAND_DISPLAY") {
            let display_path = PathBuf::from(&wayland_display);
            let display_path = if display_path.is_absolute() {
                display_path
            } else {
                runtime_dir.join(display_path)
            };
            push_unique(&mut socket_paths, display_path);
        }
        push_unique(&mut socket_paths, runtime_dir.join("pipewire-0"));
        if let Some(pulse_server) = command.env_or_process("PULSE_SERVER") {
            if let Some(pulse_path) = pulse_server.to_str().and_then(|s| s.strip_prefix("unix:")) {
                push_unique(&mut socket_paths, PathBuf::from(pulse_path));
            }
        } else {
            push_unique(&mut socket_paths, runtime_dir.join("pulse/native"));
        }
        if let Some(bus_path) = command.env_or_process("DBUS_SESSION_BUS_ADDRESS").and_then(|address| {
            address
                .to_str()
                .and_then(|s| s.strip_prefix("unix:path="))
                .map(|s| s.split(',').next().unwrap_or(s).to_owned())
        }) {
            push_unique(&mut socket_paths, PathBuf::from(bus_path));
        }
        // Clients may create sockets here, but not list unrelated ones.
        extra_rules.push((runtime_dir.to_path_buf(), handled & (MAKE_SOCK | MAKE_FIFO)));
    }

    // systemd-resolved's socket, which the `resolve` NSS module connects to
    // for hostname lookups. The bwrap sandbox binds the whole directory
    // read-only for the same reason (see SYSTEM_FILES_RO there); without
    // access here, a JVM in this sandbox cannot resolve any name on
    // systemd-resolved hosts and every server fails with
    // UnknownHostException, while the launcher outside the sandbox is fine.
    // add_rule skips the path when the host has no resolved socket.
    push_unique(&mut socket_paths, PathBuf::from("/run/systemd/resolve/io.systemd.Resolve"));

    if let Some(display_index) = command.env_or_process("DISPLAY").and_then(|display| local_display_number(&display)) {
        push_unique(&mut socket_paths, PathBuf::from(format!("/tmp/.X11-unix/X{display_index}")));
    }
    let xauthority = command
        .env_or_process("XAUTHORITY")
        .map(PathBuf::from)
        .unwrap_or_else(|| directories.home_dir().join(".Xauthority"));
    push_unique(&mut read_paths, xauthority);

    command.inherit_env = Some(should_pass_env_var);

    // With network access denied, handle the TCP (and, where the kernel
    // knows them, UDP) rights without granting any: every bind and connect
    // is refused, loopback included. The outer Flatpak sandbox shares the
    // host network namespace, so this is the only barrier here.
    let handled_net = if sandbox.grant_network_access {
        0
    } else if abi >= 4 {
        let mut net = NET_BIND_TCP | NET_CONNECT_TCP;
        if abi >= 10 {
            net |= NET_BIND_UDP | NET_CONNECT_SEND_UDP;
        }
        net
    } else {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "Landlock ABI too old to deny network access in the sandbox",
        ));
    };

    let ruleset = create_ruleset(handled, handled_net)?;
    for path in &read_paths {
        add_rule(&ruleset, path, read_mask)?;
    }
    for path in &write_paths {
        add_rule(&ruleset, path, write_mask)?;
    }
    for path in &socket_paths {
        add_rule(&ruleset, path, socket_mask)?;
    }
    for path in &device_paths {
        add_rule(&ruleset, path, device_mask)?;
    }
    for (path, access) in &extra_rules {
        add_rule(&ruleset, path, *access)?;
    }

    command.landlock_ruleset_fd = Some(ruleset);
    crate::unix::unix_spawn::spawn(command, _context)
}

#[cfg(test)]
mod tests {
    use std::{io::ErrorKind, io::Read, sync::Arc};

    use super::{available, spawn};
    use crate::{PandoraCommand, PandoraSandbox, PandoraStdioReadMode, spawner::SpawnContext};

    /// The path glibc's NSS `resolve` module connects to on systemd-resolved
    /// hosts. The bwrap sandbox binds its directory read-only; the Landlock
    /// sandbox must grant the socket or JVMs in it cannot resolve names on
    /// such hosts (UnknownHostException for every server, while the
    /// launcher itself downloads fine).
    const RESOLVED_SOCKET: &str = "/run/systemd/resolve/io.systemd.Resolve";
    const PROBE_ENV: &str = "PANDORA_LANDLOCK_RESOLVED_PROBE";

    #[test]
    fn native_client_children_cannot_read_or_change_a_sibling_in_tmp() {
        if !available() {
            return;
        }
        let root = std::env::temp_dir().join(format!("pandora-landlock-child-{}", std::process::id()));
        let game = root.join("game");
        let other = root.join("other");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(&other, "original").unwrap();
        let mut command = PandoraCommand::new("/bin/sh");
        command.current_dir(&game);
        command.arg("-c");
        command.arg(
            r#"exec /bin/sh -c '
            test -n "$JAVA_TOOL_OPTIONS" || exit 1
            echo mine > own || exit 2
            cat ../other 2>/dev/null && exit 3
            (echo changed > ../other) 2>/dev/null && exit 4
            exit 0'
        "#,
        );
        let child = spawn(
            command,
            PandoraSandbox {
                private_tmp: true,
                allow_read: vec![],
                allow_write: vec![game.clone().into()],
                is_jvm: false,
                grant_network_access: true,
                sandbox_dir: root.join("scratch").into(),
            },
            &mut SpawnContext::default(),
        )
        .unwrap();
        assert!(child.process.wait().unwrap().success());
        assert_eq!(std::fs::read_to_string(game.join("own")).unwrap(), "mine\n");
        assert_eq!(std::fs::read_to_string(other).unwrap(), "original");
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn resolved_socket_reachable_under_landlock() {
        if std::env::var_os(PROBE_ENV).is_some() {
            // Child mode (re-exec of this test binary under the Landlock
            // ruleset): the socket must be connectable. Absent is fine on
            // hosts without systemd-resolved; denied is the bug.
            match std::os::unix::net::UnixStream::connect(RESOLVED_SOCKET) {
                Ok(_) => {},
                Err(error) if error.kind() == ErrorKind::NotFound => {},
                Err(error) => panic!("resolved socket denied under landlock: {error:?}"),
            }
            return;
        }

        if !available() {
            return;
        }

        let exe = std::env::current_exe().expect("current exe");
        let sandbox_dir: Arc<std::path::Path> =
            std::env::temp_dir().join(format!("pandora-landlock-probe-{}", std::process::id())).into();
        let _ = std::fs::create_dir_all(&sandbox_dir);

        let mut command = PandoraCommand::new(exe.clone().into_os_string());
        command.arg("--exact");
        command.arg("unix::linux::landlock::tests::resolved_socket_reachable_under_landlock");
        command.arg("--nocapture");
        command.env(PROBE_ENV, "1");
        command.stdout(PandoraStdioReadMode::Pipe);
        command.stderr(PandoraStdioReadMode::Pipe);

        let mut child = spawn(
            command,
            PandoraSandbox {
                private_tmp: false,
                allow_read: vec![exe.into()],
                allow_write: vec![],
                is_jvm: false,
                grant_network_access: true,
                sandbox_dir,
            },
            &mut SpawnContext::default(),
        )
        .expect("landlock spawn of probe child");

        let mut out = String::new();
        if let Some(mut stdout) = child.stdout.take() {
            let _ = stdout.read_to_string(&mut out);
        }
        let mut err = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            let _ = stderr.read_to_string(&mut err);
        }
        let status = child.process.wait().expect("wait for probe child");
        assert!(
            status.success(),
            "probe child failed under landlock (status {status}): stdout={out:?} stderr={err:?}"
        );
    }

    const EGL_PLATFORM_DIRS: &str = "__EGL_EXTERNAL_PLATFORM_CONFIG_DIRS";

    #[test]
    fn egl_platform_dirs_reach_the_game() {
        if !available() {
            return;
        }

        let Ok(dirs) = std::env::var(EGL_PLATFORM_DIRS) else {
            // Only the Flatpak runtime sets this, so elsewhere run again with it set
            let status = std::process::Command::new(std::env::current_exe().expect("current exe"))
                .args([
                    "--exact",
                    "unix::linux::landlock::tests::egl_platform_dirs_reach_the_game",
                ])
                .env(EGL_PLATFORM_DIRS, "/usr/share/egl/egl_external_platform.d")
                .status()
                .expect("run test again");
            assert!(status.success());
            return;
        };

        let sandbox_dir: Arc<std::path::Path> =
            std::env::temp_dir().join(format!("pandora-landlock-env-{}", std::process::id())).into();

        let mut command = PandoraCommand::new("/usr/bin/env");
        command.stdout(PandoraStdioReadMode::Pipe);

        let mut child = spawn(
            command,
            PandoraSandbox {
                private_tmp: false,
                allow_read: vec![],
                allow_write: vec![],
                is_jvm: false,
                grant_network_access: true,
                sandbox_dir: sandbox_dir.clone(),
            },
            &mut SpawnContext::default(),
        )
        .expect("landlock spawn of env");

        let mut out = String::new();
        child.stdout.take().expect("stdout").read_to_string(&mut out).expect("read env");
        let status = child.process.wait().expect("wait for env");
        let _ = std::fs::remove_dir_all(&sandbox_dir);

        assert!(status.success());
        let expected = format!("{EGL_PLATFORM_DIRS}={dirs}");
        assert!(out.lines().any(|line| line == expected), "missing from the sandbox: {out}");
    }
}
