//! The capes that were made or saved here: a folder of pictures, each a cape of its own.

use std::{
    borrow::Cow,
    fs::{self, File},
    io::{self, Cursor},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use bridge::message::SkinDestination;
use gpui::{App, Global};
use image::codecs::png::PngDecoder;
use schema::unique_bytes::UniqueBytes;

use crate::{
    FrontendDirectories,
    cape::{self, Cape, CapePreview},
    interface_config::InterfaceConfig,
    minecraft_capes::MOD_NAME,
    skin_editor::footage::Footage,
};

/// Larger files can't be capes, and aren't worth reading to find out.
const MAX_FILE_SIZE: u64 = 32 << 20;

/// What the folder starts out with, and the names to give them there.
const DEFAULTS: &[(&str, &[u8])] = &[
    ("Ember Keep.png", include_bytes!("../../../assets/capes/ember-keep.png")),
    ("Mosslight.png", include_bytes!("../../../assets/capes/mosslight.png")),
    ("Tideline Signal.png", include_bytes!("../../../assets/capes/tideline-signal.png")),
];

/// When the default capes say they were made: in 2000, so that all others come before them.
const DEFAULTS_MODIFIED: Duration = Duration::from_secs(946_684_800);

/// A cape in the folder.
#[derive(Clone)]
pub struct SavedCape {
    /// The name of its file.
    pub file: Arc<str>,
    pub png: UniqueBytes,
    pub preview: Arc<CapePreview>,
    pub modified: SystemTime,
}

impl SavedCape {
    pub fn name(&self) -> &str {
        self.file.strip_suffix(".png").unwrap_or(&self.file)
    }
}

/// The cape that was last saved from elsewhere than the page that shows them, by its file.
#[derive(Default)]
pub struct LastSaved(pub Option<Arc<str>>);

impl Global for LastSaved {}

pub fn folder(cx: &App) -> Arc<Path> {
    cx.global::<FrontendDirectories>().cape_folder.clone()
}

/// Puts the default capes in the folder. Each is only ever added once, so that deleting one gets rid
/// of it.
pub fn add_defaults(cx: &mut App) {
    let folder = folder(cx);
    for (file, png) in DEFAULTS {
        if InterfaceConfig::get(cx).added_default_capes.iter().any(|added| added == file) {
            continue;
        }
        match add_default(&folder, file, png) {
            Ok(()) => InterfaceConfig::get_mut(cx).added_default_capes.push(file.to_string()),
            Err(error) => log::warn!("Couldn't add {file} to the capes: {error}"),
        }
    }
}

fn add_default(folder: &Path, file: &str, png: &[u8]) -> io::Result<()> {
    let path = folder.join(file);
    if path.exists() {
        return Ok(());
    }
    fs::create_dir_all(folder)?;
    write(&path, png)?;
    // It's no less of a cape without
    let modified = SystemTime::UNIX_EPOCH + DEFAULTS_MODIFIED;
    _ = File::options().write(true).open(&path).and_then(|file| file.set_modified(modified));
    Ok(())
}

/// Every cape in the folder, the newest first. Those in `known` that haven't changed since aren't
/// read again.
pub fn read(folder: &Path, known: &[SavedCape]) -> Vec<SavedCape> {
    // It isn't there until the first cape is saved
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut capes: Vec<_> = entries.filter_map(|entry| read_one(&entry.path(), known)).collect();
    capes.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.file.cmp(&b.file)));
    capes
}

fn read_one(path: &Path, known: &[SavedCape]) -> Option<SavedCape> {
    let file: Arc<str> = path.file_name()?.to_str()?.into();
    if !file.ends_with(".png") || file.starts_with('.') {
        return None;
    }
    let metadata = fs::metadata(path)
        .ok()
        .filter(|metadata| metadata.is_file() && metadata.len() <= MAX_FILE_SIZE)?;
    let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let same =
        |cape: &&SavedCape| cape.file == file && cape.modified == modified && cape.png.len() as u64 == metadata.len();
    if let Some(known) = known.iter().find(same) {
        return Some(known.clone());
    }
    let png = fs::read(path).ok()?;
    Some(SavedCape {
        preview: Arc::new(CapePreview::new(&Cape::read(&png)?)),
        png: UniqueBytes::new(&png),
        file,
        modified,
    })
}

/// What to keep of a file with a cape in it, whichever kind it is. A picture that's not a cape is
/// something to make one of instead.
pub fn from_file(file: &[u8]) -> Option<Cow<'_, [u8]>> {
    let is_animated = PngDecoder::new(Cursor::new(file)).is_ok_and(|png| png.is_apng().unwrap_or(false));
    if !is_animated && Cape::is_one(file) {
        return Some(file.into());
    }
    Footage::read_cape(file).map(|cape| cape.to_png().into())
}

/// A file that can be added on the skins page.
pub enum SkinOrCape {
    Skin(UniqueBytes),
    Cape(Vec<u8>),
}

impl SkinOrCape {
    pub fn read(path: &Path) -> Option<Self> {
        if fs::metadata(path).ok()?.len() > MAX_FILE_SIZE {
            return None;
        }
        let file = fs::read(path).ok()?;
        if cape::is_skin(&file) {
            return Some(Self::Skin(UniqueBytes::new(&file)));
        }
        from_file(&file).map(|cape| Self::Cape(cape.into_owned()))
    }
}

/// Writes a cape into the folder, and returns the name of its file.
pub fn save(folder: &Path, png: &[u8], destination: &SkinDestination) -> io::Result<Arc<str>> {
    fs::create_dir_all(folder)?;
    let path = match destination {
        SkinDestination::New { name } => unused(folder, &file_name(name)),
        SkinDestination::File { name } => folder.join(file_name(name)),
        SkinDestination::Replace { .. } => return Err(io::ErrorKind::Unsupported.into()),
    };
    write(&path, png)?;
    Ok(name_of(&path))
}

/// Writes a file for another website next to the capes, in a folder of its own so it isn't taken for
/// one of them.
pub fn save_upload(folder: &Path, name: &str, contents: &[u8], extension: &str) -> io::Result<PathBuf> {
    let folder = folder.join(MOD_NAME);
    fs::create_dir_all(&folder)?;
    let path = folder.join(file_name(name)).with_extension(extension);
    write(&path, contents)?;
    Ok(path)
}

/// Gives a cape another name, and returns that of its file.
pub fn rename(folder: &Path, file: &str, name: &str) -> io::Result<Arc<str>> {
    let new = file_name(name);
    if new == file {
        return Ok(file.into());
    }
    // Only the case may have changed, which some systems don't tell apart
    let path = if new.eq_ignore_ascii_case(file) {
        folder.join(new)
    } else {
        unused(folder, &new)
    };
    fs::rename(folder.join(file), &path)?;
    Ok(name_of(&path))
}

pub fn delete(folder: &Path, file: &str) -> io::Result<()> {
    fs::remove_file(folder.join(file))
}

fn name_of(path: &Path) -> Arc<str> {
    path.file_name().unwrap_or_default().to_string_lossy().into()
}

/// Leaves what's there alone until all of the new one is written.
fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
    let partial = path.with_file_name(format!(".{}.saving", name_of(path)));
    fs::write(&partial, contents)
        .and_then(|_| fs::rename(&partial, path))
        .inspect_err(|_| _ = fs::remove_file(&partial))
}

fn unused(folder: &Path, file: &str) -> PathBuf {
    let stem = file.strip_suffix(".png").unwrap_or(file);
    (1..)
        .map(|number| match number {
            1 => folder.join(file),
            _ => folder.join(format!("{stem} ({number}).png")),
        })
        .find(|path| !path.exists())
        .expect("there's always a higher number")
}

/// What a cape of this name is saved as: a PNG directly in the folder, whatever's in the name.
fn file_name(name: &str) -> String {
    let name = name.trim();
    let name = name.strip_suffix(".png").unwrap_or(name).trim();
    let options = sanitize_filename::Options {
        windows: true,
        ..Default::default()
    };
    let name = sanitize_filename::sanitize_with_options(name, options);
    let name = name.trim_start_matches('.');
    format!("{}.png", if name.is_empty() { "cape" } else { name })
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use bridge::message::SkinDestination;

    use super::{DEFAULTS, add_default, delete, file_name, read, rename, save};
    use crate::cape::tests::cape;

    struct TestFolder(PathBuf);

    impl Drop for TestFolder {
        fn drop(&mut self) {
            _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn capes_are_saved_renamed_and_deleted() {
        let test = TestFolder(std::env::temp_dir().join(format!("pandora-capes-{}", std::process::id())));
        let folder = test.0.join("capes");
        assert!(read(&folder, &[]).is_empty());

        let red = cape(Some(r#"{"version":1,"frames":1}"#), 64, &[[255, 0, 0, 255]]);
        let blue = cape(Some(r#"{"version":1,"frames":1}"#), 64, &[[0, 0, 255, 255]]);
        let new = |name: &str| SkinDestination::New { name: name.into() };
        assert_eq!(&*save(&folder, &red, &new("Banner")).unwrap(), "Banner.png");
        assert_eq!(&*save(&folder, &blue, &new("Banner")).unwrap(), "Banner (2).png");
        // Saving again goes over the same file
        let same = SkinDestination::File {
            name: "Banner (2).png".into(),
        };
        assert_eq!(&*save(&folder, &red, &same).unwrap(), "Banner (2).png");

        fs::write(folder.join("notes.txt"), "not a cape").unwrap();
        fs::write(folder.join("broken.png"), "not a cape either").unwrap();
        let capes = read(&folder, &[]);
        assert_eq!(capes.len(), 2);
        assert!(capes.iter().all(|cape| *cape.png == *red && cape.preview.from_pandora));

        assert_eq!(&*rename(&folder, "Banner (2).png", "banner").unwrap(), "banner.png");
        assert_eq!(&*rename(&folder, "banner.png", "banner").unwrap(), "banner.png");
        assert_eq!(&*rename(&folder, "banner.png", "Flag").unwrap(), "Flag.png");
        delete(&folder, "Banner.png").unwrap();
        let names: Vec<_> = read(&folder, &capes).iter().map(|cape| cape.name().to_owned()).collect();
        assert_eq!(names, ["Flag"]);
    }

    #[test]
    fn default_capes_come_after_others() {
        let test = TestFolder(std::env::temp_dir().join(format!("pandora-default-capes-{}", std::process::id())));
        let folder = test.0.join("capes");
        let red = cape(Some(r#"{"version":1,"frames":1}"#), 64, &[[255, 0, 0, 255]]);
        for name in ["Red", "Mosslight"] {
            save(&folder, &red, &SkinDestination::New { name: name.into() }).unwrap();
        }
        for (file, png) in DEFAULTS {
            assert_eq!(file_name(file), *file);
            add_default(&folder, file, png).unwrap();
        }

        let capes = read(&folder, &[]);
        assert!(capes.iter().all(|cape| cape.preview.from_pandora));
        let (own, defaults) = capes.split_at(2);
        assert!(own.iter().all(|cape| *cape.png == *red), "one with the same name was replaced");
        let names: Vec<_> = defaults.iter().map(|cape| cape.name()).collect();
        assert_eq!(names, ["Ember Keep", "Tideline Signal"]);
    }

    #[test]
    fn names_stay_in_the_folder() {
        for (name, file) in [
            ("My cape", "My cape.png"),
            (" red.png ", "red.png"),
            ("", "cape.png"),
            ("../up", "up.png"),
        ] {
            assert_eq!(file_name(name), file);
        }
    }
}
