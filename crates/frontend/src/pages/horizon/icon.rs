//! The icons given to Horizon's instances and servers. Horizon has a few of its own for instances
//! and none for servers, so Pandora keeps these, with pictures in the folder they're for.
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::Arc,
};

use bridge::message::EmbeddedOrRaw;
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Icon};
use serde::{Deserialize, Serialize};

use crate::interface_config::{InterfaceConfig, write_safe};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HorizonIcon {
    /// One of Pandora's.
    Embedded(Arc<str>),
    /// The name of a picture in the folder for them.
    Picture(String),
}

fn picture(home: &Path, name: &str) -> PathBuf {
    home.join(".pandora").join("icons").join(name)
}

/// The icon someone gave an instance or server, by its key.
pub fn own_icon(key: &str, home: &Path, size: Pixels, cx: &App) -> Option<AnyElement> {
    let icon = match InterfaceConfig::get(cx).horizon_icons.get(key)? {
        HorizonIcon::Embedded(path) => Icon::default().path(path.to_string()).size(size).into_any_element(),
        HorizonIcon::Picture(name) => gpui::img(picture(home, name))
            .rounded(cx.theme().radius)
            .size(size)
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
    };
    Some(icon)
}

/// Asks for an icon to give an instance or server.
pub fn select(key: String, home: PathBuf, window: &mut Window, cx: &mut App) {
    let selected = Box::new(move |icon: EmbeddedOrRaw, cx: &mut App| {
        let icon = match icon {
            EmbeddedOrRaw::Embedded(path) => HorizonIcon::Embedded(path),
            EmbeddedOrRaw::Raw(bytes) => match save_picture(&home, &bytes) {
                Ok(name) => HorizonIcon::Picture(name),
                Err(error) => {
                    log::error!("Unable to save the icon of {}: {error}", home.display());
                    return;
                },
            },
        };
        let before = InterfaceConfig::get_mut(cx).horizon_icons.insert(key.clone(), icon.clone());
        if let Some(HorizonIcon::Picture(name)) = before.filter(|before| *before != icon) {
            _ = std::fs::remove_file(picture(&home, &name));
        }
        cx.refresh_windows();
    });
    crate::modals::select_icon::open_select_icon(selected, window, cx);
}

/// Named after what's in it, as pictures are remembered by their path once they've been shown.
fn save_picture(home: &Path, bytes: &[u8]) -> std::io::Result<String> {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    let extension = match image::guess_format(bytes) {
        Ok(image::ImageFormat::Gif) => "gif",
        _ => "png",
    };
    let name = format!("{:016x}.{extension}", hasher.finish());
    let path = picture(home, &name);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    write_safe(&path, bytes)?;
    Ok(name)
}
