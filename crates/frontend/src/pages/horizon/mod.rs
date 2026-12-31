//! Horizon's workspace. The official launcher manages the game, its sign-in, the signed registry
//! and the servers; these pages show what it says and ask it for changes.
pub mod discover;
pub mod icon;
pub mod instance;
mod launcher;
pub mod list;
pub mod runtime;
pub mod server;
mod skyline_browse;

use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    spinner::Spinner,
};
use schema::game::GameId;

use crate::{
    component::welcome::Welcome,
    entity::{DataEntities, horizon::Connection},
    icon::PandoraIcon,
};

const DOWNLOAD_PAGE: &str = "https://playhorizon.dev/download";

/// What stands in for a page until the launcher has been found.
fn not_connected(data: &DataEntities, cx: &App) -> Option<AnyElement> {
    let state = data.horizon.read(cx);
    match &state.connection {
        Connection::Ready => return None,
        // What it said last time will do while it's asked again
        Connection::Checking if !state.instances.is_empty() => return None,
        Connection::Checking => {
            let spinner = Spinner::new().with_size(px(24.));
            return Some(div().size_full().flex().items_center().justify_center().child(spinner).into_any_element());
        },
        Connection::Missing(_) => {},
    }
    let choose = {
        let data = data.clone();
        Button::new("horizon-choose")
            .disabled(!state.can_switch())
            .large()
            .icon(PandoraIcon::FolderOpen)
            .label(t::horizon::welcome::choose())
            .on_click(move |_, window, cx| choose_launcher(&data, window, cx))
    };
    Some(
        Welcome::new(
            crate::ui::game_icon_at(GameId::Horizon, px(40.)),
            t::horizon::welcome::title(),
            t::horizon::welcome::body(),
        )
        .needed()
        .feature(PandoraIcon::Rocket, t::horizon::welcome::play(), t::horizon::welcome::play_desc())
        .feature(PandoraIcon::Puzzle, t::horizon::welcome::mods(), t::horizon::welcome::mods_desc())
        .feature(PandoraIcon::Server, t::horizon::welcome::servers(), t::horizon::welcome::servers_desc())
        .action(
            Button::new("horizon-download")
                .success()
                .large()
                .icon(PandoraIcon::Download)
                .label(t::horizon::welcome::download())
                .on_click(|_, _, cx| cx.open_url(DOWNLOAD_PAGE)),
        )
        .action(choose)
        .action(launcher::menu(data, cx))
        .into_any_element(),
    )
}

/// Why the launcher couldn't be used, when it's more than there not being one yet.
fn connection_problem(data: &DataEntities, cx: &App) -> Option<SharedString> {
    let chosen = crate::interface_config::InterfaceConfig::get(cx).workspace.horizon_launcher.is_some();
    match &data.horizon.read(cx).connection {
        Connection::Missing(error) if chosen => Some(error.clone()),
        _ => None,
    }
}

fn choose_launcher(data: &DataEntities, window: &mut Window, cx: &mut App) {
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(t::horizon::welcome::choose().into()),
    });
    let state = data.horizon.clone();
    window
        .spawn(cx, async move |cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.into_iter().next()
            {
                state.update(cx, |state, cx| state.use_launcher(Some(path), cx));
            }
        })
        .detach();
}

/// Keeps a page up to date: asked when it opens, and again on coming back from another window,
/// which may have been Horizon's own.
fn keep_fresh<T: 'static>(data: &DataEntities, window: &mut Window, cx: &mut Context<T>) -> Vec<Subscription> {
    data.horizon.update(cx, |state, cx| state.refresh(cx));
    let state = data.horizon.clone();
    vec![
        cx.observe(&data.horizon, |_, _, cx| cx.notify()),
        cx.observe_window_activation(window, move |_, window, cx| {
            if window.is_window_active() {
                state.update(cx, |state, cx| state.refresh(cx));
            }
        }),
    ]
}
