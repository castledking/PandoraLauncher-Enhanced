use std::{cell::RefCell, rc::Rc};

use bridge::{handle::BackendHandle, message::MessageToBackend};
use gpui::*;

use crate::{
    FrontendDirectories,
    component::path_label::PathLabel,
    settings::{SettingGroup, SettingItem, SettingItemWidget, SettingPage},
};

pub(super) fn create_page(window: &mut Window, cx: &mut App) -> SettingPage {
    SettingPage::new(
        t::settings::files,
        vec![SettingGroup::new(
            None,
            [SettingItem {
                title: t::settings::files::root_folder,
                description: t::settings::files::root_folder_desc,
                always_described: true,
                widget: create_root_folder_widget(window, cx),
                ..Default::default()
            }],
        )],
    )
}

fn create_root_folder_widget(_window: &mut Window, cx: &mut App) -> SettingItemWidget {
    let root_path = FrontendDirectories::global(cx).canonical_root_folder.clone();
    let path_label = RefCell::new(PathLabel::new(root_path.clone(), true));

    SettingItemWidget::Any(Rc::new(move |_, cx| {
        let mut path_label = path_label.borrow_mut();

        let root_path = FrontendDirectories::global(cx).canonical_root_folder.clone();
        if root_path != path_label.path() {
            *path_label = PathLabel::new(root_path.clone(), true);
        }

        path_label
            .button("root-folder")
            .on_click(cx.listener(|root, _, window, cx| select_root_folder(root.backend_handle.clone(), window, cx)))
            .into_any_element()
    }))
}

/// Has the user pick another folder to keep everything in, and moves it all there.
pub(super) fn select_root_folder(backend_handle: BackendHandle, window: &mut Window, cx: &mut App) {
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Select Root Folder".into()),
    });

    window
        .spawn(cx, async move |_| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let Some(path) = path.first() else {
                return;
            };
            backend_handle.send(MessageToBackend::SetLauncherRootFolder(path.clone()));
        })
        .detach();
}
