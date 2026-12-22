use std::{path::Path, sync::OnceLock};

/// Whether this process is itself running inside a Flatpak sandbox.
///
/// `/.flatpak-info` only exists inside a Flatpak. This is looser than
/// `bridge::launcher::flatpak_id`, which additionally requires the launcher's own
/// binary under `/app` to prove the sandbox is its own: spawning only cares that
/// Flatpak's seccomp filter applies here, which blocks namespace creation, so a
/// nested `bwrap` fails with EPERM (verified) and `flatpak-spawn --host` would
/// need `--talk-name=org.freedesktop.Flatpak`, which would also let a mod from an
/// unsandboxed instance spawn arbitrary commands on the host. Per-instance
/// sandboxing inside a Flatpak therefore uses Landlock instead; see
/// [`super::landlock`].
pub fn inside_flatpak() -> bool {
    static INSIDE: OnceLock<bool> = OnceLock::new();
    *INSIDE.get_or_init(|| Path::new("/.flatpak-info").is_file())
}
