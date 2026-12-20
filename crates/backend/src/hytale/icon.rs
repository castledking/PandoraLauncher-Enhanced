//! One launcher-owned sidecar per server, outside the game's working directory. The icon
//! picker returns either an embedded SVG name or PNG/GIF bytes. Their prefixes are disjoint,
//! so switching formats only needs one atomic replacement and never rewrites server settings.

use std::{fs, io::Cursor, path::Path};

use anyhow::{Context, Result, ensure};
use bridge::{hytale::HytaleServerId, message::EmbeddedOrRaw};

use super::{HytaleServers, RECORD};
use crate::{BackendState, instance::IconFormat};

const FILE: &str = ".pandora-icon";
const MAX_BYTES: u64 = 16 * 1024 * 1024;

fn validate(icon: &EmbeddedOrRaw) -> Result<&[u8]> {
    match icon {
        EmbeddedOrRaw::Embedded(path) => {
            let name = path.strip_prefix("icons/").and_then(|name| name.strip_suffix(".svg"));
            ensure!(
                name.is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
                "Invalid embedded icon name"
            );
            Ok(path.as_bytes())
        },
        EmbeddedOrRaw::Raw(bytes) => {
            ensure!(bytes.len() as u64 <= MAX_BYTES, "Icons must be 16 MiB or smaller");
            let format = match IconFormat::from_bytes(bytes).context("Choose a PNG or GIF icon")? {
                IconFormat::Png => image::ImageFormat::Png,
                IconFormat::Gif => image::ImageFormat::Gif,
            };
            let mut reader = image::ImageReader::with_format(Cursor::new(&**bytes), format);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(4096);
            limits.max_image_height = Some(4096);
            reader.limits(limits);
            reader.decode().context("Invalid icon or image larger than 4096 × 4096")?;
            Ok(bytes)
        },
    }
}

pub(super) fn load(root: &Path) -> Option<EmbeddedOrRaw> {
    let path = root.join(FILE);
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let icon = if bytes.starts_with(b"icons/") {
        EmbeddedOrRaw::Embedded(std::str::from_utf8(&bytes).ok()?.into())
    } else {
        EmbeddedOrRaw::Raw(bytes.into())
    };
    validate(&icon).ok()?;
    Some(icon)
}

impl HytaleServers {
    fn set_icon(&self, id: HytaleServerId, icon: EmbeddedOrRaw) -> Result<()> {
        let bytes = validate(&icon)?;
        // Hold the registry lock through the write so rename/delete can't move the folder.
        let mut entries = self.entries.lock();
        let entry = entries.get_mut(&id).context("Unable to find that Hytale server")?;
        ensure!(
            entry.root.symlink_metadata()?.is_dir() && entry.root.join(RECORD).is_file(),
            "Missing Hytale server folder or record"
        );
        crate::fs::write_safe(&entry.root.join(FILE), bytes)?;
        entry.icon = Some(icon);
        Ok(())
    }
}

impl BackendState {
    pub(crate) fn set_hytale_server_icon(&self, id: HytaleServerId, icon: EmbeddedOrRaw) {
        match self.hytale.set_icon(id, icon) {
            Ok(()) => self.send_hytale_servers(),
            Err(err) => self.send.send_error(format!("Unable to save Hytale server icon: {err}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_icons_persist_and_failed_edits_keep_the_previous_choice() -> Result<()> {
        let root = std::env::temp_dir().join(format!("hytale-icon-{:x}", rand::random::<u128>()));
        fs::create_dir(&root)?;
        let _cleanup = scopeguard::guard(&root, |root| {
            let _ = fs::remove_dir_all(root);
        });
        fs::write(root.join(RECORD), b"original settings")?;
        let servers = HytaleServers::default();
        let id = servers.register("Test".into(), root.as_path().into(), Default::default());
        assert!(servers.entries.lock()[&id].icon.is_none());

        for format in [image::ImageFormat::Png, image::ImageFormat::Gif] {
            let mut bytes = Cursor::new(Vec::new());
            image::DynamicImage::new_rgba8(1, 1).write_to(&mut bytes, format)?;
            let bytes = bytes.into_inner();
            servers.set_icon(id, EmbeddedOrRaw::Raw(bytes.clone().into()))?;
            assert!(matches!(load(&root), Some(EmbeddedOrRaw::Raw(raw)) if *raw == bytes[..]));
        }

        servers.set_icon(id, EmbeddedOrRaw::Embedded("icons/box.svg".into()))?;
        assert!(servers.set_icon(id, EmbeddedOrRaw::Raw(b"GIF89a".as_slice().into())).is_err());
        assert!(servers.set_icon(id, EmbeddedOrRaw::Embedded("icons/../bad.svg".into())).is_err());
        assert!(matches!(load(&root), Some(EmbeddedOrRaw::Embedded(path)) if &*path == "icons/box.svg"));
        assert_eq!(fs::read(root.join(RECORD))?, b"original settings");

        fs::remove_file(root.join(FILE))?;
        fs::create_dir(root.join(FILE))?;
        assert!(servers.set_icon(id, EmbeddedOrRaw::Embedded("icons/cat.svg".into())).is_err());
        assert!(
            matches!(&servers.entries.lock()[&id].icon, Some(EmbeddedOrRaw::Embedded(path)) if &**path == "icons/box.svg")
        );
        Ok(())
    }
}
