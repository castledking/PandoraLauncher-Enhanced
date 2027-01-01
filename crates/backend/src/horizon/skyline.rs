//! Skyline also installs a system shim that execs /opt/skyline. Inside Flatpak
//! select the equivalent user wrapper, even for a previously saved portal path.
use std::path::{Path, PathBuf};

use bridge::modal_action::ModalAction;

use crate::{BackendState, launch::JavaOverrides};

pub fn skyline_launcher(chosen: Option<PathBuf>) -> Option<PathBuf> {
    let path = chosen.as_ref()?;
    if bridge::launcher::flatpak_id().is_some()
        && path.ends_with("horizon-launcher")
        && std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() < 4096)
        && std::fs::read_to_string(path).is_ok_and(|text| is_system_shim(&text))
        && let Some(home) = bridge::horizon::skyline_home()
    {
        return Some(home.join("skyline"));
    }
    chosen
}

/// Whether starting this launcher opens Skyline: its own wrapper, or the one its installer puts
/// where any Horizon launcher would be found.
pub(super) fn is_skyline(launcher: &Path) -> bool {
    launcher.ends_with("skyline")
        || std::fs::metadata(launcher).is_ok_and(|m| m.is_file() && m.len() < 4096)
            && std::fs::read_to_string(launcher).is_ok_and(|text| text.contains("# Starts the Skyline launcher"))
}

/// The version Skyline's launcher runs servers with, which is one for all of them.
pub(super) fn server_version() -> Option<String> {
    let runtime = bridge::horizon::skyline_home()?.join("launcher/server-runtime/current");
    let version = std::fs::read_link(runtime).ok()?;
    Some(version.file_name()?.to_str()?.to_owned())
}

fn is_system_shim(text: &str) -> bool {
    text.contains("# Starts the Skyline launcher") && text.contains("/opt/skyline/horizon-launcher")
}

impl BackendState {
    pub(crate) async fn skyline_java(&self, action: &ModalAction) -> Result<PathBuf, String> {
        if let Some(home) = std::env::var_os("HORIZON_JAVA_HOME").map(PathBuf::from)
            && home.is_absolute()
            && home.join("bin/java").is_file()
        {
            return Ok(home);
        }
        let java = self
            .launcher
            .load_java_binary_for_server(
                &self.meta,
                &self.http_client_provider.client(),
                JavaOverrides::default(),
                "java-runtime-epsilon".into(),
                25,
                Some(action),
            )
            .await
            .map_err(|_| {
                "Skyline needs Java 25. Pandora couldn’t prepare the managed runtime. \
             Check your connection or set HORIZON_JAVA_HOME to a runtime available inside Flatpak."
            })?;
        java.parent()
            .and_then(|bin| bin.parent())
            .map(PathBuf::from)
            .ok_or_else(|| "Invalid Skyline Java installation.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_recognizes_the_skyline_system_wrapper() {
        let shim = "#!/bin/sh\n# Starts the Skyline launcher (written by Skyline's install.sh).\nexec \"/opt/skyline/horizon-launcher\" \"$@\"";
        assert!(is_system_shim(shim));
        assert!(!is_system_shim("exec /opt/skyline/horizon-launcher"));
        assert!(!is_system_shim(&shim.replace("/opt/skyline", "/home/demo/.local/share/skyline")));
    }
}
