//! Java picked by a user whose launcher runs inside a Flatpak.
//!
//! A Flatpak can't see the host's files, so a path picked in a file dialog is handed over through
//! the document portal, under `/run/flatpak/doc/<id>/`. Only what was picked is there. Picking
//! `bin/java` gives a lone binary that can't start, since it loads the rest of the JVM from `../lib`,
//! while picking the folder it's in gives a Java that runs like any other.
//!
//! Distributions add a second catch: they move Java's settings to `/etc` and leave a symlink behind.
//! Flatpak hides the host's `/etc`, and without `java.security` the JVM starts but fails the first
//! time the game uses any cryptography.

use std::path::{Path, PathBuf};

use super::Launcher;

/// Why a Java handed over by the document portal can't be run.
#[derive(thiserror::Error, Debug, PartialEq, Eq)]
pub enum PortalJavaError {
    #[error("There is no Java in {}. Pick the folder Java is installed in, which has 'bin' and 'lib' in it.", .0.display())]
    NoJava(PathBuf),
    #[error(
        "Flatpak only lets Pandora see {}, and Java needs the rest of its folder to run. \
        Pick the whole folder of a self-contained Java, such as Eclipse Temurin.",
        .0.display()
    )]
    MissingHome(PathBuf),
    #[error(
        "The Java in {} keeps its settings outside its own folder, where Flatpak hides them from Pandora. \
        Pick the folder of a self-contained Java, such as Eclipse Temurin.",
        .0.display()
    )]
    MissingSettings(PathBuf),
}

/// Whether a path was handed over by the document portal.
pub(super) fn is_document(path: &Path) -> bool {
    if path.starts_with("/run/flatpak/doc") {
        return true;
    }
    // The same files are also under the runtime directory, `/run/user/<uid>/doc`
    let Ok(rest) = path.strip_prefix("/run/user") else {
        return false;
    };
    rest.components().nth(1).is_some_and(|component| component.as_os_str() == "doc")
}

/// Finds the binary of a Java handed over by the document portal, checking that enough of it is
/// there to run the game.
pub(super) fn resolve(path: &Path) -> Result<PathBuf, PortalJavaError> {
    resolve_with(path, host_path(path))
}

fn resolve_with(path: &Path, host_path: Option<PathBuf>) -> Result<PathBuf, PortalJavaError> {
    let result = check(path);
    let Some(host_path) = host_path else {
        return result.map_err(|error| error.at(path));
    };
    // The picked file may be somewhere the sandbox can see anyway, like the launcher's own folder
    // or Downloads, in which case the rest of its Java is there too
    result.or_else(|error| check(&host_path).map_err(|_| error.at(&host_path)))
}

enum Problem {
    NoJava,
    MissingHome,
    MissingSettings,
}

impl Problem {
    /// The error to show, naming the path the user picked rather than the portal's.
    fn at(self, path: &Path) -> PortalJavaError {
        match self {
            Problem::NoJava => PortalJavaError::NoJava(path.into()),
            Problem::MissingHome => PortalJavaError::MissingHome(path.into()),
            Problem::MissingSettings => PortalJavaError::MissingSettings(path.into()),
        }
    }
}

fn check(path: &Path) -> Result<PathBuf, Problem> {
    let binary = Launcher::search_for_java_binary(path).ok_or(Problem::NoJava)?;
    // Java 8 has its `bin/java` link to the one in `jre/bin`
    let real_binary = binary.canonicalize().map_err(|_| Problem::NoJava)?;
    let home = real_binary
        .parent()
        .filter(|bin| bin.file_name().is_some_and(|name| name == "bin"))
        .and_then(Path::parent)
        .filter(|home| home.join("lib").is_dir())
        .ok_or(Problem::MissingHome)?;

    // `conf` since Java 9, `lib` before it
    let has_settings = ["conf", "lib"]
        .iter()
        .any(|folder| home.join(folder).join("security/java.security").is_file());
    if !has_settings {
        return Err(Problem::MissingSettings);
    }
    Ok(binary)
}

/// Where a file from the document portal is on the host, which the portal says in an attribute.
#[cfg(target_os = "linux")]
fn host_path(path: &Path) -> Option<PathBuf> {
    use std::{ffi::CString, os::unix::ffi::OsStringExt};

    let path = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let mut buffer = vec![0_u8; libc::PATH_MAX as usize];
    // SAFETY: both strings are nul-terminated, and the buffer is as long as it's said to be
    let length = unsafe {
        libc::getxattr(
            path.as_ptr(),
            c"user.document-portal.host-path".as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    buffer.truncate(usize::try_from(length).ok()?);
    while buffer.last() == Some(&0) {
        buffer.pop();
    }
    (!buffer.is_empty()).then(|| PathBuf::from(std::ffi::OsString::from_vec(buffer)))
}

#[cfg(not(target_os = "linux"))]
fn host_path(_path: &Path) -> Option<PathBuf> {
    None
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("pandora-portal-java-{}", rand::random::<u64>()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn file(&self, path: &str) -> PathBuf {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn recognises_portal_paths() {
        assert!(is_document(Path::new("/run/flatpak/doc/mA0blTZba0ymteLQ1hdv1A/java")));
        assert!(is_document(Path::new("/run/user/1000/doc/mA0blTZba0ymteLQ1hdv1A/java")));
        assert!(!is_document(Path::new("/usr/lib/jvm/java-25-openjdk/bin/java")));
        assert!(!is_document(Path::new("/run/user/1000/other/java")));
        assert!(!is_document(Path::new("/home/user/run/flatpak/doc/java")));
    }

    #[test]
    fn picked_folder_runs() {
        let dir = TempDir::new();
        let binary = dir.file("jdk/bin/java");
        dir.file("jdk/lib/modules");
        dir.file("jdk/conf/security/java.security");

        assert_eq!(resolve_with(&dir.0.join("jdk"), None), Ok(binary));
    }

    #[test]
    fn java_8_folder_runs() {
        let dir = TempDir::new();
        dir.file("jdk/jre/bin/java");
        dir.file("jdk/jre/lib/security/java.security");
        std::fs::create_dir(dir.0.join("jdk/bin")).unwrap();
        std::os::unix::fs::symlink("../jre/bin/java", dir.0.join("jdk/bin/java")).unwrap();

        assert_eq!(resolve_with(&dir.0.join("jdk"), None), Ok(dir.0.join("jdk/bin/java")));
    }

    #[test]
    fn lone_binary_is_refused_by_its_host_path() {
        let dir = TempDir::new();
        let binary = dir.file("doc/java");
        let host = PathBuf::from("/nonexistent/java-25-openjdk/bin/java");

        assert_eq!(resolve_with(&binary, Some(host.clone())), Err(PortalJavaError::MissingHome(host)));
        assert_eq!(resolve_with(&binary, None), Err(PortalJavaError::MissingHome(binary)));
    }

    #[test]
    fn lone_binary_runs_from_where_the_sandbox_can_see_it() {
        let dir = TempDir::new();
        let document = dir.file("doc/java");
        let binary = dir.file("jdk/bin/java");
        dir.file("jdk/lib/modules");
        dir.file("jdk/conf/security/java.security");

        assert_eq!(resolve_with(&document, Some(binary.clone())), Ok(binary));
    }

    #[test]
    fn settings_hidden_in_etc_are_refused() {
        let dir = TempDir::new();
        dir.file("jdk/bin/java");
        dir.file("jdk/lib/modules");
        std::os::unix::fs::symlink("/nonexistent/java25-openjdk", dir.0.join("jdk/conf")).unwrap();
        let host = PathBuf::from("/nonexistent/java-25-openjdk");

        assert_eq!(
            resolve_with(&dir.0.join("jdk"), Some(host.clone())),
            Err(PortalJavaError::MissingSettings(host)),
        );
    }

    #[test]
    fn folder_without_java_is_refused() {
        let dir = TempDir::new();
        dir.file("other/readme.txt");
        let path = dir.0.join("other");

        assert_eq!(resolve_with(&path, None), Err(PortalJavaError::NoJava(path)));
    }
}
