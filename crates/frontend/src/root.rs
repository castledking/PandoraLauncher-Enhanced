use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

use parking_lot::Mutex;

use bridge::{
    handle::BackendHandle,
    install::ContentInstall,
    instance::{ContentFolder, InstanceContentID, InstanceID, InstanceStatus},
    message::{GameOutputMsg, MessageToBackend, QuickPlayLaunch},
    modal_action::ModalAction,
};
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Root, Theme, WindowExt, scroll::ScrollableElement, v_flex};
use rustc_hash::FxHashSet;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::{
    Backwards, CloseWindow, Forwards, OpenSettings, clear_game_output_window,
    component::{
        background_media::{BackgroundSlot, background_media},
        file_drop::set_pending_reveal,
        glass::behind_glass,
    },
    entity::{DataEntities, instance::InstanceEntries},
    game_output::{GameOutput, GameOutputRoot, GameOutputTarget},
    get_game_output_window,
    interface_config::{InterfaceConfig, LiveGameOutputDisplay},
    modals,
    pages::instance::instance_page::InstanceSubpageType,
    set_game_output_window,
    ui::{LauncherUI, PageType},
};

pub struct LauncherRootGlobal {
    pub root: Entity<LauncherRoot>,
}

impl Global for LauncherRootGlobal {}

/// Whether the instance `id` is running, or launching or stopping. Not for use while drawing,
/// which happens while the launcher root is being updated.
pub fn is_instance_running(id: InstanceID, cx: &App) -> bool {
    let Some(global) = cx.try_global::<LauncherRootGlobal>() else {
        return false;
    };
    let instances = global.root.read(cx).data.instances.read(cx);
    instances
        .entries
        .get(&id)
        .is_some_and(|entry| entry.read(cx).status != InstanceStatus::NotRunning)
}

pub struct LauncherRoot {
    pub ui: Entity<LauncherUI>,
    data: DataEntities,
    focus_handle: FocusHandle,
}

impl LauncherRoot {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let launcher_ui = cx.new(|cx| LauncherUI::new(data, window, cx));

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        Self {
            ui: launcher_ui,
            data: data.clone(),
            focus_handle,
        }
    }
}

static RENDER_CUSTOM_TITLEBAR: AtomicBool = AtomicBool::new(true);

pub(crate) fn should_render_custom_titlebar() -> bool {
    RENDER_CUSTOM_TITLEBAR.load(std::sync::atomic::Ordering::Relaxed)
}

pub(crate) fn set_should_render_custom_titlebar(value: bool) {
    RENDER_CUSTOM_TITLEBAR.store(value, std::sync::atomic::Ordering::Relaxed);
}

impl Render for LauncherRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(message) = &*self.data.panic_messages.deadlock_message.read() {
            let purple = Hsla {
                h: 0.8333333333,
                s: 1.,
                l: 0.25,
                a: 1.,
            };
            return v_flex()
                .size_full()
                .text_color(gpui::white())
                .bg(purple)
                .child(message.clone())
                .overflow_y_scrollbar()
                .into_any_element();
        }
        if let Some(message) = &*self.data.panic_messages.panic_message.read() {
            return v_flex()
                .size_full()
                .text_color(gpui::white())
                .bg(gpui::blue())
                .child(message.clone())
                .overflow_y_scrollbar()
                .into_any_element();
        }
        if self.data.backend_handle.is_closed() {
            return v_flex()
                .size_full()
                .text_color(gpui::white())
                .bg(gpui::red())
                .child(t::system::backend_shutdown())
                .into_any_element();
        }

        Theme::global_mut(cx).sheet.margin_top = Pixels::ZERO;
        Theme::global_mut(cx).notification.placement = Anchor::BottomRight;

        let sheet_layer = Root::render_sheet_layer(window, cx);
        let dialog_layer = Root::render_dialog_layer(window, cx);
        let notification_layer = Root::render_notification_layer(window, cx);

        let config = InterfaceConfig::get(cx);
        let content = v_flex()
            .size_full()
            .child(self.ui.clone())
            .children(sheet_layer)
            .children(dialog_layer)
            .children(notification_layer)
            .track_focus(&self.focus_handle)
            .on_action(|_: &CloseWindow, window, _| {
                window.remove_window();
            })
            .on_action({
                let data = self.data.clone();
                move |_: &OpenSettings, window, cx| {
                    crate::settings::open_settings_window(window, &data, cx);
                }
            })
            .on_action({
                let ui = self.ui.clone();
                move |_: &Backwards, window, cx| {
                    ui.update(cx, |ui, cx| {
                        ui.nav_backwards(window, cx);
                    });
                }
            })
            .on_action({
                let ui = self.ui.clone();
                move |_: &Forwards, window, cx| {
                    ui.update(cx, |ui, cx| {
                        ui.nav_forwards(window, cx);
                    });
                }
            })
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), {
                let ui = self.ui.clone();
                move |_, window, cx| {
                    ui.update(cx, |ui, cx| {
                        ui.nav_backwards(window, cx);
                    });
                }
            })
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Forward), {
                let ui = self.ui.clone();
                move |_, window, cx| {
                    ui.update(cx, |ui, cx| {
                        ui.nav_forwards(window, cx);
                    });
                }
            })
            .into_any_element();

        let opacity = config.background_opacity as f32 / 100.0;
        let background_image = config.background_image.clone();
        if let Some(background) =
            background_media(BackgroundSlot::Launcher, background_image.as_deref().map(Path::new), cx)
        {
            v_flex()
                .relative()
                .size_full()
                .child(background)
                .child(behind_glass())
                .child(
                    v_flex()
                        .size_full()
                        .absolute()
                        .bg(cx.theme().background.opacity(1.0 - opacity))
                        .child(content),
                )
                .into_any_element()
        } else {
            content
        }
    }
}

pub fn start_new_account_login(backend_handle: &BackendHandle, window: &mut Window, cx: &mut App) {
    let modal_action = ModalAction::default();

    backend_handle.send(MessageToBackend::AddNewAccount {
        modal_action: modal_action.clone(),
    });

    let title = t::account::add::title();
    modals::generic::show_modal(window, cx, title.into(), t::account::add::error().into(), modal_action);
}

/// The game output window opens where it was left last time, so a crash log that needed
/// widening to read doesn't go back to being unreadable the next launch.
fn game_output_window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        app_id: Some(crate::window_app_id().into()),
        window_min_size: Some(size(px(360.0), px(240.0))),
        titlebar: Some(TitlebarOptions {
            title: Some(t::system::game_output().into()),
            ..Default::default()
        }),
        window_decorations: Some(WindowDecorations::Server),
        window_bounds: crate::window_bounds_from_config(&InterfaceConfig::get(cx).game_output_window_bounds),
        ..Default::default()
    }
}

pub fn start_instance(
    id: InstanceID,
    name: SharedString,
    quick_play: Option<QuickPlayLaunch>,
    data: &DataEntities,
    window: &mut Window,
    cx: &mut App,
) {
    let modal_action = ModalAction::default();

    // Remove any stale live game outputs
    if let Some(instance_entry) = data.instances.read(cx).entries.get(&id).cloned() {
        instance_entry.update(cx, |entry, _| {
            entry.live_game_output = None;
        });
    };

    let (sender, receiver) = tokio::sync::oneshot::channel();

    let live_game_output_display = InterfaceConfig::get(cx).live_game_output_display;
    let live_game_output = if live_game_output_display == LiveGameOutputDisplay::Hidden {
        None
    } else {
        Some(sender)
    };

    data.backend_handle.send(MessageToBackend::StartInstance {
        id,
        quick_play,
        live_game_output,
        modal_action: modal_action.clone(),
    });

    let title: SharedString = t::instance::start::title(&name).into();
    modals::generic::show_modal(window, cx, title, t::instance::start::error().into(), modal_action);

    let window_handle = window.window_handle();
    let separate_window_options = game_output_window_options(cx);
    let reuse_game_output_window = InterfaceConfig::get(cx).reuse_game_output_window;

    // Resolved up front since the entry is what the output window acts on, and the app
    // is only reachable for it before the spawn
    let target = data.instances.read(cx).entries.get(&id).map(|instance| GameOutputTarget {
        instance: Some(instance.clone()),
        backend_handle: data.backend_handle.clone(),
    });

    let data = data.clone();
    cx.spawn(async move |cx| {
        let Ok(receiver) = receiver.await else {
            return;
        };

        match live_game_output_display {
            LiveGameOutputDisplay::Hidden => {},
            LiveGameOutputDisplay::SeparateWindow => {
                let receiver = if reuse_game_output_window {
                    attach_to_game_output_window(receiver, target.clone(), cx)
                } else {
                    Some(receiver)
                };
                if let Some(receiver) = receiver {
                    open_game_output_window(separate_window_options, receiver, target, cx);
                }
            },
            LiveGameOutputDisplay::TabOnInstancePage => {
                _ = cx.update_window(window_handle, |_, window, cx| {
                    let game_output = cx.new(|cx| GameOutput::new(receiver, cx));
                    let game_output_root =
                        cx.new(|cx| GameOutputRoot::new(game_output.clone(), target.clone(), window, cx));

                    let Some(instance_entry) = data.instances.read(cx).entries.get(&id).cloned() else {
                        return;
                    };

                    instance_entry.update(cx, |entry, _| {
                        entry.live_game_output = Some(game_output_root);
                    });

                    let config = InterfaceConfig::get(cx);
                    if matches!(config.main_page, PageType::InstancePage { .. })
                        && config.instance_subpage != InstanceSubpageType::LiveGameOutput
                    {
                        InterfaceConfig::get_mut(cx).instance_subpage = InstanceSubpageType::LiveGameOutput;
                    }
                });
            },
        }
    })
    .detach();
}

/// Hands a run's output to the game output window kept around for reuse, appending it to
/// what that window already shows. Gives the receiver back when there's no such window left
/// to take it, so the caller can open one instead.
fn attach_to_game_output_window(
    receiver: UnboundedReceiver<GameOutputMsg>,
    target: Option<GameOutputTarget>,
    cx: &mut AsyncApp,
) -> Option<UnboundedReceiver<GameOutputMsg>> {
    let Some(handle) = get_game_output_window() else {
        return Some(receiver);
    };

    let mut receiver = Some(receiver);
    let attached = cx.update_window(handle, |root, window, cx| {
        let Some(game_output_root) = root
            .downcast::<Root>()
            .ok()
            .and_then(|root| root.read(cx).view().clone().downcast::<GameOutputRoot>().ok())
        else {
            return false;
        };
        let Some(receiver) = receiver.take() else {
            return false;
        };
        game_output_root.update(cx, |game_output_root, cx| game_output_root.attach(receiver, target, cx));
        window.activate_window();
        true
    });

    if attached.unwrap_or(false) {
        None
    } else {
        clear_game_output_window();
        receiver
    }
}

fn open_game_output_window(
    options: WindowOptions,
    receiver: UnboundedReceiver<GameOutputMsg>,
    target: Option<GameOutputTarget>,
    cx: &mut AsyncApp,
) {
    let opened = cx.open_window(options, |window, cx| {
        let game_output = cx.new(|cx| GameOutput::new(receiver, cx));
        let game_output_root = cx.new(|cx| {
            crate::observe_game_output_window_bounds(window, cx);
            GameOutputRoot::new(game_output.clone(), target, window, cx)
        });
        window.activate_window();
        cx.new(|cx| Root::new(game_output_root, window, cx))
    });

    // Kept regardless of the setting, so turning it on applies to the window already open
    if let Ok(handle) = opened {
        set_game_output_window(handle.into());
    }
}

pub fn start_install(
    content_install: ContentInstall,
    backend_handle: &BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let modal_action = ModalAction::default();

    backend_handle.send(MessageToBackend::InstallContent {
        content: content_install.clone(),
        modal_action: modal_action.clone(),
    });

    modals::generic::show_notification(window, cx, t::instance::content::install::error().into(), modal_action);
}

pub fn change_mod_version(
    content_install: ContentInstall,
    hash: u64,
    updating: &Arc<Mutex<FxHashSet<u64>>>,
    backend_handle: &BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let modal_action = ModalAction::default();

    updating.lock().insert(hash);
    modal_action.add_finish_effect({
        let updating = updating.clone();
        move || {
            updating.lock().remove(&hash);
        }
    });

    backend_handle.send(MessageToBackend::InstallContent {
        content: content_install.clone(),
        modal_action: modal_action.clone(),
    });

    modals::generic::show_notification(window, cx, t::instance::content::install::error().into(), modal_action);
}

pub fn start_update_check(instance: InstanceID, backend_handle: &BackendHandle, window: &mut Window, cx: &mut App) {
    let modal_action = ModalAction::default();

    backend_handle.send(MessageToBackend::UpdateCheck {
        instance,
        modal_action: modal_action.clone(),
    });

    let title: SharedString = t::instance::content::update::check::title().into();
    modals::generic::show_modal(window, cx, title, t::instance::content::update::check::error().into(), modal_action);
}

pub fn update_mods(
    instance: InstanceID,
    mods: impl IntoIterator<Item = (InstanceContentID, u64)>,
    updating: &Arc<Mutex<FxHashSet<u64>>>,
    backend_handle: &BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let mods: Vec<(InstanceContentID, u64)> = mods.into_iter().collect();
    if mods.is_empty() {
        return;
    }

    let modal_action = ModalAction::default();
    let filename_hashes: Vec<u64> = mods.iter().map(|(_, filename_hash)| *filename_hash).collect();
    let content_ids: Vec<InstanceContentID> = mods.into_iter().map(|(content_id, _)| content_id).collect();

    {
        let mut updating = updating.lock();
        for filename_hash in &filename_hashes {
            updating.insert(*filename_hash);
        }
    }
    modal_action.add_finish_effect({
        let updating = updating.clone();
        move || {
            let mut updating = updating.lock();
            for filename_hash in filename_hashes {
                updating.remove(&filename_hash);
            }
        }
    });

    backend_handle.send(MessageToBackend::UpdateContent {
        instance,
        content_ids,
        modal_action: modal_action.clone(),
    });

    modals::generic::show_notification(
        window,
        cx,
        t::instance::content::update::download::error().into(),
        modal_action,
    );
}

pub fn update_single_mod(
    instance: InstanceID,
    mod_id: InstanceContentID,
    filename_hash: u64,
    updating: &Arc<Mutex<FxHashSet<u64>>>,
    backend_handle: &BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    update_mods(instance, [(mod_id, filename_hash)], updating, backend_handle, window, cx);
}

pub fn upload_log_file(path: Arc<Path>, backend_handle: &BackendHandle, window: &mut Window, cx: &mut App) {
    let modal_action = ModalAction::default();

    backend_handle.send(MessageToBackend::UploadLogFile {
        path,
        modal_action: modal_action.clone(),
    });

    let title: SharedString = t::instance::logs::upload::title().into();
    modals::generic::show_modal(window, cx, title, t::instance::logs::upload::error().into(), modal_action);
}

/// The page of an instance or server that has its content in `folder`, along with the page that leads
/// there. Once it's open, it scrolls to the files with these names and highlights them.
pub fn installed_content_page(
    instances: &Entity<InstanceEntries>,
    id: InstanceID,
    folder: ContentFolder,
    filenames: Arc<[Arc<str>]>,
    cx: &mut App,
) -> Option<(PageType, PageType)> {
    let entry = instances.read(cx).entries.get(&id)?.read(cx);
    let (name, is_server) = (entry.name.clone(), entry.configuration.server.is_some());
    set_pending_reveal(id, folder, filenames, cx);
    if is_server {
        return Some((PageType::ServerPage { name }, PageType::Servers));
    }

    InterfaceConfig::get_mut(cx).instance_subpage = match folder {
        ContentFolder::Mods | ContentFolder::Plugins => InstanceSubpageType::Mods,
        ContentFolder::ResourcePacks => InstanceSubpageType::ResourcePacks,
        ContentFolder::Shaders => InstanceSubpageType::Shaders,
        ContentFolder::Datapacks => InstanceSubpageType::Datapacks,
    };
    Some((PageType::InstancePage { name }, PageType::Instances))
}

/// Whether this is the window with the launcher's pages, rather than one beside it.
pub fn is_main_window(window: &Window, cx: &App) -> bool {
    let root = window.root::<Root>().flatten();
    root.is_some_and(|root| root.read(cx).view().clone().downcast::<LauncherRoot>().is_ok())
}

/// Shows `page` in the main window and brings the window to the front, for windows beside it, such
/// as the settings, that lead to one of its pages.
pub fn show_in_main_window(page: PageType, breadcrumbs: &[PageType], cx: &mut App) {
    let main_window = cx.windows().into_iter().find_map(|window| {
        let root = window.downcast::<Root>()?;
        root.read(cx).ok()?.view().clone().downcast::<LauncherRoot>().ok()?;
        Some(root)
    });
    if let Some(main_window) = main_window {
        _ = main_window.update(cx, |_, window, cx| {
            switch_page(page, breadcrumbs, window, cx);
            // It may have been on that page already, but with something else to show there
            window.refresh();
            window.activate_window();
        });
    }
}

/// Goes to `page` from any of the launcher's windows, leaving the one this is called for if that's
/// not the main one.
pub fn open_page(page: PageType, breadcrumbs: &[PageType], window: &mut Window, cx: &mut App) {
    if is_main_window(window, cx) {
        // Deferred, as this may come from a page that's in the middle of being updated
        let breadcrumbs = breadcrumbs.to_vec();
        window.defer(cx, move |window, cx| {
            window.close_all_dialogs(cx);
            switch_page(page, &breadcrumbs, window, cx);
        });
    } else {
        show_in_main_window(page, breadcrumbs, cx);
        // Some window managers won't bring the main window forward when asked, and this one
        // would be in front of the page.
        window.remove_window();
    }
}

pub fn go_back(window: &mut Window, cx: &mut App) {
    cx.update_global::<LauncherRootGlobal, ()>(|global, cx| {
        global.root.update(cx, |launcher_root, cx| {
            launcher_root.ui.update(cx, |ui, cx| ui.go_back(window, cx));
        });
    });
}

pub fn switch_page(page: PageType, breadcrumbs: &[PageType], window: &mut Window, cx: &mut App) {
    cx.update_global::<LauncherRootGlobal, ()>(|global, cx| {
        global.root.update(cx, |launcher_root, cx| {
            launcher_root.ui.update(cx, |ui, cx| {
                ui.switch_page(page, breadcrumbs, window, cx);
            });
        });
    });
}
