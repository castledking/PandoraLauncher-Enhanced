//! The capes that were made or saved here: a folder of pictures, each a cape of its own. Ears have
//! a folder like it.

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
use image::{RgbaImage, codecs::png::PngDecoder};
use schema::unique_bytes::UniqueBytes;

use crate::{
    FrontendDirectories,
    cape::{self, Cape, CapePreview},
    ears,
    interface_config::InterfaceConfig,
    minecraft_capes::MOD_NAME,
    skin_editor::{
        document::{Document, Problem},
        footage::Footage,
    },
};

/// Larger files can't be capes, and aren't worth reading to find out.
const MAX_FILE_SIZE: u64 = 32 << 20;

/// What the folder starts out with, and the names to give them there.
const DEFAULTS: &[(&str, &[u8])] = &[
    ("Ember Keep.png", include_bytes!("../../../assets/capes/ember-keep.png")),
    ("Mosslight.png", include_bytes!("../../../assets/capes/mosslight.png")),
    ("Tideline Signal.png", include_bytes!("../../../assets/capes/tideline-signal.png")),
];

/// The same for the folder of ears.
const DEFAULT_EARS: &[(&str, &[u8])] = &[
    ("Bear.png", include_bytes!("../../../assets/ears/bear.png")),
    ("Cat.png", include_bytes!("../../../assets/ears/cat.png")),
    ("Fox.png", include_bytes!("../../../assets/ears/fox.png")),
];

/// When the defaults say they were made: in 2000, so that all others come before them.
const DEFAULTS_MODIFIED: Duration = Duration::from_secs(946_684_800);

/// A picture in one of the folders, and what's shown of it in a list.
pub struct Saved<T> {
    /// The name of its file.
    pub file: Arc<str>,
    pub png: UniqueBytes,
    pub preview: Arc<T>,
    pub modified: SystemTime,
}

pub type SavedCape = Saved<CapePreview>;
/// Their picture is so small that all of it is kept.
pub type SavedEars = Saved<RgbaImage>;

impl<T> Clone for Saved<T> {
    fn clone(&self) -> Self {
        Self {
            file: self.file.clone(),
            png: self.png.clone(),
            preview: self.preview.clone(),
            modified: self.modified,
        }
    }
}

impl<T> Saved<T> {
    pub fn name(&self) -> &str {
        self.file.strip_suffix(".png").unwrap_or(&self.file)
    }
}

/// What was last saved from elsewhere than the page that shows it, by its file.
#[derive(Default)]
pub struct LastSaved(pub Option<Kept>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    Cape(Arc<str>),
    Ears(Arc<str>),
}

impl Global for LastSaved {}

pub fn folder(cx: &App) -> Arc<Path> {
    cx.global::<FrontendDirectories>().cape_folder.clone()
}

pub fn ears_folder(cx: &App) -> Arc<Path> {
    cx.global::<FrontendDirectories>().ears_folder.clone()
}

/// Puts the default capes and ears in their folders. Each is only ever added once, so that deleting one gets rid
/// of it. Those from an earlier version are brought up to date.
pub fn add_defaults(cx: &mut App) {
    let folder = folder(cx);
    for (file, png) in DEFAULTS {
        if InterfaceConfig::get(cx).added_default_capes.iter().any(|added| added == file) {
            if let Err(error) = renew_default(&folder, file, png) {
                log::warn!("Couldn't bring {file} up to date: {error}");
            }
            continue;
        }
        match add_default(&folder, file, png) {
            Ok(()) => InterfaceConfig::get_mut(cx).added_default_capes.push(file.to_string()),
            Err(error) => log::warn!("Couldn't add {file} to the capes: {error}"),
        }
    }
    let folder = ears_folder(cx);
    for (file, png) in DEFAULT_EARS {
        if InterfaceConfig::get(cx).added_default_ears.iter().any(|added| added == file) {
            continue;
        }
        match add_default(&folder, file, png) {
            Ok(()) => InterfaceConfig::get_mut(cx).added_default_ears.push(file.to_string()),
            Err(error) => log::warn!("Couldn't add {file} to the ears: {error}"),
        }
    }
}

fn add_default(folder: &Path, file: &str, png: &[u8]) -> io::Result<()> {
    let path = folder.join(file);
    if path.exists() {
        return Ok(());
    }
    fs::create_dir_all(folder)?;
    write_default(&path, png)
}

/// Replaces a default cape with how it is now, if it's still there and as it was added. Saving over
/// it gives it another date.
fn renew_default(folder: &Path, file: &str, png: &[u8]) -> io::Result<()> {
    let path = folder.join(file);
    let modified = fs::metadata(&path).and_then(|metadata| metadata.modified());
    let is_as_added = modified.is_ok_and(|modified| modified == SystemTime::UNIX_EPOCH + DEFAULTS_MODIFIED);
    if is_as_added && fs::read(&path)? != png {
        write_default(&path, png)?;
    }
    Ok(())
}

fn write_default(path: &Path, png: &[u8]) -> io::Result<()> {
    write(path, png)?;
    // It's no less of a cape without
    let modified = SystemTime::UNIX_EPOCH + DEFAULTS_MODIFIED;
    _ = File::options().write(true).open(path).and_then(|file| file.set_modified(modified));
    Ok(())
}

/// Every cape in the folder, the newest first. Those in `known` that haven't changed since aren't
/// read again.
pub fn read(folder: &Path, known: &[SavedCape]) -> Vec<SavedCape> {
    read_all(folder, known, |png| Cape::read(png).map(|cape| CapePreview::new(&cape)))
}

/// The same for the folder of ears.
pub fn read_ears(folder: &Path, known: &[SavedEars]) -> Vec<SavedEars> {
    read_all(folder, known, ears::read)
}

fn read_all<T>(folder: &Path, known: &[Saved<T>], preview: impl Fn(&[u8]) -> Option<T>) -> Vec<Saved<T>> {
    // It isn't there until the first one is saved
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut saved: Vec<_> = entries.filter_map(|entry| read_one(&entry.path(), known, &preview)).collect();
    saved.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.file.cmp(&b.file)));
    saved
}

fn read_one<T>(path: &Path, known: &[Saved<T>], preview: impl Fn(&[u8]) -> Option<T>) -> Option<Saved<T>> {
    let file: Arc<str> = path.file_name()?.to_str()?.into();
    if !file.ends_with(".png") || file.starts_with('.') {
        return None;
    }
    let metadata = fs::metadata(path)
        .ok()
        .filter(|metadata| metadata.is_file() && metadata.len() <= MAX_FILE_SIZE)?;
    let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let same = |saved: &&Saved<T>| {
        saved.file == file && saved.modified == modified && saved.png.len() as u64 == metadata.len()
    };
    if let Some(known) = known.iter().find(same) {
        return Some(known.clone());
    }
    let png = fs::read(path).ok()?;
    Some(Saved {
        preview: Arc::new(preview(&png)?),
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

/// A cape that's in a file from elsewhere, to look at before it's added.
pub struct FoundCape {
    pub name: String,
    /// What it was found in, which may turn out to only be a picture.
    pub file: Vec<u8>,
    /// Whether it says itself that it's a cape.
    pub is_certain: bool,
    pub png: UniqueBytes,
    pub size: (u32, u32),
    pub frames: usize,
    /// What there is to do about its wings, and the cape with that done.
    pub better_wings: Option<(Problem, UniqueBytes)>,
}

impl FoundCape {
    /// Looks for a cape in a file, and gives that back if it's something else.
    pub fn read(name: Option<String>, file: Vec<u8>) -> Result<Self, (String, Vec<u8>)> {
        let name = name.unwrap_or_else(|| t::capes::library::unnamed().into());
        let png = from_file(&file).map(|png| UniqueBytes::new(&png));
        let Some((png, cape)) = png.and_then(|png| Cape::read(&png).map(|cape| (png, cape))) else {
            return Err((name, file));
        };
        let mut document = Document::from_cape(&cape);
        let better_wings = document.problems(&document.flattened()).first().copied().map(|problem| {
            document.fix(problem);
            (problem, UniqueBytes::new(&document.to_png()))
        });
        Ok(Self {
            is_certain: cape::is_from_pandora(&file),
            size: cape.frames[0].picture.dimensions(),
            frames: cape.frames.len(),
            name,
            file,
            png,
            better_wings,
        })
    }
}

/// Ears that are in a file from elsewhere.
pub struct FoundEars {
    pub name: String,
    pub png: UniqueBytes,
    pub picture: Arc<RgbaImage>,
}

impl FoundEars {
    pub fn read(name: Option<String>, file: &[u8]) -> Option<Self> {
        Some(Self {
            picture: Arc::new(ears::read(file)?),
            png: UniqueBytes::new(file),
            name: name.unwrap_or_else(|| t::capes::ears::title().into()),
        })
    }
}

/// What to call what's in a file, going by its own name. Those from MinecraftCapes are only called
/// by a hash, which says nothing.
pub fn name_from(path: &Path) -> Option<String> {
    let name = path.file_stem()?.to_string_lossy().into_owned();
    let is_hash = name.len() >= 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
    (!is_hash).then_some(name)
}

/// A file that can be added on the skins page.
pub enum SkinOrCape {
    Skin(UniqueBytes),
    Cape(FoundCape),
    Ears(FoundEars),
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
        let name = name_from(path);
        if ears::read(&file).is_some() {
            return FoundEars::read(name, &file).map(Self::Ears);
        }
        FoundCape::read(name, file).ok().map(Self::Cape)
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

    use super::{
        DEFAULT_EARS, DEFAULTS, FoundCape, FoundEars, SkinOrCape, add_default, delete, file_name, name_from, read,
        read_ears, rename, renew_default, save,
    };
    use crate::{
        cape::{Cape, tests::cape},
        skin_editor::document::{Document, Problem},
    };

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
    fn default_capes_have_wings() {
        for (file, png) in DEFAULTS {
            let document = Document::from_cape(&Cape::read(png).unwrap());
            assert_eq!(document.problems(&document.flattened()), [], "{file}");
        }
    }

    #[test]
    fn default_capes_are_renewed_unless_changed() {
        let test = TestFolder(std::env::temp_dir().join(format!("pandora-renewed-capes-{}", std::process::id())));
        let folder = test.0.join("capes");
        let shade = |shade: u8| cape(Some(r#"{"version":1,"frames":1}"#), 64, &[[shade, 0, 0, 255]]);
        let (old, new, own) = (shade(1), shade(2), shade(3));
        for file in ["Kept.png", "Changed.png"] {
            add_default(&folder, file, &old).unwrap();
        }
        let same = SkinDestination::File {
            name: "Changed.png".into(),
        };
        save(&folder, &own, &same).unwrap();
        for file in ["Kept.png", "Changed.png", "Deleted.png"] {
            renew_default(&folder, file, &new).unwrap();
        }

        let capes = read(&folder, &[]);
        let capes: Vec<_> = capes.iter().map(|cape| (&*cape.file, cape.png.to_vec())).collect();
        assert_eq!(capes, [("Changed.png", own), ("Kept.png", new)], "which still comes last");
    }

    #[test]
    fn found_capes_say_what_could_be_better() {
        let found = |png: Vec<u8>| FoundCape::read(Some("Banner".into()), png).ok();
        let red = cape(None, 64, &[[255, 0, 0, 255]]);
        let boxes = found(red.clone()).unwrap();
        assert_eq!((boxes.size, boxes.frames, boxes.is_certain), ((64, 32), 1, false));
        assert_eq!((&*boxes.png, &boxes.file), (&*red, &red), "it's kept as it is");
        let (problem, better) = boxes.better_wings.unwrap();
        assert_eq!(problem, Problem::BoxWings);
        let better = found(better.to_vec()).unwrap();
        assert!(better.is_certain && better.better_wings.is_none());

        let (name, file) = FoundCape::read(Some("Photo".into()), cape(None, 128, &[[255, 0, 0, 255]])).err().unwrap();
        assert!(name == "Photo" && !file.is_empty());
    }

    #[test]
    fn ears_have_a_folder_like_capes() {
        let test = TestFolder(std::env::temp_dir().join(format!("pandora-ears-{}", std::process::id())));
        let folder = test.0.join("ears");
        for (file, png) in DEFAULT_EARS {
            assert_eq!(file_name(file), *file);
            add_default(&folder, file, png).unwrap();
        }
        let own = SkinDestination::New { name: "Mine".into() };
        assert_eq!(&*save(&folder, DEFAULT_EARS[0].1, &own).unwrap(), "Mine.png");
        let (_, a_cape) = DEFAULTS[0];
        fs::write(folder.join("a cape.png"), a_cape).unwrap();
        let names =
            |folder: &PathBuf| -> Vec<_> { read_ears(folder, &[]).iter().map(|ears| ears.name().to_owned()).collect() };
        assert_eq!(names(&folder), ["Mine", "Bear", "Cat", "Fox"], "the defaults come last");
        rename(&folder, "Mine.png", "Panda").unwrap();
        delete(&folder, "Cat.png").unwrap();
        assert_eq!(names(&folder), ["Panda", "Bear", "Fox"]);

        // The skins page takes them as well, and tells them apart
        assert!(
            matches!(SkinOrCape::read(&folder.join("Fox.png")), Some(SkinOrCape::Ears(ears)) if ears.name == "Fox")
        );
        assert!(matches!(SkinOrCape::read(&folder.join("a cape.png")), Some(SkinOrCape::Cape(_))));
        assert!(FoundEars::read(None, a_cape).is_none());
    }

    #[test]
    fn hashes_are_no_names() {
        let hash = "79394dafdae1339389eb9e489f3042577121031c1df0126d1437dfde55e7dc0e";
        for (file, name) in [
            ("/home/a/Fluffy ears.v2.png", Some("Fluffy ears.v2")),
            (hash, None),
            ("deadbeef.png", Some("deadbeef")),
        ] {
            assert_eq!(name_from(file.as_ref()).as_deref(), name);
        }
        assert_eq!(name_from(format!("{hash}.png").as_ref()), None);
        assert_eq!(FoundEars::read(None, DEFAULT_EARS[0].1).unwrap().name, "Ears");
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
