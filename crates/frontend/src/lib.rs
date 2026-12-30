#![deny(unused_must_use)]

use std::{
    borrow::Cow,
    path::Path,
    sync::{Arc, OnceLock, atomic::AtomicBool},
};

use bridge::{
    handle::{BackendHandle, FrontendHandle, FrontendReceiver},
    message::{MessageToBackend, MessageToFrontend},
    quit::QuitCoordinator,
};
use gpui::*;
use gpui_component::{
    Root, StyledExt, WindowExt,
    notification::{Notification, NotificationType},
};
use indexmap::IndexMap;
use parking_lot::{Mutex, RwLock};

use crate::{
    entity::{
        DataEntities, PanicMessages, account::AccountEntries, instance::InstanceEntries, metadata::FrontendMetadata,
    },
    game_output::GameOutputRoot,
    interface_config::InterfaceConfig,
    processor::Processor,
    root::{LauncherRoot, LauncherRootGlobal},
};

pub mod backgrounds;
pub mod cape;
mod cape_library;
pub mod component;
pub mod data_asset_loader;
#[cfg(test)]
mod descender_tests;
pub mod ears;
pub mod entity;
pub mod game_output;
pub mod hytale_renderer;
pub mod icon;
pub mod interface_config;
mod minecraft_capes;
pub mod modals;
pub mod pages;
pub mod pixel_font;
pub mod png_render_cache;
pub mod processor;
pub mod root;
pub mod settings;
pub mod skin_editor;
pub mod skin_renderer;
pub mod skin_thumbnail_cache;
mod themes;
pub mod ui;
pub mod workspace;

#[derive(rust_embed::RustEmbed)]
#[folder = "../../assets"]
#[include = "icons/**/*.svg"]
#[include = "images/**/*.png"]
#[include = "fonts/**/*.ttf"]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.is_empty() {
            return Ok(None);
        }

        Self::get(path)
            .map(|f| Some(f.data))
            .ok_or_else(|| anyhow::anyhow!("could not find asset at path \"{path}\""))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Self::iter().filter_map(|p| p.starts_with(path).then(|| p.into())).collect())
    }
}

actions!([Quit, CloseWindow, OpenSettings, Forwards, Backwards, Confirm]);

pub fn init_launcher_dir(cx: &mut App, launcher_dir: Arc<Path>) {
    InterfaceConfig::init(cx, launcher_dir.join("interface.json").into());

    let canonical = launcher_dir.canonicalize().map(Arc::from).unwrap_or_else(|_| launcher_dir.clone());

    let theme_folder: Arc<Path> = canonical.join("themes").into();
    let background_folder: Arc<Path> = canonical.join("backgrounds").into();
    let cape_folder: Arc<Path> = canonical.join("capes").into();
    let ears_folder: Arc<Path> = canonical.join("ears").into();

    cx.set_global(FrontendDirectories {
        root_folder: launcher_dir,
        canonical_root_folder: canonical,
        theme_folder: theme_folder.clone(),
        background_folder,
        cape_folder,
        ears_folder,
    });
    themes::LauncherThemes::init(theme_folder, cx);
    backgrounds::find_again(cx);
}

pub struct FrontendDirectories {
    pub root_folder: Arc<Path>,
    pub canonical_root_folder: Arc<Path>,
    pub theme_folder: Arc<Path>,
    pub background_folder: Arc<Path>,
    pub cape_folder: Arc<Path>,
    pub ears_folder: Arc<Path>,
}

impl gpui::Global for FrontendDirectories {}

pub fn start(
    launcher_dir: Arc<Path>,
    panic_message: Arc<RwLock<Option<String>>>,
    deadlock_message: Arc<RwLock<Option<String>>>,
    backend_handle: BackendHandle,
    frontend_handle: FrontendHandle,
    mut recv: FrontendReceiver,
    quit_coordinator: QuitCoordinator,
) {
    let http_client = Arc::new(reqwest_client::ReqwestClient::user_agent(&*schema::USER_AGENT).unwrap());

    let application = gpui_platform::application().with_http_client(http_client).with_assets(Assets);

    // Opening the launcher again while it's running goes through the socket everywhere but on
    // macOS, which hands the running app the reopen instead of starting it a second time
    application.on_reopen(move |_| frontend_handle.send(MessageToFrontend::OpenOrFocusMainWindow));

    application.run(move |cx: &mut App| {
        let _ = cx.text_system().add_fonts(vec![
            Assets.load("fonts/inter/Inter-Regular.ttf").unwrap().unwrap(),
            Assets.load("fonts/roboto-mono/RobotoMono-Regular.ttf").unwrap().unwrap(),
            Assets.load("fonts/minecraft.ttf").unwrap().unwrap(),
            Assets.load("fonts/PortalPixel-Regular.ttf").unwrap().unwrap(),
        ]);

            gpui_component::init(cx);
            gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);

        init_launcher_dir(cx, launcher_dir);
        backgrounds::pick_on_startup(cx);

            t::set_lang(&InterfaceConfig::get(cx).language);
            InterfaceConfig::apply_theme(cx, false);

            cx.set_quit_mode(QuitMode::Explicit);

        cx.on_app_quit(|cx| {
            InterfaceConfig::force_save(cx);
            async {}
        })
        .detach();

            let main_window_hidden = Arc::new(AtomicBool::new(false));

        cx.on_window_closed({
            let main_window_hidden = main_window_hidden.clone();
            let quit_coordinator = quit_coordinator.clone();
            move |cx, _window| {
                // The main window is hidden while a game runs to get it out of the way,
                // so a window closing at that point isn't the user closing the launcher
                if !main_window_hidden.load(std::sync::atomic::Ordering::SeqCst)
                    && InterfaceConfig::get(cx).quit_on_main_closed
                {
                    close_windows_beside_the_main_window(cx);
                }

                sync_quit_state(&quit_coordinator, &main_window_hidden, cx);
            }
        })
        .detach();

        cx.bind_keys([
            KeyBinding::new("secondary-q", Quit, None),
            KeyBinding::new("secondary-w", CloseWindow, None),
            KeyBinding::new("secondary-,", OpenSettings, None),
            KeyBinding::new("secondary-[", Backwards, None),
            KeyBinding::new("secondary-]", Forwards, None),
            KeyBinding::new("enter", Confirm, None),
            KeyBinding::new("secondary-c", game_output::CopySelection, None),
            KeyBinding::new("secondary-a", game_output::SelectAll, None),
        ]);

        cx.on_action(|_: &Quit, cx| quit(cx));

        let instances = cx.new(|_| InstanceEntries {
            entries: IndexMap::new(),
        });
        let metadata = cx.new(|_| FrontendMetadata::new(backend_handle.clone()));
        let accounts = cx.new(|_| AccountEntries::default());
        let hytale_servers = cx.new(|_| entity::hytale::HytaleServerEntries::default());
        let hytale_account = cx.new(|_| entity::hytale::HytaleAccountEntry::default());
        let horizon = cx.new(|_| entity::horizon::HorizonState::new(backend_handle.clone()));
        let data = DataEntities {
            instances,
            hytale_servers,
            hytale_account,
            horizon,
            skin_thumbnails: skin_thumbnail_cache::SkinThumbnailCache::new(cx),
            metadata,
            backend_handle,
            accounts,
            panic_messages: Arc::new(PanicMessages {
                panic_message,
                deadlock_message,
            }),
        };

        if !InterfaceConfig::get(cx).workspace.classic_look {
            // The backend skips it if there's one from today already, or nothing changed since
            data.backend_handle.send(MessageToBackend::BackUpAppData { channel: None });
        }

        let mut processor = Processor::new(data.clone(), main_window_hidden, quit_coordinator);

        while let Some(message) = recv.try_recv() {
            processor.process(message, cx);
        }

        cx.spawn(async move |cx| {
            while let Some(message) = recv.recv().await {
                _ = cx.update(|cx| {
                    processor.process(message, cx);
                });
            }
        })
        .detach();
    });
}

/// Closes every window, after which the launcher exits as soon as no game or server needs it.
pub(crate) fn quit(cx: &mut App) {
    for window in cx.windows() {
        _ = window.update(cx, |_, window, _| {
            window.remove_window();
        });
    }
}

// Global storage for the game output window handle.
// This avoids the "window already on the stack" panic when trying to find
// an existing game output window by iterating all windows.
static GAME_OUTPUT_WINDOW: OnceLock<Mutex<Option<AnyWindowHandle>>> = OnceLock::new();

/// Whether a window is one the user is driving the launcher through, as opposed to a
/// game output window. A game output window is a log tail for a process, so it isn't a
/// reason to keep the launcher running on its own.
fn is_game_output_window(window: AnyWindowHandle, cx: &App) -> bool {
    window
        .read(cx, |root: Entity<Root>, cx| {
            root.read(cx).view().clone().downcast::<GameOutputRoot>().is_ok()
        })
        .unwrap_or(false)
}

/// Stores the handle of the currently open game output window, if any.
pub fn set_game_output_window(handle: AnyWindowHandle) {
    let mutex = GAME_OUTPUT_WINDOW.get_or_init(|| Mutex::new(None::<AnyWindowHandle>));
    mutex.lock().replace(handle);
}

/// Clears the stored game output window handle.
pub fn clear_game_output_window() {
    if let Some(mutex) = GAME_OUTPUT_WINDOW.get() {
        let _ = mutex.lock().take();
    }
}

/// Returns the handle of the currently open game output window, if any.
pub fn get_game_output_window() -> Option<AnyWindowHandle> {
    GAME_OUTPUT_WINDOW.get().and_then(|mutex| mutex.lock().map(|guard| guard.clone()))
}

/// Recomputes the frontend's half of the quit barrier from the windows that are open.
///
/// This is derived from the window set rather than pushed as windows open and close,
/// because every party has to agree before the launcher exits: the backend says no
/// processes are left running and the frontend says there's nothing left to drive it
/// through. The two are told apart by a single bit, so a window closing used to be able
/// to clear that bit on behalf of a window that was still open.
///
/// A main window that's been hidden counts as a window to stay up for even though it
/// isn't in the set. The launcher still owes it back, and the backend learns a game has
/// ended in the same tick it offers to quit, so a bit set here while the window is
/// hidden would let the launcher exit instead of putting the window back.
pub fn sync_quit_state(quit_coordinator: &QuitCoordinator, main_window_hidden: &AtomicBool, cx: &App) {
    let main_window_is_still_owed = main_window_hidden.load(std::sync::atomic::Ordering::SeqCst);

    let still_driving_the_launcher =
        main_window_is_still_owed || cx.windows().into_iter().any(|window| !is_game_output_window(window, cx));

    quit_coordinator.set_can_quit(!still_driving_the_launcher);
}

/// Closes every window that isn't the main window, for the setting where closing the
/// launcher means quitting it outright. Does nothing while the main window is still up,
/// since that's the window the user is closing to trigger this.
fn close_windows_beside_the_main_window(cx: &mut App) {
    let windows = cx.windows();

    for window in &windows {
        let is_main = window
            .read(cx, |root: Entity<Root>, cx| {
                root.read(cx).view().clone().downcast::<LauncherRoot>().is_ok()
            })
            .unwrap_or(false);
        if is_main {
            return;
        }
    }

    for window in &windows {
        _ = window.update(cx, |_, window, _| {
            window.remove_window();
        });
    }
}

/// Reads a window's position and size back out of the config for opening it at the same
/// place again.
pub fn window_bounds_from_config(bounds: &interface_config::WindowBounds) -> Option<WindowBounds> {
    match bounds {
        interface_config::WindowBounds::Inherit => None,
        interface_config::WindowBounds::Windowed { x, y, w, h } => {
            Some(WindowBounds::Windowed(Bounds::new(Point::new(px(*x), px(*y)), Size::new(px(*w), px(*h)))))
        },
        interface_config::WindowBounds::Maximized { x, y, w, h } => Some(WindowBounds::Maximized(Bounds::new(
            Point::new(px(*x), px(*y)),
            Size::new(px(*w), px(*h)),
        ))),
        interface_config::WindowBounds::Fullscreen { x, y, w, h } => Some(WindowBounds::Fullscreen(Bounds::new(
            Point::new(px(*x), px(*y)),
            Size::new(px(*w), px(*h)),
        ))),
    }
}

/// Records a window's position and size as it changes, so reopening it lands where the user
/// left it. Each window gets its own slot in the config, since they are sized independently
/// and neither should follow the other.
fn observe_window_bounds<T: 'static>(
    window: &mut Window,
    cx: &mut Context<T>,
    get: fn(&InterfaceConfig) -> interface_config::WindowBounds,
    set: fn(&mut InterfaceConfig, interface_config::WindowBounds),
) {
    cx.observe_window_bounds(window, move |_, window, cx| {
        let bounds = window.inner_window_bounds().get_bounds();
        let new_bounds = (
            bounds.origin.x.to_f64() as f32,
            bounds.origin.y.to_f64() as f32,
            bounds.size.width.to_f64() as f32,
            bounds.size.height.to_f64() as f32,
        );

        let old_window_bounds = get(InterfaceConfig::get(cx));
        let old_bounds = match old_window_bounds {
            interface_config::WindowBounds::Inherit => new_bounds,
            interface_config::WindowBounds::Windowed { x, y, w, h } => (x, y, w, h),
            interface_config::WindowBounds::Maximized { x, y, w, h } => (x, y, w, h),
            interface_config::WindowBounds::Fullscreen { x, y, w, h } => (x, y, w, h),
        };

        // Maximizing and unmaximizing keep the windowed bounds rather than the screen's,
        // so restoring returns to the size the window was actually left at
        let new_window_bounds = if window.is_fullscreen() {
            interface_config::WindowBounds::Fullscreen {
                x: old_bounds.0,
                y: old_bounds.1,
                w: old_bounds.2,
                h: old_bounds.3,
            }
        } else if window.is_maximized() {
            interface_config::WindowBounds::Maximized {
                x: old_bounds.0,
                y: old_bounds.1,
                w: old_bounds.2,
                h: old_bounds.3,
            }
        } else {
            interface_config::WindowBounds::Windowed {
                x: new_bounds.0,
                y: new_bounds.1,
                w: new_bounds.2,
                h: new_bounds.3,
            }
        };

        if new_window_bounds != old_window_bounds {
            set(InterfaceConfig::get_mut(cx), new_window_bounds);
        }
    })
    .detach();
}

fn main_window_bounds(config: &InterfaceConfig) -> interface_config::WindowBounds {
    config.main_window_bounds.clone()
}

fn set_main_window_bounds(config: &mut InterfaceConfig, bounds: interface_config::WindowBounds) {
    config.main_window_bounds = bounds;
}

/// Keeps the game output window's position and size, which is its own slot in the config
/// rather than a share of the launcher's.
pub fn observe_game_output_window_bounds<T: 'static>(window: &mut Window, cx: &mut Context<T>) {
    observe_window_bounds(window, cx, game_output_window_bounds, set_game_output_window_bounds);
}

fn game_output_window_bounds(config: &InterfaceConfig) -> interface_config::WindowBounds {
    config.game_output_window_bounds.clone()
}

fn set_game_output_window_bounds(config: &mut InterfaceConfig, bounds: interface_config::WindowBounds) {
    config.game_output_window_bounds = bounds;
}

pub fn open_main_window(data: &DataEntities, cx: &mut App) -> AnyWindowHandle {
    let config = InterfaceConfig::get(cx);

    let window_bounds = window_bounds_from_config(&config.main_window_bounds);

    let use_custom_titlebar = !config.use_os_titlebar;
    crate::root::set_should_render_custom_titlebar(use_custom_titlebar);
    let handle = cx
        .open_window(
            WindowOptions {
                app_id: Some(crate::window_app_id().into()),
                window_min_size: Some(size(px(480.0), px(270.0))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Pandora Launcher".into()),
                    appears_transparent: use_custom_titlebar,
                    ..Default::default()
                }),
                app_owns_titlebar_drag: use_custom_titlebar,
                window_bounds,
                window_decorations: Some(if use_custom_titlebar {
                    WindowDecorations::Client
                } else {
                    WindowDecorations::Server
                }),
                ..Default::default()
            },
            |window, cx| {
                let launcher_root = cx.new(|cx| {
                    observe_window_bounds(window, cx, main_window_bounds, set_main_window_bounds);

                    LauncherRoot::new(&data, window, cx)
                });

                DataEntities::init_globals(cx);
                cx.set_global(LauncherRootGlobal {
                    root: launcher_root.clone(),
                });
                // The launcher has a background of its own, which can be see-through
                cx.new(|cx| Root::new(launcher_root, window, cx).bg(gpui::transparent_black()))
            },
        )
        .unwrap();

    cx.activate(true);

    handle.into()
}

pub(crate) fn is_valid_instance_name(name: &str) -> bool {
    is_single_component_path(name)
        && sanitize_filename::is_sanitized_with_options(
            name,
            sanitize_filename::OptionsForCheck {
                windows: true,
                ..Default::default()
            },
        )
}

pub(crate) fn is_single_component_path(path: &str) -> bool {
    let path = std::path::Path::new(path);
    let mut components = path.components().peekable();

    if let Some(first) = components.peek()
        && !matches!(first, std::path::Component::Normal(_))
    {
        return false;
    }

    components.count() == 1
}

pub(crate) fn get_unique_instance_name(original_name: &str, existing_names: &[&str]) -> String {
    if !existing_names.iter().any(|n| *n == original_name) {
        return original_name.to_string();
    }
    for i in 1..100 {
        let numbered = format!("{original_name} ({i})");
        if !existing_names.iter().any(|n| *n == &numbered) {
            return numbered;
        }
    }
    String::new()
}

/// What only explains something, left out unless the setting for descriptions is on. Warnings, and
/// what's needed to go on, always show.
pub(crate) fn explained<T>(content: T, cx: &App) -> Option<T> {
    interface_config::InterfaceConfig::get(cx).show_settings_descriptions.then_some(content)
}

#[inline]
pub(crate) fn labelled(label: impl Into<SharedString>, element: impl IntoElement) -> Div {
    gpui_component::v_flex()
        .gap_0p5()
        .child(div().text_sm().font_medium().child(label.into()))
        .child(element)
}

/// What windows identify themselves as to the desktop. A Flatpak's desktop file is named after its
/// app ID, and the window has to match it for the dock to show the right name and icon.
pub(crate) fn window_app_id() -> &'static str {
    bridge::launcher::flatpak_id().unwrap_or("PandoraLauncher")
}

/// Hyprland tiles windows, and puts borders of its own around all of them.
pub(crate) fn is_on_hyprland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
}

pub(crate) fn open_folder(path: &Path, window: &mut Window, cx: &mut App) {
    let mut is_dir = path.is_dir();
    if !is_dir && !path.exists() {
        _ = std::fs::create_dir_all(path);
        is_dir = true;
    }
    if is_dir {
        if let Err(err) = open::that_detached(path) {
            let notification: Notification =
                (NotificationType::Error, SharedString::new(t::file_system::open_folder::error(err))).into();
            window.push_notification(notification.autohide(false), cx);
        }
    } else {
        let notification: Notification =
            (NotificationType::Error, t::file_system::open_folder::not_a_directory()).into();
        window.push_notification(notification.autohide(false), cx);
    }
}

pub fn format_downloads(downloads: u64) -> SharedString {
    if downloads >= 1_000_000_000 {
        t::instance::content::downloads::b((downloads / 10_000_000) as f64 / 100.0)
    } else if downloads >= 1_000_000 {
        t::instance::content::downloads::m((downloads / 10_000) as f64 / 100.0)
    } else if downloads >= 10_000 {
        t::instance::content::downloads::k((downloads / 10) as f64 / 100.0)
    } else {
        t::instance::content::downloads::n(downloads)
    }
    .into()
}
