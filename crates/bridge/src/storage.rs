use std::{sync::Arc, time::SystemTime};

use schema::content::ContentSource;

use crate::instance::{ContentFolder, ContentSummary, InstanceID};

/// What the launcher's own folders take up, in bytes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StorageUsage {
    /// Downloaded content that a single instance uses.
    pub unique: u64,
    /// Downloaded content that several instances use, stored once.
    pub shared: u64,
    /// Downloaded content that no instance uses.
    pub unused: u64,
    /// Minecraft's own files, its libraries and Java, which every instance uses.
    pub game: u64,
}

impl StorageUsage {
    pub fn total(&self) -> u64 {
        self.unique + self.shared + self.unused + self.game
    }
}

/// A mod, pack or other content that was downloaded, which the launcher keeps a copy of.
#[derive(Debug, Clone)]
pub struct Download {
    pub hash: [u8; 20],
    pub size: u64,
    pub downloaded: SystemTime,
    pub summary: Arc<ContentSummary>,
    pub source: ContentSource,
    /// What an instance that uses it calls the file, as the launcher's own copy has no name.
    pub filename: Option<Arc<str>>,
    pub used_by: Arc<[DownloadUse]>,
}

/// An instance or server that uses a download, and through which of its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadUse {
    pub instance: InstanceID,
    pub folder: ContentFolder,
    /// The download itself, or the modpack that brings it.
    pub filename: Arc<str>,
    pub in_modpack: bool,
}

/// `bytes` in the largest unit that keeps it at 1 or more, such as `1.5 GiB`.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }

    let mut size = bytes as f64 / 1024.0;
    let mut unit = 0;
    // What would round up to 1024.0 already belongs to the next unit
    while size >= 1023.95 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::format_size;

    #[test]
    fn sizes_read_well_at_every_scale() {
        for (bytes, expected) in [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1.0 KiB"),
            (1536 * 1024, "1.5 MiB"),
            ((1 << 30) - 1, "1.0 GiB"),
            (5 << 30, "5.0 GiB"),
            (3 << 40, "3.0 TiB"),
            (5000 << 40, "5000.0 TiB"),
        ] {
            assert_eq!(format_size(bytes), expected);
        }
    }
}
