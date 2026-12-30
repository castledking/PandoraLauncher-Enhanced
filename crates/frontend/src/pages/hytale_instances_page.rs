//! The Hytale workspace's Instances page: the game as the official launcher installed it, one card
//! for each release channel. Signing in, updating and playing all stay with that launcher.

use std::path::PathBuf;

use bridge::{
    hytale::{HytaleInstall, Patchline},
    message::MessageToBackend,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    spinner::Spinner,
    v_flex,
};
use schema::game::GameId;

use crate::{
    component::{
        glass::glass_card,
        instance_identity::{card_size, managed_installation},
        responsive_grid::ResponsiveGrid,
        welcome::Welcome,
    },
    entity::DataEntities,
    icon::PandoraIcon,
    pages::{
        hytale_servers_page::default_server_icon,
        page::Page,
        quickplay::{hytale_launcher_installed, open_hytale_launcher},
    },
    root,
    ui::PageType,
    workspace::WorkspacePage,
};

pub struct HytaleInstancesPage {
    data: DataEntities,
    /// `None` until they've been looked for.
    installs: Option<Vec<HytaleInstall>>,
    _find_task: Task<()>,
    _activation_subscription: Subscription,
}

impl HytaleInstancesPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The official launcher may have installed or updated the game in the meantime
        let _activation_subscription = cx.observe_window_activation(window, |page: &mut Self, window, cx| {
            if window.is_window_active() {
                page.find(cx);
            }
        });
        let mut page = Self {
            data: data.clone(),
            installs: None,
            _find_task: Task::ready(()),
            _activation_subscription,
        };
        page.find(cx);
        page
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let (send, recv) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::FindHytaleInstalls { channel: send });
        self._find_task = cx.spawn(async move |page, cx| {
            let installs = recv.await.unwrap_or_default();
            _ = page.update(cx, |page, cx| {
                page.installs = Some(installs);
                cx.notify();
            });
        });
    }

    fn render_empty_state(&self) -> impl IntoElement {
        let launcher = if hytale_launcher_installed() {
            t::hytale::client::open_launcher()
        } else {
            t::hytale::client::get_launcher()
        };
        Welcome::new(
            crate::ui::game_icon_at(GameId::Hytale, px(40.)),
            t::hytale::client::empty_title(),
            t::hytale::client::empty_desc(),
        )
        .needed()
        .feature(PandoraIcon::Rocket, t::hytale::client::play(), t::hytale::client::play_desc())
        .feature(PandoraIcon::Server, t::hytale::client::servers(), t::hytale::client::servers_desc())
        .feature(PandoraIcon::Puzzle, t::hytale::client::mods(), t::hytale::client::mods_desc())
        .action(
            Button::new("hytale-launcher")
                .success()
                .large()
                .icon(PandoraIcon::ExternalLink)
                .label(launcher)
                .on_click(|_, _, cx| open_hytale_launcher(cx)),
        )
        .action(
            Button::new("hytale-servers")
                .large()
                .icon(PandoraIcon::Server)
                .label(t::hytale::client::set_up_server())
                .on_click(|_, window, cx| {
                    let servers = PageType::Hytale {
                        page: WorkspacePage::Servers,
                    };
                    root::switch_page(servers, &[], window, cx);
                }),
        )
    }
}

fn render_card(index: usize, install: &HytaleInstall, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let line = |text: SharedString| div().truncate().text_xs().text_color(theme.muted_foreground).child(text);
    let channel = match install.channel {
        Patchline::Release => t::hytale::server::release(),
        Patchline::PreRelease => t::hytale::server::pre_release(),
    };
    let version = install.version.as_ref().map(|version| line(t::hytale::server::version(version).into()));
    let folder: PathBuf = install.folder.clone();
    v_flex()
        .relative()
        .p_2()
        .gap_2()
        .w_full()
        .min_w_0()
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius_lg)
        .child(glass_card(cx))
        .child(
            h_flex().w_full().gap_2().child(default_server_icon(px(64.), cx)).child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_semibold()
                                    .child(format!("{} {channel}", GameId::Hytale.name())),
                            )
                            .child(managed_installation(index, cx)),
                    )
                    .children(version)
                    .child(line(t::hytale::client::installed_by().into())),
            ),
        )
        .child(
            h_flex()
                .gap_2()
                .child(
                    Button::new(("hytale-play", index))
                        .flex_1()
                        .small()
                        .success()
                        .icon(PandoraIcon::Play)
                        .label(t::hytale::client::play_button())
                        .tooltip(t::quickplay::official_launcher())
                        .on_click(|_, _, cx| open_hytale_launcher(cx)),
                )
                .child(
                    Button::new(("hytale-folder", index))
                        .flex_1()
                        .small()
                        .info()
                        .icon(PandoraIcon::FolderOpen)
                        .label(t::hytale::client::folder())
                        .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx)),
                ),
        )
}

impl Page for HytaleInstancesPage {
    fn controls(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<AnyElement> {
        // Without an install, the page itself has the way to the launcher
        self.installs.as_ref().filter(|installs| !installs.is_empty())?;
        let open = Button::new("hytale-launcher")
            .icon(PandoraIcon::ExternalLink)
            .label(t::hytale::client::open_launcher())
            .on_click(|_, _, cx| open_hytale_launcher(cx));
        Some(h_flex().child(open).into_any_element())
    }

    fn on_glass(&self, cx: &App) -> bool {
        crate::component::glass::has_background(cx)
    }

    fn scrollable(&self, _: &App) -> bool {
        true
    }
}

impl Render for HytaleInstancesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.installs {
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(Spinner::new().with_size(px(24.)))
                .into_any_element(),
            Some(installs) if installs.is_empty() => self.render_empty_state().into_any_element(),
            Some(installs) => {
                let cards = installs.iter().enumerate().map(|(index, install)| render_card(index, install, cx));
                v_flex()
                    .size_full()
                    .p_4()
                    .child(ResponsiveGrid::new(card_size(cx)).size_full().gap_4().children(cards))
                    .into_any_element()
            },
        }
    }
}
