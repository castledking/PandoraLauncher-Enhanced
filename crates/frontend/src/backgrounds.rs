//! The backgrounds chosen for the launcher. A copy of each is kept in a folder of its own, where
//! one of them can be picked at random on every start.
//!
//! A background can bring a theme along, by having it at the end of its name: the launcher uses the
//! Arcade Dusk theme for as long as `sunset.gif.arcade` is its background.

use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
};

use gpui::{App, Img};
use rand::seq::SliceRandom;

use crate::{
    FrontendDirectories,
    interface_config::{InterfaceConfig, write_safe},
    themes::LauncherThemes,
};

/// A background's file name, taken apart.
#[derive(Debug, PartialEq, Eq)]
struct Name {
    stem: String,
    extension: String,
    /// What's after the extension.
    theme: Option<String>,
}

impl Name {
    fn of(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy();
        // From the end, as there can be dots in what comes before the extension
        name.rmatch_indices('.').find_map(|(dot, _)| {
            let after = &name[dot + 1..];
            let (extension, theme) = match after.split_once('.') {
                Some((extension, theme)) => (extension, Some(theme).filter(|theme| !theme.is_empty())),
                None => (after, None),
            };
            let is_known = extension.eq_ignore_ascii_case(VIDEO)
                || Img::extensions().iter().any(|known| extension.eq_ignore_ascii_case(known));
            is_known.then(|| Self {
                stem: name[..dot].into(),
                extension: extension.to_lowercase(),
                theme: theme.map(Into::into),
            })
        })
    }
}

const VIDEO: &str = "mp4";

/// What the folder starts out with once backgrounds are picked at random, and the names to give
/// them there.
const DEFAULTS: &[(&str, &[u8])] = &[
    (
        "sangonomiya-kokomi-shattered-glass.mp4.arcade",
        include_bytes!("../../../assets/backgrounds/sangonomiya-kokomi-shattered-glass.mp4"),
    ),
    (
        "frieren-quiet-ripples.mp4.phosphor",
        include_bytes!("../../../assets/backgrounds/frieren-quiet-ripples.mp4"),
    ),
    (
        "golden-zenitsu2.mp4.solar",
        include_bytes!("../../../assets/backgrounds/golden-zenitsu2.mp4"),
    ),
];

/// The extension of an image or a video, in lowercase, whether or not a theme comes after it.
pub(crate) fn extension(path: &Path) -> Option<String> {
    Name::of(path).map(|name| name.extension)
}

pub(crate) fn is_video(path: &Path) -> bool {
    extension(path).is_some_and(|extension| extension == VIDEO)
}

/// Whether it has to be played, rather than drawn as a picture.
pub(crate) fn is_animation(path: &Path) -> bool {
    extension(path).is_some_and(|extension| extension == VIDEO || extension == "gif")
}

/// Changes the launcher's background, along with the theme if it brings one.
pub(crate) fn set(path: Option<&Path>, cx: &mut App) {
    InterfaceConfig::get_mut(cx).background_image = path.map(|path| path.to_string_lossy().into_owned());
    use_its_theme(cx);
    InterfaceConfig::apply_theme(cx, true);
}

/// Turns picking a background on startup on or off.
pub(crate) fn set_random(random: bool, cx: &mut App) {
    InterfaceConfig::get_mut(cx).random_background = random;
    if random {
        add_defaults(cx);
        // Without one there would be nothing to see until the next startup
        if InterfaceConfig::get(cx).background_image.is_none() {
            pick_another(cx);
            InterfaceConfig::apply_theme(cx, true);
        }
    }
    cx.refresh_windows();
}

/// Puts the default backgrounds in the folder. Each is only ever added once, so that deleting one
/// gets rid of it.
fn add_defaults(cx: &mut App) {
    let folder = cx.global::<FrontendDirectories>().background_folder.clone();
    for (name, contents) in DEFAULTS {
        if InterfaceConfig::get(cx).added_default_backgrounds.iter().any(|added| added == name) {
            continue;
        }
        match write_safe(&folder.join(name), contents) {
            Ok(()) => InterfaceConfig::get_mut(cx).added_default_backgrounds.push(name.to_string()),
            Err(error) => log::warn!("Couldn't add {name} to the backgrounds folder: {error}"),
        }
    }
}

/// Picks another background, if that's turned on. The theme it brings still has to be applied.
pub(crate) fn pick_on_startup(cx: &mut App) {
    if InterfaceConfig::get(cx).random_background {
        // There may be new ones since the last update
        add_defaults(cx);
        pick_another(cx);
    }
}

fn pick_another(cx: &mut App) {
    let folder = cx.global::<FrontendDirectories>().background_folder.clone();
    let current = InterfaceConfig::get(cx).background_image.as_ref().map(PathBuf::from);
    let mut current = current.filter(|path| path.is_file());

    let mut backgrounds = in_folder(&folder, |theme| LauncherThemes::find(theme, cx).is_some());
    if let Some(outside) = current.clone().filter(|current| !backgrounds.contains(current)) {
        // It was chosen before they were kept
        match backgrounds.iter().find(|kept| have_same_contents(&outside, kept).unwrap_or(false)) {
            Some(kept) => current = Some(kept.clone()),
            None => {
                // Another one may be about to replace it, so it's added to them now. That can take
                // a while, which startup shouldn't
                backgrounds.push(outside.clone());
                std::thread::spawn(move || keep(outside, &folder));
            },
        }
    }
    if let Some(picked) = pick(backgrounds, current.as_deref()) {
        InterfaceConfig::get_mut(cx).background_image = Some(picked.to_string_lossy().into_owned());
        use_its_theme(cx);
    }
}

/// Finds the launcher's background again if it was in the folder and has since been given a theme,
/// or if the folder itself has moved. The theme it brings still has to be applied.
pub(crate) fn find_again(cx: &mut App) {
    let folder = cx.global::<FrontendDirectories>().background_folder.clone();
    let found = InterfaceConfig::get(cx).background_image.as_ref().map(Path::new).and_then(|path| {
        let was_kept = path.parent()?.file_name() == folder.file_name();
        if !was_kept || path.exists() {
            return None;
        }
        find_renamed(path, in_folder(&folder, |theme| LauncherThemes::find(theme, cx).is_some()))
    });
    if let Some(found) = found {
        InterfaceConfig::get_mut(cx).background_image = Some(found.to_string_lossy().into_owned());
    }
    use_its_theme(cx);
}

/// The one of `backgrounds` that has the same name as `path`, going by the theme too if several do.
fn find_renamed(path: &Path, backgrounds: Vec<PathBuf>) -> Option<PathBuf> {
    let name = Name::of(path)?;
    let mut matching: Vec<_> = backgrounds
        .into_iter()
        .filter_map(|background| Some((Name::of(&background)?, background)))
        .filter(|(other, _)| other.stem == name.stem && other.extension == name.extension)
        .collect();
    matching.sort_by_key(|(other, _)| other.theme != name.theme);
    matching.into_iter().next().map(|(_, background)| background)
}

fn use_its_theme(cx: &mut App) {
    let wanted = InterfaceConfig::get(cx)
        .background_image
        .as_ref()
        .and_then(|path| Name::of(Path::new(path))?.theme);
    let theme = wanted.and_then(|wanted| {
        let theme = LauncherThemes::find(&wanted, cx);
        if theme.is_none() {
            log::warn!("There's no theme like {wanted}, which the background asks for");
        }
        theme
    });
    if InterfaceConfig::get(cx).background_theme != theme {
        InterfaceConfig::get_mut(cx).background_theme = theme;
    }
}

/// Copies the background into `folder`, and returns where to find it from now on. If that isn't
/// possible it's used from where it is.
pub(crate) fn keep(path: PathBuf, folder: &Path) -> PathBuf {
    copy_into(&path, folder).unwrap_or_else(|error| {
        log::warn!("Couldn't copy {} to the backgrounds folder: {error}", path.display());
        path
    })
}

fn copy_into(path: &Path, folder: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let is_inside = path.parent().is_some_and(|parent| match (parent.canonicalize(), folder.canonicalize()) {
        (Ok(parent), Ok(folder)) => parent == folder,
        _ => false,
    });
    if is_inside {
        return Ok(path.to_path_buf());
    }
    // It may have been given a theme since it was first chosen
    for kept in in_folder(folder, |_| true) {
        if have_same_contents(path, &kept)? {
            return Ok(kept);
        }
    }

    let file_name = path.file_name().unwrap_or_default().to_string_lossy();
    let stem = Name::of(path).map_or(file_name.len(), |name| name.stem.len());
    let (stem, extension) = file_name.split_at(stem);
    let target = (1..)
        .map(|number| match number {
            1 => folder.join(&*file_name),
            _ => folder.join(format!("{stem} ({number}){extension}")),
        })
        .find(|target| !target.exists())
        .expect("there's always a higher number");

    // Hidden until it's complete, so that half a file is never picked
    let partial =
        target.with_file_name(format!(".{}.copying", target.file_name().unwrap_or_default().to_string_lossy()));
    fs::copy(path, &partial).and_then(|_| fs::rename(&partial, &target)).inspect_err(|_| {
        _ = fs::remove_file(&partial);
    })?;
    Ok(target)
}

fn have_same_contents(one: &Path, other: &Path) -> io::Result<bool> {
    let (one, other) = (File::open(one)?, File::open(other)?);
    if one.metadata()?.len() != other.metadata()?.len() {
        return Ok(false);
    }
    let (mut one, mut other) = (BufReader::new(one), BufReader::new(other));
    loop {
        let (a, b) = (one.fill_buf()?, other.fill_buf()?);
        let length = a.len().min(b.len());
        if length == 0 {
            return Ok(a.len() == b.len());
        }
        if a[..length] != b[..length] {
            return Ok(false);
        }
        one.consume(length);
        other.consume(length);
    }
}

/// Every image and video in the folder. Something after the extension has to be a theme, or it's
/// more likely a download that hasn't finished.
fn in_folder(folder: &Path, is_theme: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    // It isn't there until the first background is chosen
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let is_hidden = |path: &Path| path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b"."));
    entries
        .map(|entry| entry.path())
        .filter(|path| {
            !is_hidden(path)
                && Name::of(path).is_some_and(|name| name.theme.is_none_or(|theme| is_theme(&theme)))
                && path.is_file()
        })
        .collect()
}

/// Any of them but the current one, unless it's the only one.
fn pick(mut backgrounds: Vec<PathBuf>, current: Option<&Path>) -> Option<PathBuf> {
    if backgrounds.len() > 1 {
        backgrounds.retain(|background| Some(background.as_path()) != current);
    }
    backgrounds.choose(&mut rand::thread_rng()).cloned()
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use super::{DEFAULTS, Name, copy_into, extension, find_renamed, in_folder, is_animation, is_video, pick};

    struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("pandora-backgrounds-{name}-{}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn chosen_backgrounds_are_kept_once() {
        let test = TestFolder::new("keep");
        let folder = test.0.join("backgrounds");
        let chosen = test.0.join("sunset.png");
        fs::write(&chosen, "one").unwrap();

        let kept = copy_into(&chosen, &folder).unwrap();
        assert_eq!(kept, folder.join("sunset.png"));
        assert_eq!(fs::read(&kept).unwrap(), b"one");
        // Choosing it again, from either place, doesn't add another
        assert_eq!(copy_into(&chosen, &folder).unwrap(), kept);
        assert_eq!(copy_into(&kept, &folder).unwrap(), kept);

        // Another picture by the same name doesn't replace the first
        fs::write(&chosen, "two").unwrap();
        assert_eq!(copy_into(&chosen, &folder).unwrap(), folder.join("sunset (2).png"));
        assert_eq!(copy_into(&chosen, &folder).unwrap(), folder.join("sunset (2).png"));
        assert_eq!(fs::read(&kept).unwrap(), b"one");
        assert_eq!(in_folder(&folder, |_| false).len(), 2);

        // Nor does choosing it once more after it was given a theme
        let themed = folder.join("sunset (2).png.arcade");
        fs::rename(folder.join("sunset (2).png"), &themed).unwrap();
        assert_eq!(copy_into(&chosen, &folder).unwrap(), themed);

        // The theme stays at the end when the name is taken
        let chosen = test.0.join("sunset (2).png.arcade");
        fs::write(&chosen, "three").unwrap();
        assert_eq!(copy_into(&chosen, &folder).unwrap(), folder.join("sunset (2) (2).png.arcade"));

        assert!(copy_into(&test.0.join("missing.gif"), &folder).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);
    }

    #[test]
    fn only_images_and_videos_are_picked() {
        let test = TestFolder::new("list");
        for name in [
            "a.png",
            "b.GIF",
            "c.mp4.arcade",
            "d.txt",
            "e.mp4.part",
            "f",
            ".g.png.copying",
            ".h.png",
        ] {
            fs::write(test.0.join(name), "").unwrap();
        }
        fs::create_dir(test.0.join("folder.png")).unwrap();
        let mut found = in_folder(&test.0, |theme| theme == "arcade");
        found.sort();
        assert_eq!(found, ["a.png", "b.GIF", "c.mp4.arcade"].map(|name| test.0.join(name)));
        assert!(in_folder(&test.0.join("missing"), |_| true).is_empty());
    }

    #[test]
    fn default_backgrounds_are_usable() {
        let mut themes = Vec::new();
        for (name, contents) in DEFAULTS {
            let name = Name::of(Path::new(name)).unwrap();
            assert_eq!(name.extension, "mp4");
            assert_eq!(&contents[4..8], b"ftyp");
            themes.push(name.theme.unwrap());
        }
        assert_eq!(themes, ["arcade", "phosphor", "solar"]);
    }

    #[test]
    fn names_can_end_in_a_theme() {
        let name = |name: &str| Name::of(Path::new(name)).map(|name| (name.stem, name.extension, name.theme));
        let parts = |stem: &str, extension: &str, theme: Option<&str>| {
            Some((stem.to_string(), extension.to_string(), theme.map(str::to_string)))
        };
        assert_eq!(name("/tmp/sunset.gif"), parts("sunset", "gif", None));
        assert_eq!(name("/tmp/sunset.GIF.arcade"), parts("sunset", "gif", Some("arcade")));
        assert_eq!(name("v1.2.mp4.Solar Flare"), parts("v1.2", "mp4", Some("Solar Flare")));
        assert_eq!(name("a.png.theme 2.1"), parts("a", "png", Some("theme 2.1")));
        assert_eq!(name("a.png.jpg"), parts("a.png", "jpg", None));
        assert_eq!(name("a.png."), parts("a", "png", None));
        assert_eq!(name("notes.txt"), None);
        assert_eq!(name("png"), None);

        assert!(is_video(Path::new("/tmp/Loop.MP4")));
        assert!(is_video(Path::new("/tmp/loop.mp4.arcade")));
        assert!(!is_video(Path::new("/tmp/loop.gif.mp")));
        assert!(!is_video(Path::new("/tmp/mp4")));
        assert!(is_animation(Path::new("/tmp/loop.mp4")) && is_animation(Path::new("/tmp/Loop.GIF.arcade")));
        assert!(!is_animation(Path::new("/tmp/loop.webp")) && !is_animation(Path::new("/tmp/gif")));
        assert_eq!(extension(Path::new("a.PNG.arcade")).as_deref(), Some("png"));
    }

    #[test]
    fn a_background_is_found_after_its_theme_changed() {
        let backgrounds = || ["b.gif", "a.gif.arcade", "a.png", "a.gif.solar"].map(PathBuf::from).to_vec();
        let find = |path: &str| find_renamed(Path::new(path), backgrounds());
        assert_eq!(find("/old/backgrounds/a.gif"), Some("a.gif.arcade".into()));
        assert_eq!(find("/old/backgrounds/a.gif.solar"), Some("a.gif.solar".into()));
        assert_eq!(find("/old/backgrounds/b.gif.arcade"), Some("b.gif".into()));
        assert_eq!(find("/old/backgrounds/c.gif"), None);
    }

    #[test]
    fn the_same_one_is_not_picked_twice_in_a_row() {
        let backgrounds = ["a.png", "b.png", "c.png"].map(PathBuf::from).to_vec();
        for _ in 0..50 {
            let picked = pick(backgrounds.clone(), Some(Path::new("b.png"))).unwrap();
            assert_ne!(picked, Path::new("b.png"));
        }
        assert_eq!(pick(vec!["a.png".into()], Some(Path::new("a.png"))), Some("a.png".into()));
        assert_eq!(pick(vec!["a.png".into()], None), Some("a.png".into()));
        assert_eq!(pick(Vec::new(), None), None);
    }
}
