//! What helps once something is wrong with the launcher.

use std::{path::Path, rc::Rc, sync::Arc};

use bridge::{message::MessageToBackend, storage::format_size};
use gpui::{prelude::*, *};
use gpui_component::{WindowExt, button::Button, h_flex, notification::Notification};

use crate::{
    FrontendDirectories,
    icon::PandoraIcon,
    settings::{SettingGroup, SettingItem, SettingItemWidget, SettingsRoot},
};

pub(super) fn groups() -> Vec<SettingGroup> {
    use t::settings::troubleshooting;

    vec![SettingGroup::new(
        None,
        [
            SettingItem {
                title: troubleshooting::cache,
                description: troubleshooting::cache_desc,
                widget: SettingItemWidget::Any(Rc::new(|_, cx| {
                    Button::new("clear-cache")
                        .icon(PandoraIcon::Trash2)
                        .label(troubleshooting::clear_cache())
                        .on_click(cx.listener(clear_cache))
                        .into_any_element()
                })),
                ..Default::default()
            },
            SettingItem {
                title: troubleshooting::backups,
                description: troubleshooting::backups_desc,
                widget: SettingItemWidget::Any(Rc::new(|_, cx| {
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("back-up-now")
                                .icon(PandoraIcon::Archive)
                                .label(troubleshooting::back_up())
                                .on_click(cx.listener(back_up)),
                        )
                        .child(
                            Button::new("open-backups")
                                .icon(PandoraIcon::FolderOpen)
                                .label(troubleshooting::open_backups())
                                .on_click(|_, window, cx| {
                                    let folder = FrontendDirectories::global(cx).root_folder.join("backups");
                                    // Only there from the first backup on, and it can be opened before that
                                    _ = std::fs::create_dir_all(&folder);
                                    crate::open_folder(&folder, window, cx);
                                }),
                        )
                        .into_any_element()
                })),
                ..Default::default()
            },
            SettingItem {
                title: troubleshooting::debug_info,
                description: troubleshooting::debug_info_desc,
                widget: SettingItemWidget::Any(Rc::new(|_, cx| {
                    Button::new("export-debug-info")
                        .icon(PandoraIcon::Upload)
                        .label(troubleshooting::export_debug_info())
                        .on_click(cx.listener(export_debug_info))
                        .into_any_element()
                })),
                ..Default::default()
            },
        ],
    )]
}

/// Shows what the backend answers with once it's done, unless it's shutting down.
fn notify_when_done<T: 'static>(
    answer: tokio::sync::oneshot::Receiver<T>,
    notification: impl FnOnce(T) -> Notification + 'static,
    window: &mut Window,
    cx: &mut Context<SettingsRoot>,
) {
    cx.spawn_in(window, async move |_, cx| {
        if let Ok(answer) = answer.await {
            _ = cx.update(|window, cx| window.push_notification(notification(answer), cx));
        }
    })
    .detach();
}

fn clear_cache(root: &mut SettingsRoot, _: &ClickEvent, window: &mut Window, cx: &mut Context<SettingsRoot>) {
    let (channel, freed) = tokio::sync::oneshot::channel();
    root.backend_handle.send(MessageToBackend::ClearCache { channel });
    notify_when_done(
        freed,
        |bytes| Notification::success(t::settings::troubleshooting::cache_cleared(&format_size(bytes))),
        window,
        cx,
    );
}

fn back_up(root: &mut SettingsRoot, _: &ClickEvent, window: &mut Window, cx: &mut Context<SettingsRoot>) {
    let (channel, backup) = tokio::sync::oneshot::channel::<Result<Arc<Path>, Arc<str>>>();
    root.backend_handle.send(MessageToBackend::BackUpAppData { channel: Some(channel) });
    notify_when_done(
        backup,
        |backup| match backup {
            Ok(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                Notification::success(t::settings::troubleshooting::backed_up(&name))
            },
            Err(error) => Notification::error(t::settings::troubleshooting::backup_failed(&error)).autohide(false),
        },
        window,
        cx,
    );
}

fn export_debug_info(root: &mut SettingsRoot, _: &ClickEvent, window: &mut Window, cx: &mut Context<SettingsRoot>) {
    let user_dirs = directories::UserDirs::new();
    let folder = user_dirs
        .as_ref()
        .and_then(|dirs| dirs.download_dir().or(dirs.desktop_dir()))
        .unwrap_or(Path::new("."));
    let picked = cx.prompt_for_new_path(folder, Some("pandora-debug-info.zip"));
    let backend_handle = root.backend_handle.clone();

    cx.spawn_in(window, async move |_, cx| {
        let Ok(Ok(Some(output))) = picked.await else {
            return;
        };
        let (channel, exported) = tokio::sync::oneshot::channel::<Result<(), Arc<str>>>();
        backend_handle.send(MessageToBackend::ExportDebugInfo {
            output: output.clone(),
            channel,
        });
        let Ok(exported) = exported.await else {
            return;
        };
        let notification = match exported {
            Ok(()) => {
                Notification::success(t::settings::troubleshooting::debug_info_exported(&output.to_string_lossy()))
            },
            Err(error) => Notification::error(t::settings::troubleshooting::debug_info_failed(&error)).autohide(false),
        };
        _ = cx.update(|window, cx| window.push_notification(notification, cx));
    })
    .detach();
}
