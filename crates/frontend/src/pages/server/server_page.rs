use bridge::{
    instance::InstanceID,
    message::{LogSource, MessageToBackend},
    modal_action::ModalAction,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    tab::{Tab, TabBar},
    v_flex,
};
use schema::server::{ServerPlatform, has_datapacks};

use crate::{
    entity::{DataEntities, instance::InstanceEntry},
    icon::PandoraIcon,
    pages::{
        instance::{
            content_subpage::{ContentType, InstanceContentSubpage},
            logs_subpage::InstanceLogsSubpage,
        },
        page::Page,
        server::{
            console_subpage::ServerConsoleSubpage, properties_nav::ServerPropertiesNav, server_ref::ServerRef,
            settings_subpage::ServerSettingsSubpage,
        },
        servers_page::{platform_icon, power_button, server_details, status_pill},
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ServerTab {
    Console,
    Logs,
    Content,
    Properties,
    Settings,
}

/// A server's content tab: its plugins or mods, and the datapacks in its world, which it all
/// loads the same way and so live under one tab. Versions from before datapacks only have the first.
struct ServerContent {
    instance: Entity<InstanceEntry>,
    primary: Option<(ContentType, Entity<InstanceContentSubpage>)>,
    datapacks: Entity<InstanceContentSubpage>,
    showing_datapacks: bool,
}

impl Render for ServerContent {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((primary_type, primary)) = &self.primary else {
            return self.datapacks.clone().into_any_element();
        };
        if !has_datapacks(&self.instance.read(cx).configuration.minecraft_version) {
            return primary.clone().into_any_element();
        }
        let primary_label = match primary_type {
            ContentType::Plugins => t::server::plugins(),
            _ => t::instance::content::mods(),
        };
        let shown = if self.showing_datapacks {
            self.datapacks.clone().into_any_element()
        } else {
            primary.clone().into_any_element()
        };

        let on_pick = cx.listener(|this, datapacks: &bool, _, cx| {
            this.showing_datapacks = *datapacks;
            cx.notify();
        });
        with_datapacks(primary_label, self.showing_datapacks, shown, on_pick).into_any_element()
    }
}

/// What a server loads, under a switch between that and its world's datapacks.
pub(crate) fn with_datapacks(
    label: &'static str,
    showing_datapacks: bool,
    shown: impl IntoElement,
    on_pick: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    v_flex()
        .size_full()
        .child(
            h_flex().px_4().pt_2().child(
                TabBar::new("server-content-kind")
                    .segmented()
                    .small()
                    .selected_index(usize::from(showing_datapacks))
                    .child(Tab::new().label(label))
                    .child(Tab::new().label(t::instance::content::datapacks()))
                    .on_click(move |index, window, cx| on_pick(&(*index == 1), window, cx)),
            ),
        )
        .child(div().flex_1().min_h_0().child(shown))
}

#[derive(Clone)]
enum ServerSubpage {
    Console(Entity<ServerConsoleSubpage>),
    Logs(Entity<InstanceLogsSubpage>),
    Content(Entity<ServerContent>),
    Properties(Entity<ServerPropertiesNav>),
    Settings(Entity<ServerSettingsSubpage>),
}

impl ServerSubpage {
    fn tab(&self) -> ServerTab {
        match self {
            ServerSubpage::Console(_) => ServerTab::Console,
            ServerSubpage::Logs(_) => ServerTab::Logs,
            ServerSubpage::Content(_) => ServerTab::Content,
            ServerSubpage::Properties(_) => ServerTab::Properties,
            ServerSubpage::Settings(_) => ServerTab::Settings,
        }
    }

    fn into_any_element(self) -> AnyElement {
        match self {
            ServerSubpage::Console(entity) => entity.into_any_element(),
            ServerSubpage::Logs(entity) => entity.into_any_element(),
            ServerSubpage::Content(entity) => entity.into_any_element(),
            ServerSubpage::Properties(entity) => entity.into_any_element(),
            ServerSubpage::Settings(entity) => entity.into_any_element(),
        }
    }
}

pub struct ServerPage {
    data: DataEntities,
    pub instance: Entity<InstanceEntry>,
    subpage: ServerSubpage,
    _observe_instance: Subscription,
}

impl ServerPage {
    pub fn new(id: InstanceID, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let instance = data.instances.read(cx).entries.get(&id).unwrap().clone();
        let subpage = Self::create_subpage(ServerTab::Console, &instance, data, window, cx);
        let observe_instance = cx.observe(&instance, |_, _, cx| cx.notify());

        Self {
            data: data.clone(),
            instance,
            subpage,
            _observe_instance: observe_instance,
        }
    }

    fn platform(&self, cx: &App) -> ServerPlatform {
        self.instance
            .read(cx)
            .configuration
            .server
            .as_ref()
            .map(|server| server.platform)
            .unwrap_or_default()
    }

    /// Plugin platforms get a Plugins tab, modded ones a Mods tab, and Vanilla neither.
    fn content_type(platform: ServerPlatform) -> Option<ContentType> {
        if platform.uses_plugins() {
            Some(ContentType::Plugins)
        } else if platform.uses_mods() {
            Some(ContentType::Mods)
        } else {
            None
        }
    }

    fn create_subpage(
        tab: ServerTab,
        instance: &Entity<InstanceEntry>,
        data: &DataEntities,
        window: &mut Window,
        cx: &mut App,
    ) -> ServerSubpage {
        let backend_handle = data.backend_handle.clone();
        match tab {
            ServerTab::Console => {
                let server = ServerRef::minecraft(instance, backend_handle, cx);
                ServerSubpage::Console(cx.new(|cx| ServerConsoleSubpage::new(server, window, cx)))
            },
            ServerTab::Logs => {
                let source = LogSource::Instance(instance.read(cx).id);
                ServerSubpage::Logs(cx.new(|cx| InstanceLogsSubpage::new(source, backend_handle, window, cx)))
            },
            ServerTab::Content => {
                let platform = instance
                    .read(cx)
                    .configuration
                    .server
                    .as_ref()
                    .map(|server| server.platform)
                    .unwrap_or_default();
                let primary = Self::content_type(platform).map(|content_type| {
                    let backend_handle = backend_handle.clone();
                    let subpage = cx.new(|cx| {
                        InstanceContentSubpage::new(instance, content_type, data, backend_handle, window, cx)
                    });
                    (content_type, subpage)
                });
                let datapacks = cx.new(|cx| {
                    InstanceContentSubpage::new(instance, ContentType::Datapacks, data, backend_handle, window, cx)
                });
                ServerSubpage::Content(cx.new(|_| ServerContent {
                    instance: instance.clone(),
                    primary,
                    datapacks,
                    showing_datapacks: false,
                }))
            },
            ServerTab::Properties => {
                ServerSubpage::Properties(cx.new(|cx| ServerPropertiesNav::new(instance, backend_handle, window, cx)))
            },
            ServerTab::Settings => {
                ServerSubpage::Settings(cx.new(|cx| ServerSettingsSubpage::new(instance, data, window, cx)))
            },
        }
    }

    fn switch_tab(&mut self, tab: ServerTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.subpage.tab() == tab {
            return;
        }
        self.subpage = Self::create_subpage(tab, &self.instance, &self.data, window, cx);
        cx.notify();
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entry = self.instance.read(cx);
        let Some(server) = entry.configuration.server.clone() else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let id = entry.id;
        let backend_handle = self.data.backend_handle.clone();

        let details = server_details(&server, &entry.configuration.minecraft_version);

        let eula_banner = (server.platform.uses_java() && !server.eula_accepted).then(|| {
            h_flex()
                .mx_4()
                .mb_3()
                .gap_3()
                .px_3()
                .py_2()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.warning.opacity(0.5))
                .bg(theme.warning.opacity(0.08))
                .child(Icon::new(PandoraIcon::TriangleAlert).size_4().text_color(theme.warning))
                .child(
                    v_flex()
                        .flex_1()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(t::server::eula::needed()))
                        .child(
                            div()
                                .id("eula-link")
                                .text_xs()
                                .text_color(theme.link)
                                .cursor_pointer()
                                .hover(|this| this.underline())
                                .child(t::server::eula::read())
                                .on_click(|_, _, cx| cx.open_url(crate::modals::create_server::EULA_URL)),
                        ),
                )
                .child(Button::new("accept-eula").small().warning().label(t::server::eula::accept()).on_click(
                    move |_, _, _| {
                        backend_handle.send(MessageToBackend::SetServerEulaAccepted { id, accepted: true });
                    },
                ))
        });

        v_flex()
            .child(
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
                            .child(Icon::new(platform_icon(server.platform)).size_5().text_color(theme.primary)),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(div().truncate().font_semibold().child(entry.title()))
                                    .child(status_pill(entry.status, cx)),
                            )
                            .child(div().text_xs().text_color(theme.muted_foreground).child(details)),
                    ),
            )
            .children(eula_banner)
            .into_any_element()
    }
}

impl Page for ServerPage {
    fn controls(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let entry = self.instance.read(cx);
        let id = entry.id;
        let status = entry.status;
        let folder = self.platform(cx).working_directory(&entry.dot_minecraft_folder);
        let backend_handle = self.data.backend_handle.clone();

        let restart = (status == bridge::instance::InstanceStatus::Running).then(|| {
            let backend_handle = backend_handle.clone();
            Button::new("restart-server")
                .warning()
                .icon(PandoraIcon::RefreshCcw)
                .label(t::server::action::restart())
                .on_click(move |_, window, cx| {
                    let modal_action = ModalAction::default();
                    backend_handle.send(MessageToBackend::RestartServer {
                        id,
                        modal_action: modal_action.clone(),
                    });
                    crate::modals::generic::show_notification(
                        window,
                        cx,
                        t::server::action::start_error().into(),
                        modal_action,
                    );
                })
        });

        let open_folder = Button::new("open-server-folder")
            .info()
            .icon(PandoraIcon::FolderOpen)
            .label(t::server::action::open_folder())
            .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx));
        let power = power_button(id, status, &backend_handle);
        Some(h_flex().gap_3().child(power).children(restart).child(open_folder).into_any_element())
    }

    fn scrollable(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for ServerPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let platform = self.platform(cx);
        let content_type = Self::content_type(platform);
        let datapacks = has_datapacks(&self.instance.read(cx).configuration.minecraft_version);
        let has_content = platform.uses_java() && (content_type.is_some() || datapacks);
        if has_content
            && let Some(reveal) =
                crate::component::file_drop::pending_reveal_for_instance(self.instance.read(cx).id, cx)
        {
            if self.subpage.tab() != ServerTab::Content {
                self.subpage = Self::create_subpage(ServerTab::Content, &self.instance, &self.data, window, cx);
            }
            if let ServerSubpage::Content(content) = &self.subpage {
                let want_datapacks = reveal.folder == bridge::instance::ContentFolder::Datapacks;
                content.update(cx, |content, cx| {
                    if content.showing_datapacks != want_datapacks {
                        content.showing_datapacks = want_datapacks;
                        cx.notify();
                    }
                });
            }
        }

        let mut tabs = vec![ServerTab::Console, ServerTab::Logs];
        if has_content {
            tabs.push(ServerTab::Content);
        }
        if platform.uses_java() {
            tabs.push(ServerTab::Properties);
        }
        tabs.push(ServerTab::Settings);
        if !tabs.contains(&self.subpage.tab()) {
            self.switch_tab(ServerTab::Console, window, cx);
        }

        let current = self.subpage.tab();
        let selected_index = tabs.iter().position(|tab| *tab == current).unwrap_or(0);

        let tab_bar = TabBar::new("server-tabs")
            .prefix(div().w_4())
            .selected_index(selected_index)
            .underline()
            .children(tabs.iter().map(|tab| {
                let (label, icon) = match tab {
                    ServerTab::Console => (t::server::tab::console(), PandoraIcon::SquareTerminal),
                    ServerTab::Logs => (t::instance::logs::title(), PandoraIcon::Scroll),
                    ServerTab::Content => match content_type {
                        Some(ContentType::Plugins) if !datapacks => (t::server::plugins(), PandoraIcon::Puzzle),
                        Some(ContentType::Plugins) => (t::server::plugins_datapacks(), PandoraIcon::Puzzle),
                        Some(_) if !datapacks => (t::instance::content::mods(), PandoraIcon::PackageOpen),
                        Some(_) => (t::server::mods_datapacks(), PandoraIcon::PackageOpen),
                        None => (t::instance::content::datapacks(), PandoraIcon::PackageOpen),
                    },
                    ServerTab::Properties => (t::server::tab::properties(), PandoraIcon::SlidersVertical),
                    ServerTab::Settings => (t::settings::title(), PandoraIcon::Settings),
                };
                Tab::new().label(label).prefix(Icon::new(icon).size_4().ml_2())
            }))
            .on_click(cx.listener(move |this, index: &usize, window, cx| {
                if let Some(tab) = tabs.get(*index).copied() {
                    this.switch_tab(tab, window, cx);
                }
            }));

        v_flex()
            .size_full()
            .child(self.render_header(cx))
            .child(tab_bar)
            .child(div().flex_1().min_h_0().child(self.subpage.clone().into_any_element()))
    }
}
