//! A Hytale server's own page, opened from its card or row: a header with its state and the
//! actions on its files, and tabs for its console, mods and settings. Laid out like a Minecraft
//! server's page.

use bridge::{
    hytale::{DOWNLOADER_SUPPORTED, HytaleServerId, HytaleServerSummary},
    instance::InstanceStatus,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    tab::{Tab, TabBar},
    v_flex,
};

use crate::{
    entity::DataEntities,
    icon::PandoraIcon,
    pages::{
        hytale_server::{
            console_subpage::HytaleConsoleSubpage, mods_subpage::HytaleModsSubpage,
            settings_subpage::HytaleSettingsSubpage,
        },
        hytale_servers_page::{
            keep_counting_down, listen_label, open_backups, open_package_dialog, power_button, restart_server,
            server_busy, server_details, server_icon, server_notice, status_or_retry,
        },
        page::Page,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum HytaleServerTab {
    Console,
    Mods,
    Settings,
}

impl HytaleServerTab {
    const ALL: [HytaleServerTab; 3] = [
        HytaleServerTab::Console,
        HytaleServerTab::Mods,
        HytaleServerTab::Settings,
    ];
}

#[derive(Clone)]
enum Subpage {
    Console(Entity<HytaleConsoleSubpage>),
    Mods(Entity<HytaleModsSubpage>),
    Settings(Entity<HytaleSettingsSubpage>),
}

impl Subpage {
    fn tab(&self) -> HytaleServerTab {
        match self {
            Subpage::Console(_) => HytaleServerTab::Console,
            Subpage::Mods(_) => HytaleServerTab::Mods,
            Subpage::Settings(_) => HytaleServerTab::Settings,
        }
    }

    fn into_any_element(self) -> AnyElement {
        match self {
            Subpage::Console(entity) => entity.into_any_element(),
            Subpage::Mods(entity) => entity.into_any_element(),
            Subpage::Settings(entity) => entity.into_any_element(),
        }
    }
}

pub struct HytaleServerPage {
    data: DataEntities,
    pub id: HytaleServerId,
    subpage: Subpage,
    countdown: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl HytaleServerPage {
    pub fn new(id: HytaleServerId, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subpage = Self::create_subpage(HytaleServerTab::Console, id, data, window, cx);
        let subscriptions = vec![cx.observe(&data.hytale_servers, |this, _, cx| {
            this.countdown = keep_counting_down(this.countdown.take(), &this.data, cx);
            cx.notify();
        })];
        let countdown = keep_counting_down(None, data, cx);
        Self {
            data: data.clone(),
            id,
            subpage,
            countdown,
            _subscriptions: subscriptions,
        }
    }

    fn server(&self, cx: &App) -> Option<HytaleServerSummary> {
        self.data.hytale_servers.read(cx).get(self.id).cloned()
    }

    fn create_subpage(
        tab: HytaleServerTab,
        id: HytaleServerId,
        data: &DataEntities,
        window: &mut Window,
        cx: &mut App,
    ) -> Subpage {
        match tab {
            HytaleServerTab::Console => Subpage::Console(cx.new(|cx| HytaleConsoleSubpage::new(id, data, window, cx))),
            HytaleServerTab::Mods => Subpage::Mods(cx.new(|cx| HytaleModsSubpage::new(id, data, window, cx))),
            HytaleServerTab::Settings => {
                Subpage::Settings(cx.new(|cx| HytaleSettingsSubpage::new(id, data, window, cx)))
            },
        }
    }

    fn switch_tab(&mut self, tab: HytaleServerTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.subpage.tab() == tab {
            return;
        }
        self.subpage = Self::create_subpage(tab, self.id, &self.data, window, cx);
        cx.notify();
    }

    fn render_header(&self, server: &HytaleServerSummary, cx: &mut Context<Self>) -> impl IntoElement {
        let icon = server_icon(server, px(40.), cx);
        let theme = cx.theme();
        let backend = self.data.backend_handle.clone();
        let busy = server_busy(server);

        let backups = {
            let backend = backend.clone();
            let server = server.clone();
            Button::new("hytale-backups")
                .outline()
                .small()
                .icon(PandoraIcon::Archive)
                .label(t::hytale::server::backups_short())
                .tooltip(if busy {
                    t::hytale::server::stop_first()
                } else {
                    t::hytale::server::backups_desc()
                })
                .disabled(busy)
                .on_click(move |_, window, cx| open_backups(&backend, &server, window, cx))
        };
        let files = (DOWNLOADER_SUPPORTED || server.can_restore).then(|| {
            let backend = backend.clone();
            let server = server.clone();
            Button::new("hytale-server-files")
                .outline()
                .small()
                .icon(PandoraIcon::Download)
                .label(t::hytale::server::source())
                .tooltip(if busy {
                    t::hytale::server::stop_first()
                } else {
                    t::hytale::server::packages()
                })
                .disabled(busy || !server.files_present)
                .on_click(move |_, window, cx| open_package_dialog(backend.clone(), &server, window, cx))
        });

        h_flex()
            .px_4()
            .py_3()
            .gap_3()
            .child(icon)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(div().truncate().font_semibold().child(SharedString::from(server.name.clone())))
                            .child(status_or_retry(server, &backend, cx))
                            .children(server_notice(server, false, cx)),
                    )
                    .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(format!(
                        "{} · {}",
                        server_details(server),
                        listen_label(server)
                    ))),
            )
            .child(h_flex().flex_shrink_0().gap_2().child(backups).children(files))
    }
}

impl Page for HytaleServerPage {
    fn controls(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let server = self.server(cx)?;
        let id = server.id;
        let backend = self.data.backend_handle.clone();
        let folder = server.server_dir.clone();

        let restart = (server.status == InstanceStatus::Running).then(|| {
            let backend = backend.clone();
            Button::new("hytale-restart")
                .warning()
                .icon(PandoraIcon::RefreshCcw)
                .label(t::server::action::restart())
                .on_click(move |_, window, cx| restart_server(id, &backend, window, cx))
        });

        let open_folder = Button::new("hytale-open-folder")
            .info()
            .icon(PandoraIcon::FolderOpen)
            .label(t::server::action::open_folder())
            .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx));
        let power = power_button(&server, &backend);
        Some(h_flex().gap_3().child(power).children(restart).child(open_folder).into_any_element())
    }

    fn scrollable(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for HytaleServerPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(server) = self.server(cx) else {
            return div().into_any_element();
        };

        let current = self.subpage.tab();
        let selected_index = HytaleServerTab::ALL.iter().position(|tab| *tab == current).unwrap_or(0);
        let tab_bar = TabBar::new("hytale-server-tabs")
            .prefix(div().w_4())
            .selected_index(selected_index)
            .underline()
            .children(HytaleServerTab::ALL.iter().map(|tab| {
                let (label, icon) = match tab {
                    HytaleServerTab::Console => (t::server::tab::console(), PandoraIcon::SquareTerminal),
                    HytaleServerTab::Mods => (t::hytale::mods::title(), PandoraIcon::Puzzle),
                    HytaleServerTab::Settings => (t::settings::title(), PandoraIcon::Settings),
                };
                Tab::new().label(label).prefix(Icon::new(icon).size_4().ml_2())
            }))
            .on_click(cx.listener(|this, index: &usize, window, cx| {
                if let Some(tab) = HytaleServerTab::ALL.get(*index).copied() {
                    this.switch_tab(tab, window, cx);
                }
            }));
        _ = window;

        v_flex()
            .size_full()
            .child(self.render_header(&server, cx))
            .child(tab_bar)
            .child(div().flex_1().min_h_0().child(self.subpage.clone().into_any_element()))
            .into_any_element()
    }
}
