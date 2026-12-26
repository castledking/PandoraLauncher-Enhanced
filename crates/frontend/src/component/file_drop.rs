//! The hint shown while files from outside the launcher are dragged over it, and revealing
//! dropped content once it lands in its folder.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use bridge::instance::{ContentFolder, InstanceID};
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Icon, v_flex};

use crate::{
    entity::DataEntities,
    icon::PandoraIcon,
    modals::drop_install::{self, DropRequest},
};

/// A pending request to highlight and scroll to newly dropped content once its tab loads it.
#[derive(Clone, Debug)]
pub struct PendingContentReveal {
    pub instance: InstanceID,
    pub folder: ContentFolder,
    pub filenames: Arc<[Arc<str>]>,
    pub created_at: Instant,
}

#[derive(Default)]
struct PendingContentRevealSlot(Option<PendingContentReveal>);

impl Global for PendingContentRevealSlot {}

const REVEAL_TIMEOUT: Duration = Duration::from_secs(10);

pub fn set_pending_reveal(instance: InstanceID, folder: ContentFolder, filenames: Arc<[Arc<str>]>, cx: &mut App) {
    cx.set_global(PendingContentRevealSlot(Some(PendingContentReveal {
        instance,
        folder,
        filenames,
        created_at: Instant::now(),
    })));
}

pub fn pending_reveal_for_instance(instance: InstanceID, cx: &App) -> Option<PendingContentReveal> {
    let reveal = cx.try_global::<PendingContentRevealSlot>()?.0.as_ref()?;
    if reveal.instance == instance && reveal.created_at.elapsed() < REVEAL_TIMEOUT {
        Some(reveal.clone())
    } else {
        None
    }
}

pub fn clear_pending_reveal(cx: &mut App) {
    if cx.try_global::<PendingContentRevealSlot>().is_some_and(|slot| slot.0.is_some()) {
        cx.set_global(PendingContentRevealSlot(None));
    }
}

/// Whether the files being dragged are over something that takes them itself, such as an instance's
/// or server's content. It shows its own hint, so the main window keeps its own out of the way. Set
/// as the drag moves.
#[derive(Default)]
pub struct FileDragOverContent(pub bool);

impl Global for FileDragOverContent {}

pub fn is_over_content(cx: &App) -> bool {
    cx.try_global::<FileDragOverContent>().is_some_and(|over| over.0)
}

pub fn set_over_content(over: bool, window: &mut Window, cx: &mut App) {
    if is_over_content(cx) != over {
        cx.set_global(FileDragOverContent(over));
        window.refresh();
    }
}

/// Whether a file is a picture, going by its name.
fn is_picture(path: &Path) -> bool {
    let Some(extension) = path.extension() else {
        // Like the skins in the game's own files, unlike anything that could be installed
        return path.is_file();
    };
    ["png", "apng", "gif", "webp", "jpg", "jpeg", "bmp"]
        .iter()
        .any(|kind| extension.eq_ignore_ascii_case(kind))
}

fn has_picture(paths: &ExternalPaths) -> bool {
    paths.paths().iter().any(|path| is_picture(path))
}

/// Has a page take the files dropped on it when there are pictures among them. Any others are
/// installed, just as if they were dropped elsewhere in the main window: GPUI drops what a page
/// turns down with `can_drop`, instead of leaving it to the window.
pub fn take_pictures<E: InteractiveElement>(
    page: E,
    data: &DataEntities,
    take: impl Fn(&[PathBuf], &mut Window, &mut App) + 'static,
) -> E {
    let data = data.clone();
    page.on_drag_move(|event: &DragMoveEvent<ExternalPaths>, window, cx| {
        let over = event.bounds.contains(&event.event.position) && has_picture(event.drag(cx));
        set_over_content(over, window, cx);
    })
    .on_drop(move |files: &ExternalPaths, window, cx| {
        set_over_content(false, window, cx);
        if has_picture(files) {
            take(files.paths(), window, cx);
        } else {
            let request = DropRequest {
                files: files.paths().to_vec(),
                target: None,
                fallback_folder: None,
            };
            drop_install::handle_drop(request, &data, window, cx);
        }
    })
}

/// The hint for a page that takes pictures, while there are some over it.
pub fn picture_hint(text: &'static str, cx: &App) -> Option<impl IntoElement> {
    (cx.has_active_drag() && is_over_content(cx)).then(|| drop_overlay("picture-drop", text.into(), cx))
}

/// Laid over a drop target: an upload icon and what dropping there will do.
pub fn drop_overlay(id: &'static str, text: SharedString, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .id(id)
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme.radius)
        .border_2()
        .border_color(theme.primary)
        .bg(theme.background.opacity(0.88))
        .child(
            v_flex()
                .items_center()
                .gap_3()
                .px_6()
                .child(Icon::new(PandoraIcon::Upload).size_12().text_color(theme.primary))
                .child(div().text_xl().text_center().child(text)),
        )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::is_picture;

    #[test]
    fn mods_are_installed() {
        for picture in ["skin.png", "Cape.PNG", "dir/animated.gif"] {
            assert!(is_picture(Path::new(picture)), "{picture}");
        }
        for other in ["sodium.jar", "pack.zip", "folder", ".png", "skin.png.disabled"] {
            assert!(!is_picture(Path::new(other)), "{other}");
        }
    }
}
