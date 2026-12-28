//! What the user has open that Pandora didn't start itself, which only the system knows about.

use std::{io, path::Path};

/// A program the user is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProgram {
    pub pid: u32,
    /// What its executable is called.
    pub name: String,
}

impl RunningProgram {
    fn new(pid: u32, executable: &Path) -> Option<Self> {
        let name = executable.file_name()?.to_string_lossy();
        // What Linux adds once the file has been replaced, such as by the program's own update
        let name = name.strip_suffix(" (deleted)").unwrap_or(&name).to_owned();
        Some(Self { pid, name })
    }
}

/// Every program the user is running. Inside a Flatpak that's only what else is in it.
#[cfg(target_os = "linux")]
pub fn running_programs() -> Vec<RunningProgram> {
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    processes
        .flatten()
        .filter_map(|process| {
            let pid = process.file_name().to_str()?.parse().ok()?;
            // Can't be read for someone else's process, nor for one that has exited
            let executable = std::fs::read_link(process.path().join("exe")).ok()?;
            RunningProgram::new(pid, &executable)
        })
        .collect()
}

/// Every program the user is running.
#[cfg(target_os = "macos")]
pub fn running_programs() -> Vec<RunningProgram> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

    /// From `sys/proc_info.h`, which libc doesn't have.
    const PROC_UID_ONLY: u32 = 4;

    let list = |pids: &mut [libc::pid_t]| {
        let size = std::mem::size_of_val(pids) as libc::c_int;
        let pointer = if pids.is_empty() {
            std::ptr::null_mut()
        } else {
            pids.as_mut_ptr().cast()
        };
        // SAFETY: at most `size` bytes are written, or with no buffer, how many it would take
        // is answered
        let written = unsafe { libc::proc_listpids(PROC_UID_ONLY, libc::geteuid(), pointer, size) };
        written.max(0) as usize / size_of::<libc::pid_t>()
    };
    // With some room for what starts in between
    let mut pids = vec![0; list(&mut []) + 32];
    let count = list(&mut pids);
    pids.truncate(count);

    pids.into_iter()
        .filter_map(|pid| {
            let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
            // SAFETY: at most the buffer's length is written
            let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
            let path = path.get(..usize::try_from(length).ok()?)?;
            RunningProgram::new(u32::try_from(pid).ok()?, Path::new(OsStr::from_bytes(path)))
        })
        .collect()
}

/// Every program with a window on the user's desktop.
#[cfg(windows)]
pub fn running_programs() -> Vec<RunningProgram> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt as _};

    use windows::{
        Win32::System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
        core::{Owned, PWSTR},
    };

    let mut pids = Vec::new();
    if let Err(error) = for_each_window(|_, pid| pids.push(pid)) {
        log::warn!("Couldn't list the open windows: {error}");
    }
    pids.sort_unstable();
    pids.dedup();

    pids.into_iter()
        .filter_map(|pid| {
            let mut path = [0u16; 1024];
            let mut length = path.len() as u32;
            // SAFETY: the handle is closed when it's dropped, and at most `length` characters are
            // written
            unsafe {
                let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
                QueryFullProcessImageNameW(*process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length).ok()?;
            }
            let path = OsString::from_wide(path.get(..length as usize)?);
            RunningProgram::new(pid, Path::new(&path))
        })
        .collect()
}

/// Asks a program to close, as closing its window would. It may take its time, or not do it at all.
pub fn ask_to_close(pid: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        let pid = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
        // SAFETY: only sends a signal
        if unsafe { libc::kill(pid, libc::SIGTERM) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(windows)]
    if close_windows(pid)? {
        Ok(())
    } else {
        Err(io::Error::other("it has no window to close"))
    }
}

/// Asks all of a process's windows to close. Answers whether it had any.
#[cfg(windows)]
pub(crate) fn close_windows(pid: u32) -> io::Result<bool> {
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE},
    };

    let mut found = false;
    for_each_window(|window, owner| {
        if owner == pid {
            // SAFETY: a window that's gone by now is only an error
            _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM::default(), LPARAM::default()) };
            found = true;
        }
    })?;
    Ok(found)
}

/// Goes through the windows on the user's desktop, each with the process it belongs to.
#[cfg(windows)]
fn for_each_window<F: FnMut(windows::Win32::Foundation::HWND, u32)>(mut each: F) -> io::Result<()> {
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, TRUE},
            UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId},
        },
        core::BOOL,
    };

    extern "system" fn callback<F: FnMut(HWND, u32)>(window: HWND, each: LPARAM) -> BOOL {
        // SAFETY: it's the closure passed to `EnumWindows` below, which outlives the call
        let each = unsafe { &mut *(each.0 as *mut F) };
        let mut pid = 0;
        // SAFETY: `pid` can be written to
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        if pid != 0 {
            each(window, pid);
        }
        TRUE
    }

    // SAFETY: the closure is only used until this returns
    unsafe { EnumWindows(Some(callback::<F>), LPARAM(&raw mut each as isize))? };
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        path::Path,
        process::Command,
        time::{Duration, Instant},
    };

    use super::{RunningProgram, ask_to_close, running_programs};

    #[test]
    fn a_program_goes_by_its_file_name() {
        let name = |path: &str| RunningProgram::new(1, Path::new(path)).map(|program| program.name);
        assert_eq!(name("/games/HytaleClient").as_deref(), Some("HytaleClient"));
        assert_eq!(name("/games/hytale-launcher (deleted)").as_deref(), Some("hytale-launcher"));
        assert_eq!(name("/"), None);
    }

    #[test]
    fn finds_a_program_until_it_has_closed() {
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let pid = child.id();
        let running = || running_programs().into_iter().any(|program| program.pid == pid);
        // It's a copy of this program until it has become the other
        let started = Instant::now();
        while !running() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(running());

        ask_to_close(pid).unwrap();
        // Gone from the list even before it's been waited for
        let asked = Instant::now();
        while running() && asked.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!running());
        assert!(!child.wait().unwrap().success());
    }
}
