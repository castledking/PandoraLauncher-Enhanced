//! A patchline can change Java requirements independently of the launcher.
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use bridge::{hytale::HytaleServerId, modal_action::ModalAction};
use schema::hytale::{self, HytaleServerConfiguration, HytaleServerFiles};
use zip::ZipArchive;

use crate::{
    BackendState,
    launch::{JavaOverrides, Launcher},
};

fn required_java(jar: &Path) -> u32 {
    // A legacy import or a future renamed entry point retains the original baseline.
    let main = || -> Option<u32> {
        let mut zip = ZipArchive::new(File::open(jar).ok()?).ok()?;
        let mut class = zip.by_name("com/hypixel/hytale/Main.class").ok()?;
        let mut header = [0u8; 8];
        class.read_exact(&mut header).ok()?;
        if header[..4] != [0xca, 0xfe, 0xba, 0xbe] {
            return None;
        }
        u32::from(u16::from_be_bytes([header[6], header[7]])).checked_sub(44)
    };
    main().unwrap_or_default().max(hytale::JAVA_MAJOR)
}

impl BackendState {
    pub(crate) fn hytale_java_options(&self, id: HytaleServerId) -> Option<(u32, Vec<(u32, PathBuf)>)> {
        let dir = self.hytale.entries.lock().get(&id)?.server_dir();
        let required = required_java(&dir.join(hytale::SERVER_JAR));
        let mut options: Vec<_> = self
            .launcher
            .system_java_binaries()
            .filter(|(major, _)| *major >= required)
            .map(|(major, path)| (major, path.canonicalize().unwrap_or(path)))
            .collect();
        options.sort();
        Some((required, options))
    }

    pub(super) async fn resolve_hytale_java(
        self: &Arc<Self>,
        configuration: &HytaleServerConfiguration,
        files: &HytaleServerFiles,
        modal_action: &ModalAction,
    ) -> Result<PathBuf, String> {
        let required = required_java(&files.server_dir.join(hytale::SERVER_JAR));
        if let Some(binary) = configuration.jvm_binary.as_ref().filter(|b| b.enabled) {
            let path = match binary.path.as_deref() {
                Some(path) => Launcher::find_chosen_java_binary(path).map_err(|error| error.to_string())?,
                None => None,
            };
            let path = path.ok_or_else(|| {
                format!("Select Java {required} or newer in Server Settings → Java, or choose Automatic.")
            })?;
            let major = self.launcher.get_major_java_version(&path).ok_or_else(|| {
                format!(
                    "Cannot verify {}. Select Java {required} or newer in Server Settings → Java.",
                    path.display()
                )
            })?;
            if major < required {
                return Err(format!(
                    "This server requires Java {required} or newer. {} is Java {major}. Choose Automatic or a newer installation in Server Settings → Java.",
                    path.display()
                ));
            }
            return Ok(path);
        }
        if required > hytale::JAVA_MAJOR {
            return self.launcher.find_system_java_binary(required).ok_or_else(|| format!(
                "This server requires Java {required} or newer. Install Java {required} and choose it in Server Settings → Java, or restore the previous server package."
            ));
        }
        self.launcher
            .load_java_binary_for_server(
                &self.meta,
                &self.http_client_provider.client(),
                JavaOverrides::default(),
                hytale::JAVA_COMPONENT.into(),
                required,
                Some(modal_action),
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn reads_installed_bytecode_instead_of_guessing_from_channel() {
        let dir = std::env::temp_dir().join(format!("java-check-{}", rand::random::<u64>()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("server.jar");
        assert_eq!(required_java(&path), 25);
        for (class, major) in [(69, 25), (71, 27), (65, 25), (72, 28)] {
            let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
            writer
                .start_file("com/hypixel/hytale/Main.class", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, class]).unwrap();
            writer.finish().unwrap();
            assert_eq!(required_java(&path), major);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
