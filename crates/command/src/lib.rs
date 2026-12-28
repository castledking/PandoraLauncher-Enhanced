#![deny(unused_must_use)]

use std::{ffi::OsStr, path::Path, sync::Arc};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

mod command;
mod exit_status;
mod path_cache;
mod process;
mod programs;
mod spawner;

pub use command::*;
pub use exit_status::*;
pub use process::*;
pub use programs::*;

pub fn is_command_available(command: &'static str) -> bool {
    path_cache::get_command_path_cached(OsStr::new(command)).is_some()
}

/// Whether a sandboxed spawn can work on Linux: nested `bwrap` outside a
/// Flatpak, Landlock inside one.
#[cfg(target_os = "linux")]
pub fn linux_sandbox_available() -> bool {
    if crate::unix::linux::flatpak::inside_flatpak() {
        crate::unix::linux::landlock::available()
    } else {
        is_command_available("bwrap") && is_command_available("xdg-dbus-proxy")
    }
}

/// Non-Linux platforms sandbox through their own mechanisms; callers that
/// branch on `cfg!(target_os = "linux")` still need this name to resolve.
#[cfg(not(target_os = "linux"))]
pub fn linux_sandbox_available() -> bool {
    true
}

pub fn get_command_path(command: &'static str) -> Option<Arc<Path>> {
    path_cache::get_command_path(OsStr::new(command))
}

#[cfg(windows)]
pub fn set_traverse_acls(args: Vec<std::ffi::OsString>) -> std::io::Result<()> {
    crate::windows::appcontainer::set_traverse_acls(args)
}
