//! A temporary LocalSkin for CustomSkinLoader, scoped to the game directory.
//! The original PNG stays in the account, independent of the instance and mod.
use std::{
    fs::{self, File},
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
};

use bridge::account::OfflineSkin;
use image::{ImageFormat, Rgba};
use schema::minecraft_profile::SkinVariant;

#[derive(Debug)]
pub(crate) struct LocalSkin {
    path: PathBuf,
    png: Vec<u8>,
}

impl LocalSkin {
    pub fn install(game: &Path, username: &str, skin: &OfflineSkin) -> io::Result<Self> {
        // Offline names can contain punctuation. Never use a path or a device name.
        let file = format!("{username}.png");
        if username.is_empty()
            || username.len() > 16
            || sanitize_filename::sanitize_with_options(
                &file,
                sanitize_filename::Options {
                    windows: true,
                    ..Default::default()
                },
            ) != file
        {
            return Err(io::Error::other("This player name cannot be used as a skin filename"));
        }
        let png = local_png(skin)?;
        let mut path = game.to_owned();
        for name in ["CustomSkinLoader", "LocalSkin", "skins"] {
            path.push(name);
            match fs::create_dir(&path) {
                Ok(()) => {},
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && path.symlink_metadata()?.is_dir() => {},
                Err(e) => return Err(e),
            }
        }
        path.push(file);
        let mut output = File::create_new(&path).map_err(|err| {
            if err.kind() == io::ErrorKind::AlreadyExists {
                io::Error::other("An existing CustomSkinLoader skin was left untouched")
            } else {
                err
            }
        })?;
        if let Err(err) = output.write_all(&png) {
            drop(output);
            _ = fs::remove_file(path);
            return Err(err);
        }
        Ok(Self { path, png })
    }
}

impl Drop for LocalSkin {
    fn drop(&mut self) {
        // Someone may have replaced or edited the file during play.
        let Ok(meta) = self.path.symlink_metadata() else { return };
        if !meta.is_file() || meta.len() != self.png.len() as u64 {
            return;
        }
        let mut current = Vec::new();
        if File::open(&self.path)
            .and_then(|f| f.take(meta.len() + 1).read_to_end(&mut current))
            .is_ok()
            && current == self.png
            && let Err(err) = fs::remove_file(&self.path)
        {
            log::warn!("Could not remove temporary offline skin: {err}");
        }
    }
}

/// LocalSkin's automatic model detection compares the two rightmost arm columns
/// with the unused background pixel at (63, 20). Only adjust the game copy.
fn local_png(skin: &OfflineSkin) -> io::Result<Vec<u8>> {
    let mut image = crate::skin_manager::decode_offline_skin(skin).map_err(io::Error::other)?.into_rgba8();
    image.put_pixel(63, 20, Rgba([0; 4]));
    for x in 54..56 {
        for y in 20..32 {
            let pixel = image.get_pixel_mut(x, y);
            if skin.variant == SkinVariant::Slim {
                *pixel = Rgba([0; 4]);
            } else {
                pixel[3] = 255;
            }
        }
    }
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).map_err(io::Error::other)?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skin(variant: SkinVariant) -> OfflineSkin {
        OfflineSkin {
            png: include_bytes!("../../../../assets/images/default_skin.png").as_slice().into(),
            variant,
        }
    }

    #[test]
    fn only_the_game_copy_has_its_arm_markers_adjusted() {
        for variant in [SkinVariant::Classic, SkinVariant::Slim] {
            let original = skin(variant);
            let copy = image::load_from_memory(&local_png(&original).unwrap()).unwrap().into_rgba8();
            let unchanged = image::load_from_memory(&original.png).unwrap().into_rgba8();
            assert_eq!(copy[(8, 8)], unchanged[(8, 8)]);
            assert_eq!(copy[(63, 20)][3], 0);
            for x in 54..56 {
                for y in 20..32 {
                    assert_eq!(copy[(x, y)][3] == 0, variant == SkinVariant::Slim);
                }
            }
        }
    }

    #[test]
    fn accepts_legacy_png_and_rejects_wrong_size_and_unknown_models() {
        let mut legacy = skin(SkinVariant::Classic);
        for height in [32, 33] {
            let mut png = Cursor::new(Vec::new());
            image::RgbaImage::new(64, height).write_to(&mut png, ImageFormat::Png).unwrap();
            legacy.png = png.into_inner().into();
            assert_eq!(local_png(&legacy).is_ok(), height == 32);
            assert_eq!(crate::skin_manager::offline_head(&legacy).is_ok(), height == 32);
        }
        assert!(local_png(&skin(SkinVariant::Other)).is_err());
    }

    #[test]
    fn local_skin_is_temporary_and_user_files_are_never_replaced() {
        let dir = std::env::temp_dir().join(format!("pandora-offline-skin-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let _cleanup = scopeguard::guard(&dir, |d| {
            _ = fs::remove_dir_all(d);
        });
        let skin = skin(SkinVariant::Slim);
        assert!(LocalSkin::install(&dir, "../test", &skin).is_err());
        let path = dir.join("CustomSkinLoader/LocalSkin/skins/Player.png");
        let playing = LocalSkin::install(&dir, "Player", &skin).unwrap();
        assert_eq!(fs::read(&path).unwrap(), local_png(&skin).unwrap());
        drop(playing);
        assert!(!path.exists());
        let playing = LocalSkin::install(&dir, "Player", &skin).unwrap();
        let replacement = vec![1; playing.png.len()];
        fs::write(&path, &replacement).unwrap();
        drop(playing);
        assert!(LocalSkin::install(&dir, "Player", &skin).is_err());
        assert_eq!(fs::read(path).unwrap(), replacement);
    }
}
