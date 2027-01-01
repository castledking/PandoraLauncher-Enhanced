//! A Horizon server's own page, with the tabs one of Minecraft's has: its console, logs, mods,
//! properties and settings. Horizon's launcher runs the server and keeps its settings.
use std::{path::PathBuf, sync::Arc};

use bridge::{
    horizon::{FolderRequest, FolderResponse, Request, Server, ServerAction, ServerOptions},
    instance::InstanceStatus,
    message::LogSource,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, IndexPath, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    scroll::ScrollableElement,
    select::SelectState,
    switch::Switch,
    tab::{Tab, TabBar},
    v_flex,
};
use schema::server::ServerProperty;

use crate::{
    component::named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem},
    entity::{
        DataEntities,
        horizon::{self, Connection, ask_folder},
    },
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    modals::server_sync::open_horizon_sync,
    pages::{
        instance::{content_subpage::ContentType, logs_subpage::InstanceLogsSubpage},
        page::Page,
        server::{
            console_subpage::ServerConsoleSubpage,
            properties_subpage::ServerPropertiesSubpage,
            server_page::with_datapacks,
            server_ref::ServerRef,
            settings_subpage::{card, eula_card, sync_card},
        },
        servers_page::status_pill,
    },
    root,
    ui::PageType,
    workspace::WorkspacePage,
};

use super::{
    instance::content::HorizonContentSubpage,
    list::{Item, SERVER_POLL, manage, open_remove_dialog, power_button, server_details},
    runtime::{self, RuntimeChanged, RuntimeSettings},
};

const SERVERS: PageType = PageType::Horizon {
    page: WorkspacePage::Servers,
};

/// The setting of a server that starts it again after a crash.
const RESTART_ON_CRASH: &str = "engine.restart_on_crash";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ServerTab {
    Console,
    Logs,
    Content,
    Properties,
    Settings,
}

/// Opens a server's page.
pub fn open(server: &Server, window: &mut Window, cx: &mut App) {
    root::switch_page(route(&server.dir), &[SERVERS], window, cx);
}

pub fn route(dir: &std::path::Path) -> PageType {
    PageType::HorizonServer {
        dir: dir.to_string_lossy().into_owned().into(),
    }
}

pub struct HorizonServerPage {
    data: DataEntities,
    dir: PathBuf,
    tab: ServerTab,
    subpage: Option<(ServerTab, AnyView)>,
    _poll: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl HorizonServerPage {
    pub fn new(dir: SharedString, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = super::keep_fresh(data, window, cx);
        subscriptions.push(cx.observe_in(&data.horizon, window, |page, state, window, cx| {
            // One that's taken off the list takes its page with it
            let gone = state.read(cx).connection == Connection::Ready && page.server(cx).is_none();
            let shown = InterfaceConfig::get(cx).main_page == route(&page.dir);
            if gone && shown && page.subpage.take().is_some() {
                window.defer(cx, |window, cx| root::switch_page(SERVERS, &[], window, cx));
            }
        }));
        let state = data.horizon.downgrade();
        let poll = cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor().timer(SERVER_POLL).await;
                if state.update(cx, |state, cx| state.refresh_servers(cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            data: data.clone(),
            dir: PathBuf::from(dir.as_str()),
            tab: ServerTab::Console,
            subpage: None,
            _poll: poll,
            _subscriptions: subscriptions,
        }
    }

    fn server(&self, cx: &App) -> Option<Server> {
        let state = self.data.horizon.read(cx);
        state.servers.iter().find(|server| server.dir == self.dir).cloned()
    }

    fn create_subpage(&self, tab: ServerTab, server: &Server, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        let data = &self.data;
        let of = ServerRef::Horizon {
            data: data.clone(),
            dir: self.dir.clone(),
        };
        match tab {
            ServerTab::Console => cx.new(|cx| ServerConsoleSubpage::new(of, window, cx)).into(),
            ServerTab::Logs => {
                let source = LogSource::Folder(Arc::from(self.dir.as_path()));
                let backend = data.backend_handle.clone();
                cx.new(|cx| InstanceLogsSubpage::new(source, backend, window, cx)).into()
            },
            ServerTab::Content => {
                let place = server.place();
                let content = |content_type, window: &mut Window, cx: &mut Context<Self>| {
                    cx.new(|cx| HorizonContentSubpage::new(&place, content_type, data, window, cx))
                };
                // Horizon's own mods for servers aren't Pandora's to install
                let skyline = data.horizon.read(cx).runs_java_mods(&server.id(), cx);
                let mods = skyline.then(|| content(ContentType::Mods, window, cx));
                let datapacks = content(ContentType::Datapacks, window, cx);
                cx.new(|_| ServerContent {
                    mods,
                    datapacks,
                    showing_datapacks: false,
                })
                .into()
            },
            ServerTab::Properties => cx.new(|cx| ServerPropertiesSubpage::new(of, window, cx)).into(),
            ServerTab::Settings => cx.new(|cx| ServerSettings::new(data, server, window, cx)).into(),
        }
    }

    fn render_header(&self, server: &Server, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let status = self.data.horizon.read(cx).server_status(server);
        h_flex()
            .px_4()
            .py_3()
            .gap_3()
            .child(
                div()
                    .size_10()
                    .rounded(theme.radius)
                    .bg(theme.primary.opacity(0.12))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        super::icon::own_icon(&server.id(), &server.dir, px(24.), cx)
                            .unwrap_or_else(|| crate::ui::game_icon_at(schema::game::GameId::Horizon, px(24.))),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().truncate().font_semibold().child(SharedString::from(server.name.clone())))
                            .child(status_pill(status, cx)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(server_details(server, cx)),
                    ),
            )
    }
}

impl Page for HorizonServerPage {
    fn controls(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let server = self.server(cx)?;
        let running = self.data.horizon.read(cx).server_status(&server) == InstanceStatus::Running;
        let restart = running.then(|| {
            let (data, server) = (self.data.clone(), server.clone());
            Button::new("horizon-restart-server")
                .warning()
                .icon(PandoraIcon::RefreshCcw)
                .label(t::server::action::restart())
                .on_click(move |_, window, cx| manage(&server, ServerAction::Restart, &data, window, cx))
        });
        let folder = server.dir.clone();
        let open_folder = Button::new("horizon-open-server-folder")
            .info()
            .icon(PandoraIcon::FolderOpen)
            .label(t::server::action::open_folder())
            .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx));
        let power = power_button(0, &Item::Server(server), &self.data, cx);
        Some(h_flex().gap_3().child(power).children(restart).child(open_folder).into_any_element())
    }

    fn scrollable(&self, _: &App) -> bool {
        false
    }
}

impl Render for HorizonServerPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(server) = self.server(cx) else {
            return super::not_connected(&self.data, cx).unwrap_or_else(|| div().into_any_element());
        };
        let content = if self.data.horizon.read(cx).runs_java_mods(&server.id(), cx) {
            t::server::mods_datapacks()
        } else {
            t::instance::content::datapacks()
        };
        let tabs = [
            (ServerTab::Console, t::server::tab::console(), PandoraIcon::SquareTerminal),
            (ServerTab::Logs, t::instance::logs::title(), PandoraIcon::Scroll),
            (ServerTab::Content, content, PandoraIcon::PackageOpen),
            (ServerTab::Properties, t::server::tab::properties(), PandoraIcon::SlidersVertical),
            (ServerTab::Settings, t::settings::title(), PandoraIcon::Settings),
        ];
        let subpage = match &self.subpage {
            Some((tab, subpage)) if *tab == self.tab => subpage.clone(),
            _ => {
                let subpage = self.create_subpage(self.tab, &server, window, cx);
                self.subpage = Some((self.tab, subpage.clone()));
                subpage
            },
        };
        let selected = tabs.iter().position(|(tab, ..)| *tab == self.tab).unwrap_or(0);
        let tab_bar = TabBar::new("horizon-server-tabs")
            .prefix(div().w_4())
            .selected_index(selected)
            .underline()
            .children(
                tabs.iter()
                    .map(|(_, label, icon)| Tab::new().label(*label).prefix(Icon::new(icon.clone()).size_4().ml_2())),
            )
            .on_click(cx.listener(move |page, index: &usize, _, cx| {
                if let Some((tab, ..)) = tabs.get(*index) {
                    page.tab = *tab;
                    cx.notify();
                }
            }));
        v_flex()
            .size_full()
            .child(self.render_header(&server, cx))
            .child(tab_bar)
            .child(div().flex_1().min_h_0().child(subpage))
            .into_any_element()
    }
}

/// A server's mods, for Skyline, and the datapacks in its world.
struct ServerContent {
    mods: Option<Entity<HorizonContentSubpage>>,
    datapacks: Entity<HorizonContentSubpage>,
    showing_datapacks: bool,
}

impl Render for ServerContent {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let datapacks = self.datapacks.clone();
        let Some(mods) = self.mods.clone() else {
            return datapacks.into_any_element();
        };
        let shown = if self.showing_datapacks { datapacks } else { mods };
        let on_pick = cx.listener(|page, datapacks: &bool, _, cx| {
            page.showing_datapacks = *datapacks;
            cx.notify();
        });
        with_datapacks(t::instance::content::mods(), self.showing_datapacks, shown, on_pick).into_any_element()
    }
}

/// A server's settings, laid out as those of Minecraft's servers. What it's started with is Pandora's
/// to keep; the rest is in its properties.
struct ServerSettings {
    data: DataEntities,
    server: Server,
    runtime: Entity<RuntimeSettings>,
    /// Whether Horizon starts it again after a crash, once that's known.
    auto_restart: Option<bool>,
    /// Whether its EULA has been agreed to, once that's known.
    eula: Option<bool>,
    saving_eula: bool,
    saving_restart: bool,
    sync_source: Entity<SelectState<NamedDropdown<Option<SharedString>>>>,
}

/// The instances a server can take its mods from, with the one it did last picked.
fn sync_sources(
    data: &DataEntities,
    linked: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SelectState<NamedDropdown<Option<SharedString>>>> {
    let instances = data
        .horizon
        .read(cx)
        .instances
        .iter()
        .filter(|instance| instance.java.is_none() && instance.plays_skyline());
    let mut sources = vec![NamedDropdownItem {
        name: DropdownName::translated(t::server::settings::sync_pick),
        item: None,
    }];
    sources.extend(instances.map(|instance| NamedDropdownItem {
        name: DropdownName::new(instance.name.clone()),
        item: Some(instance.id.clone().into()),
    }));
    let picked = sources.iter().position(|source| source.item.as_deref() == linked).unwrap_or(0);
    cx.new(|cx| SelectState::new(NamedDropdown::new(sources), Some(IndexPath::new(picked)), window, cx))
}

impl ServerSettings {
    fn new(data: &DataEntities, server: &Server, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Starting and stopping changes what can be done
        cx.observe(&data.horizon, |_, _, cx| cx.notify()).detach();
        let options = InterfaceConfig::get(cx).workspace.horizon_servers.get(&server.dir).cloned();
        let options = options.unwrap_or_default();
        let environment = runtime::environment(&options.environment, options.memory, options.jvm_flags.as_ref());
        let runtime = cx.new(|cx| {
            let (memory, flags) = (options.memory, options.jvm_flags);
            RuntimeSettings::new(options.arguments, &environment, memory, flags, &server.id(), data, window, cx)
        });
        cx.subscribe(&runtime, |page, runtime, RuntimeChanged, cx| {
            let options = runtime.read(cx).server_options(cx);
            let servers = &mut InterfaceConfig::get_mut(cx).workspace.horizon_servers;
            let kept = servers.entry(page.server.dir.clone()).or_default();
            let linked_instance = kept.linked_instance.take();
            *kept = ServerOptions {
                linked_instance,
                ..options
            };
        })
        .detach();
        let sync_source = sync_sources(data, options.linked_instance.as_deref(), window, cx);
        cx.observe(&sync_source, |_, _, cx| cx.notify()).detach();
        let eula = ask_folder(&data.backend_handle, server.dir.as_path().into(), FolderRequest::Eula);
        cx.spawn(async move |page, cx| {
            if let Ok(FolderResponse::Eula(accepted)) = eula.await {
                _ = page.update(cx, |page: &mut Self, cx| {
                    page.eula = Some(accepted);
                    cx.notify();
                });
            }
        })
        .detach();
        let settings = data.horizon.read(cx).server_settings(server.dir.clone(), cx);
        cx.spawn(async move |page, cx| {
            let Ok(settings) = settings.await else { return };
            let restart = settings.iter().find(|setting| &*setting.key == RESTART_ON_CRASH);
            let restart = restart.map(|setting| &*setting.value == "true");
            _ = page.update(cx, |page: &mut Self, cx| {
                page.auto_restart = restart;
                cx.notify();
            });
        })
        .detach();
        Self {
            data: data.clone(),
            server: server.clone(),
            runtime,
            auto_restart: None,
            eula: None,
            saving_eula: false,
            saving_restart: false,
            sync_source,
        }
    }

    fn set_auto_restart(&mut self, restart: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving_restart {
            return;
        }
        self.saving_restart = true;
        let request = Request::SetServerSettings {
            dir: self.server.dir.clone(),
            settings: vec![ServerProperty {
                key: RESTART_ON_CRASH.into(),
                value: restart.to_string().into(),
            }],
        };
        let answer = horizon::send(&self.data, request, cx);
        cx.spawn_in(window, async move |page, cx| {
            let result = answer.await;
            _ = page.update_in(cx, |page, window, cx| {
                page.saving_restart = false;
                match result {
                    Ok(_) => page.auto_restart = Some(restart),
                    Err(error) => horizon::show_error(&error, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_eula(&mut self, accepted: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving_eula {
            return;
        }
        self.saving_eula = true;
        let answer = ask_folder(
            &self.data.backend_handle,
            self.server.dir.as_path().into(),
            FolderRequest::AcceptEula(accepted),
        );
        cx.spawn_in(window, async move |page, cx| {
            let result = answer.await;
            _ = page.update_in(cx, |page, window, cx| {
                page.saving_eula = false;
                match result {
                    Ok(_) => page.eula = Some(accepted),
                    Err(error) => horizon::show_error(&error, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ServerSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let state = self.data.horizon.read(cx);
        let can_forget = state.can_forget_server(&self.server.dir);

        let behaviour = self.auto_restart.map(|restart| {
            card(
                PandoraIcon::RefreshCcw,
                t::server::settings::behaviour_title(),
                t::server::settings::behaviour_desc(),
                cx,
            )
            .child(
                h_flex()
                    .gap_4()
                    .child(
                        v_flex()
                            .flex_1()
                            .child(div().text_sm().child(t::server::settings::auto_restart()))
                            .children(crate::explained(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(t::server::settings::auto_restart_desc()),
                                cx,
                            )),
                    )
                    .child(Switch::new("auto-restart").disabled(self.saving_restart).checked(restart).on_click(
                        cx.listener(|page, value: &bool, window, cx| page.set_auto_restart(*value, window, cx)),
                    )),
            )
        });

        let eula = self.eula.map(|accepted| {
            let accept = cx.listener(|page, value: &bool, window, cx| {
                page.set_eula(*value, window, cx);
            });
            eula_card(accepted, accept, cx)
        });

        // Its mods are only Pandora's for Skyline
        let sync = state.runs_java_mods(&self.server.id(), cx).then(|| {
            let picked = self.sync_source.read(cx).selected_value().cloned().flatten();
            let picked = picked.and_then(|id| state.instance(&id).cloned());
            let servers = &InterfaceConfig::get(cx).workspace.horizon_servers;
            let linked = servers.get(&self.server.dir).and_then(|options| options.linked_instance.as_deref());
            let linked = linked.and_then(|id| state.instance(id)).map(|instance| instance.name.clone());
            let any = picked.is_some();
            let (data, server) = (self.data.clone(), self.server.clone());
            let review = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                if let Some(instance) = &picked {
                    open_horizon_sync(&server, instance, &data, window, cx);
                }
            };
            sync_card(&self.sync_source, linked.as_deref(), any, !can_forget, review, cx)
        });

        let (data, item) = (self.data.clone(), Item::Server(self.server.clone()));
        let danger = v_flex()
            .gap_3()
            .p_4()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.danger.opacity(0.4))
            .child(
                h_flex()
                    .gap_4()
                    .child(
                        v_flex().flex_1().child(div().font_semibold().child(t::horizon::servers::forget())).child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(t::horizon::servers::forget_desc()),
                        ),
                    )
                    .child(
                        Button::new("delete-server")
                            .danger()
                            .small()
                            .icon(PandoraIcon::Trash2)
                            .label(t::horizon::servers::forget())
                            .disabled(!can_forget)
                            .on_click(move |_, window, cx| open_remove_dialog(&item, &data, window, cx)),
                    ),
            );

        div().size_full().overflow_y_scrollbar().child(
            v_flex()
                .max_w(px(760.0))
                .gap_4()
                .p_4()
                .children(eula)
                .child(self.runtime.clone())
                .children(behaviour)
                .children(sync)
                .child(danger),
        )
    }
}
