use std::{collections::VecDeque, sync::Arc};

use bridge::{hytale::HytaleContentSource, message::MessageToBackend};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Icon, InteractiveElementExt, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    notification::{Notification, NotificationType},
    scroll::ScrollableElement,
    tooltip::Tooltip,
    v_flex,
};
use rustc_hash::FxHashMap;
use schema::game::{GameId, InstanceKind};
use serde::{Deserialize, Serialize};

use crate::{
    component::{
        background_effect::SnowOverlay,
        generic_title_bar::TitleBarState,
        glass::glass,
        main_title_bar::MainTitleBar,
        page_path::PagePath,
        resize_panel::{ResizePanel, ResizePanelState},
        shrinking_text::ShrinkingText,
    },
    entity::{
        DataEntities,
        account::{AccountExt, redact_username},
        instance::{
            InstanceAddedEvent, InstanceEntry, InstanceModifiedEvent, InstanceMovedToTopEvent, InstanceRemovedEvent,
        },
    },
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    pages::{
        capes_page::CapesPage, changelog_page::ChangelogPage, curseforge_page::CurseforgeSearchPage,
        import::ImportPage, instance::instance_page::InstancePage, instances_page::InstancesPage,
        modrinth_page::ModrinthSearchPage, modrinth_project_page::ModrinthProjectPage, page::Page,
        quickplay::QuickplayPage, server::server_page::ServerPage, servers_page::ServersPage,
        skin_editor_page::SkinEditorPage, skins_page::SkinsPage, syncing_page::SyncingPage,
    },
    png_render_cache,
    skin_editor::layout::Kind,
    workspace::{AccountProvider, DiscoverProvider, SidebarLayout, WorkspacePage, account_provider},
};

mod classic_sidebar;
mod sidebar;
pub(crate) use sidebar::game_icon_at;

pub struct LauncherUI {
    data: DataEntities,
    page: LauncherPage,
    pub update: Option<crate::modals::update_prompt::PendingUpdate>,
    sidebar_state: ResizePanelState,
    recent_instances: heapless::Vec<InstanceEntry, 3>,
    page_history_backwards: VecDeque<(PageType, Arc<[PageType]>)>,
    page_history_forwards: Vec<(PageType, Arc<[PageType]>)>,
    previous_pages: FxHashMap<PageType, LauncherPage>,
    pending_page: Option<(PageType, Arc<[PageType]>)>,
    snow: Entity<SnowOverlay>,
    _instance_added_subscription: Subscription,
    _instance_modified_subscription: Subscription,
    _instance_removed_subscription: Subscription,
    _instance_moved_to_top_subscription: Subscription,
    _window_activation_subscription: Subscription,
    _hytale_servers_subscription: Subscription,
    _hytale_account_subscription: Subscription,
    /// Whether files from outside the launcher are being dragged over it.
    file_drag_active: bool,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Deserialize, Serialize, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum PageType {
    #[default]
    Quickplay,
    Instances,
    Skins,
    /// Drawing the skin that was last opened for it.
    SkinEditor,
    Capes,
    /// Drawing the cape that was last opened for it.
    CapeEditor,
    /// Drawing the ears that were last opened for it.
    EarsEditor,
    Modrinth {
        installing_for: Option<SharedString>,
    },
    Curseforge {
        installing_for: Option<SharedString>,
    },
    Import,
    Syncing,
    ModrinthProject {
        project_id: SharedString,
        project_title: SharedString,
        install_for: Option<SharedString>,
    },
    CurseforgeProject {
        project_id: u32,
        project_title: SharedString,
        install_for: Option<SharedString>,
    },
    InstancePage {
        name: SharedString,
    },
    Servers,
    Horizon {
        page: WorkspacePage,
    },
    /// One of Horizon's instances, by its ID.
    HorizonInstance {
        id: SharedString,
    },
    /// One of Horizon's servers, by its folder.
    HorizonServer {
        dir: SharedString,
    },
    Hytale {
        page: WorkspacePage,
    },
    ServerPage {
        name: SharedString,
    },
    /// A Hytale server's own page, by the server's name.
    HytaleServerPage {
        name: SharedString,
    },
    /// Finding mods on CurseForge or Modtale for a Hytale server, by the server's name.
    HytaleBrowse {
        server: SharedString,
        source: HytaleContentSource,
    },
    /// The notes of every release.
    Changelog,
    Settings,
}

impl PageType {
    fn minecraft_target(&self) -> Option<(&SharedString, InstanceKind)> {
        match self {
            Self::InstancePage { name } => Some((name, InstanceKind::Client)),
            Self::ServerPage { name } => Some((name, InstanceKind::DedicatedServer)),
            _ => None,
        }
    }

    // Search and project pages persist just the name. Their parent page identifies
    // which directory it belongs to, even while restoring a page before both entries load.
    fn install_kind(path: &[Self], name: &SharedString) -> Option<InstanceKind> {
        let (parent, kind) = path.iter().rev().find_map(Self::minecraft_target)?;
        (parent == name).then_some(kind)
    }

    fn minecraft_entry<'a>(&self, data: &DataEntities, cx: &'a App) -> Option<&'a InstanceEntry> {
        let (name, kind) = self.minecraft_target()?;
        data.instances.read(cx).find_minecraft(name, kind, cx)
    }

    pub fn title(&self, data: &DataEntities, cx: &App) -> SharedString {
        match self {
            PageType::Quickplay => t::quickplay::title().into(),
            PageType::Instances => t::instance::title().into(),
            PageType::Skins => t::skins::title().into(),
            PageType::SkinEditor => t::skins::editor::title().into(),
            PageType::Capes => t::capes::title().into(),
            PageType::CapeEditor => t::capes::editor::title().into(),
            PageType::EarsEditor => t::capes::ears::editor::title().into(),
            PageType::Modrinth { installing_for } => {
                if installing_for.is_some() {
                    t::instance::content::install::from_modrinth().into()
                } else {
                    t::modrinth::name().into()
                }
            },
            PageType::Curseforge { installing_for } => {
                if installing_for.is_some() {
                    t::instance::content::install::from_curseforge().into()
                } else {
                    t::curseforge::name().into()
                }
            },
            PageType::Import => t::import::label().into(),
            PageType::Syncing => t::instance::sync::label().into(),
            PageType::ModrinthProject { project_title, .. } => project_title.clone(),
            PageType::CurseforgeProject { project_title, .. } => project_title.clone(),
            PageType::InstancePage { name } | PageType::ServerPage { name } => {
                self.minecraft_entry(data, cx).map(InstanceEntry::title).unwrap_or_else(|| name.clone())
            },
            PageType::Servers => t::server::title().into(),
            PageType::Horizon { page } => format!("Horizon {}", page.title()).into(),
            PageType::HorizonInstance { id } => {
                let instance = data.horizon.read(cx).instance(id);
                instance.map(|instance| instance.name.clone().into()).unwrap_or_else(|| id.clone())
            },
            PageType::HorizonServer { dir } => {
                let servers = &data.horizon.read(cx).servers;
                let server = servers.iter().find(|server| server.dir.as_os_str() == dir.as_str());
                server.map(|server| server.name.clone().into()).unwrap_or_else(|| dir.clone())
            },
            PageType::Hytale { page } => format!("{} {}", GameId::Hytale.name(), page.title()).into(),
            PageType::HytaleServerPage { name } => name.clone(),
            PageType::HytaleBrowse { source, .. } => {
                crate::pages::hytale_server::browse_page::source_title(*source).into()
            },
            PageType::Changelog => t::system::update::changelog::title().into(),
            PageType::Settings => t::settings::title().into(),
        }
    }
}

#[derive(Clone)]
pub enum LauncherPage {
    Quickplay(Entity<QuickplayPage>),
    Instances(Entity<InstancesPage>),
    Skins(Entity<SkinsPage>),
    /// The editor of either skins or capes.
    SkinEditor(Entity<SkinEditorPage>),
    Capes(Entity<CapesPage>),
    Modrinth(Entity<ModrinthSearchPage>),
    Curseforge(Entity<CurseforgeSearchPage>),
    Import(Entity<ImportPage>),
    Syncing(Entity<SyncingPage>),
    ModrinthProject(Entity<ModrinthProjectPage>),
    CurseforgeProject(Entity<crate::pages::curseforge_project_page::CurseforgeProjectPage>),
    InstancePage(Entity<InstancePage>),
    Servers(Entity<ServersPage>),
    Horizon(Entity<crate::pages::horizon::list::HorizonListPage>),
    HorizonInstance(Entity<crate::pages::horizon::instance::HorizonInstancePage>),
    HorizonServer(Entity<crate::pages::horizon::server::HorizonServerPage>),
    HorizonDiscover(Entity<crate::pages::horizon::discover::HorizonDiscoverPage>),
    HytaleInstances(Entity<crate::pages::hytale_instances_page::HytaleInstancesPage>),
    HytaleServers(Entity<crate::pages::hytale_servers_page::HytaleServersPage>),
    HytaleServerPage(Entity<crate::pages::hytale_server::server_page::HytaleServerPage>),
    HytaleBrowse(Entity<crate::pages::hytale_server::browse_page::HytaleBrowsePage>),
    ServerPage(Entity<ServerPage>),
    Changelog(Entity<ChangelogPage>),
    Settings(Entity<crate::settings::SettingsRoot>),
}

impl LauncherPage {
    fn render(self, ui: &LauncherUI, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if let Self::Settings(entity) = &self {
            return entity.clone().into_any_element();
        }
        struct Shown {
            page: AnyElement,
            controls: Option<AnyElement>,
            scrollable: bool,
            on_glass: bool,
        }

        fn process(entity: Entity<impl Page>, window: &mut Window, cx: &mut App) -> Shown {
            entity.update(cx, |page, cx| Shown {
                scrollable: page.scrollable(cx),
                on_glass: page.on_glass(cx),
                controls: page.controls(window, cx),
                page: page.render(window, cx).into_any_element(),
            })
        }

        let Shown {
            page,
            controls,
            scrollable,
            on_glass,
        } = match self {
            LauncherPage::Quickplay(entity) => process(entity, window, cx),
            LauncherPage::Instances(entity) => process(entity, window, cx),
            LauncherPage::Skins(entity) => process(entity, window, cx),
            LauncherPage::SkinEditor(entity) => process(entity, window, cx),
            LauncherPage::Capes(entity) => process(entity, window, cx),
            LauncherPage::Modrinth(entity) => process(entity, window, cx),
            LauncherPage::Curseforge(entity) => process(entity, window, cx),
            LauncherPage::Import(entity) => process(entity, window, cx),
            LauncherPage::Syncing(entity) => process(entity, window, cx),
            LauncherPage::ModrinthProject(entity) => process(entity, window, cx),
            LauncherPage::CurseforgeProject(entity) => process(entity, window, cx),
            LauncherPage::InstancePage(entity) => process(entity, window, cx),
            LauncherPage::Servers(entity) => process(entity, window, cx),
            LauncherPage::Horizon(entity) => process(entity, window, cx),
            LauncherPage::HorizonInstance(entity) => process(entity, window, cx),
            LauncherPage::HorizonServer(entity) => process(entity, window, cx),
            LauncherPage::HorizonDiscover(entity) => process(entity, window, cx),
            LauncherPage::HytaleInstances(entity) => process(entity, window, cx),
            LauncherPage::HytaleServers(entity) => process(entity, window, cx),
            LauncherPage::HytaleServerPage(entity) => process(entity, window, cx),
            LauncherPage::HytaleBrowse(entity) => process(entity, window, cx),
            LauncherPage::ServerPage(entity) => process(entity, window, cx),
            LauncherPage::Changelog(entity) => process(entity, window, cx),
            LauncherPage::Settings(_) => unreachable!(),
        };

        let config = InterfaceConfig::get(cx);
        let route = config.main_page.clone();
        let path = PagePath::new(ui.data.clone(), route.clone(), config.page_path.clone());
        let has_path = !config.page_path.is_empty();
        // The new look has the pages of a game in the title bar, and what's on one of them below that.
        // In the classic one, the sidebar has the pages.
        let navigation = (!config.workspace.classic_look).then(|| {
            let sidebar = SidebarLayout::restored_width(config.sidebar_width);
            // The window's buttons are to the right of it, and maybe one to update
            let buttons = if ui.update.is_some() { 260.0 } else { 140.0 };
            let width = window.viewport_size().width - px(sidebar + buttons);
            sidebar::Navigation::new(&route, width, window, cx)
        });
        let (content, compact, toolbar) = match navigation.flatten() {
            Some(sidebar::Navigation { tabs, compact }) => {
                let path = has_path.then(|| path.into_any_element());
                let parts = [path, controls, discover_selector(&route, cx)];
                let parts: Vec<_> = parts.into_iter().flatten().collect();
                let toolbar = (!parts.is_empty()).then(|| toolbar(parts, on_glass, cx));
                (vec![tabs], compact, toolbar)
            },
            None => {
                let path = div().overflow_hidden().pr_8().child(path).into_any_element();
                let controls =
                    controls.map(|controls| div().flex_1().min_w_0().pr_2().child(controls).into_any_element());
                (std::iter::once(path).chain(controls).collect(), false, None)
            },
        };
        let title_bar = MainTitleBar {
            content,
            compact,
            update: ui.update.clone(),
            data: ui.data.clone(),
        };

        v_flex()
            .size_full()
            .child(title_bar)
            .children(toolbar)
            .child(v_flex().flex_1().min_h_0().w_full().overflow_hidden().child(if scrollable {
                v_flex().size_full().overflow_y_scrollbar().child(page).into_any_element()
            } else {
                page
            }))
            .into_any_element()
    }
}

impl LauncherUI {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut recent_instances: Vec<_> = data
            .instances
            .read(cx)
            .entries
            .values()
            .filter_map(|entry| {
                let entry = entry.read(cx).clone();
                if entry.is_recent() { Some(entry) } else { None }
            })
            .collect();
        recent_instances.sort_by_key(|entry| std::cmp::Reverse(entry.playtime.last_played_unix_ms));
        let recent_instances = recent_instances.into_iter().take(3).collect();

        let _instance_added_subscription =
            cx.subscribe::<_, InstanceAddedEvent>(&data.instances, |this, _, event, cx| {
                if !event.instance.is_recent() {
                    return;
                }
                let rank = this
                    .recent_instances
                    .iter()
                    .position(|entry| entry.playtime.last_played_unix_ms <= event.instance.playtime.last_played_unix_ms)
                    .unwrap_or(this.recent_instances.len());
                if rank < this.recent_instances.capacity() {
                    if this.recent_instances.is_full() {
                        this.recent_instances.pop();
                    }
                    let _ = this.recent_instances.insert(rank, event.instance.clone());
                }
                cx.notify();
            });
        let _instance_modified_subscription =
            cx.subscribe_in::<_, InstanceModifiedEvent>(&data.instances, window, |this, _, event, window, cx| {
                if let Some(existing) =
                    this.recent_instances.iter_mut().find(|instance| instance.id == event.instance.id)
                {
                    *existing = event.instance.clone();
                    cx.notify();
                }
                if let LauncherPage::InstancePage(page) = &this.page
                    && page.read(cx).instance.read(cx).id == event.instance.id
                {
                    let page_path = InterfaceConfig::get_mut(cx).page_path.clone();
                    this.switch_page(
                        PageType::InstancePage {
                            name: event.instance.name.clone(),
                        },
                        &*page_path,
                        window,
                        cx,
                    );
                }
                if let LauncherPage::ServerPage(page) = &this.page
                    && page.read(cx).instance.read(cx).id == event.instance.id
                    && InterfaceConfig::get(cx).main_page
                        != (PageType::ServerPage {
                            name: event.instance.name.clone(),
                        })
                {
                    this.switch_page(
                        PageType::ServerPage {
                            name: event.instance.name.clone(),
                        },
                        &[PageType::Servers],
                        window,
                        cx,
                    );
                }
                cx.notify();
            });
        let _instance_removed_subscription =
            cx.subscribe_in::<_, InstanceRemovedEvent>(&data.instances, window, |this, _, event, window, cx| {
                this.recent_instances.retain(|entry| entry.id != event.id);

                if let LauncherPage::InstancePage(page) = &this.page
                    && page.read(cx).instance.read(cx).id == event.id
                {
                    this.switch_page(PageType::Instances, &[], window, cx);
                }
                if let LauncherPage::ServerPage(page) = &this.page
                    && page.read(cx).instance.read(cx).id == event.id
                {
                    this.switch_page(PageType::Servers, &[], window, cx);
                }
                cx.notify();
            });
        let _instance_moved_to_top_subscription =
            cx.subscribe::<_, InstanceMovedToTopEvent>(&data.instances, |this, _, event, cx| {
                if !event.instance.is_regular_instance() {
                    return;
                }
                this.recent_instances.retain(|entry| entry.id != event.instance.id);
                if this.recent_instances.is_full() {
                    this.recent_instances.pop();
                }
                let _ = this.recent_instances.insert(0, event.instance.clone());
                cx.notify();
            });

        // A release published since the last periodic check should show as soon as someone looks
        // at the launcher, whatever games or servers are running at the time
        data.backend_handle.send(MessageToBackend::CheckForUpdates);
        let _window_activation_subscription = cx.observe_window_activation(window, |this, window, _| {
            if window.is_window_active() {
                this.data.backend_handle.send(MessageToBackend::CheckForUpdates);
            }
        });

        // A Hytale server's page follows it by id: a rename changes the route under it, and a
        // server that's gone takes the page back to the list
        let _hytale_servers_subscription = cx.observe_in(&data.hytale_servers, window, |this, servers, window, cx| {
            let LauncherPage::HytaleServerPage(page) = &this.page else {
                return;
            };
            let id = page.read(cx).id;
            let name = servers.read(cx).get(id).map(|server| SharedString::from(server.name.to_string()));
            match name {
                Some(name) => {
                    let config = InterfaceConfig::get_mut(cx);
                    let route = PageType::HytaleServerPage { name };
                    if config.main_page != route {
                        config.main_page = route;
                        cx.notify();
                    }
                },
                None => this.switch_page(
                    PageType::Hytale {
                        page: WorkspacePage::Servers,
                    },
                    &[],
                    window,
                    cx,
                ),
            }
        });

        // The account button shows who's signed in to Hytale
        let _hytale_account_subscription = cx.observe(&data.hytale_account, |_, _, cx| cx.notify());

        request_preset_instances(data, cx);

        let config = InterfaceConfig::get(cx);

        let sidebar_state = ResizePanelState::new(
            px(SidebarLayout::restored_width(config.sidebar_width)),
            px(SidebarLayout::EXPANDED_WIDTH),
            px(SidebarLayout::MAX_WIDTH),
        )
        .snap_point(px(SidebarLayout::RAIL_WIDTH))
        .fixed_width()
        .on_resize(|width, _, cx| {
            InterfaceConfig::get_mut(cx).sidebar_width = width.as_f32();
        });

        let mut main_page = config.main_page.clone();
        let mut original_page_path = config.page_path.clone();
        let effective = workspace_route(&main_page, config);
        if effective != main_page || main_page == PageType::Instances {
            main_page = effective;
            original_page_path = [].into();
        }
        let config = InterfaceConfig::get_mut(cx);
        config.main_page = main_page.clone();
        config.page_path = original_page_path.clone();
        config.workspace.record_route(&main_page);

        let mut pending_page = None;

        let page = match Self::create_page(&data, main_page.clone(), &original_page_path, window, cx) {
            Ok(page) => page,
            Err(page_type) => {
                pending_page = Some((main_page, original_page_path));

                let config = InterfaceConfig::get_mut(cx);
                config.main_page = page_type.clone();
                config.page_path = [].into();
                Self::create_page(&data, page_type, &[], window, cx).unwrap()
            },
        };

        Self {
            data: data.clone(),
            page,
            // Keep an available update visible if the main window was closed while a server
            // kept the launcher process running.
            update: crate::modals::update_prompt::pending_update(cx),
            sidebar_state,
            recent_instances,
            page_history_backwards: VecDeque::with_capacity(32),
            page_history_forwards: Vec::new(),
            previous_pages: FxHashMap::default(),
            pending_page,
            snow: cx.new(|_| SnowOverlay::default()),
            _instance_added_subscription,
            _instance_modified_subscription,
            _instance_removed_subscription,
            _instance_moved_to_top_subscription,
            _window_activation_subscription,
            _hytale_servers_subscription,
            _hytale_account_subscription,
            file_drag_active: false,
        }
    }

    fn create_page(
        data: &DataEntities,
        page: PageType,
        path: &[PageType],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LauncherPage, PageType> {
        let install_id = |name: &SharedString| {
            let kind = PageType::install_kind(path, name)?;
            Some(data.instances.read(cx).find_minecraft(name, kind, cx)?.id)
        };
        match page {
            PageType::Quickplay => Ok(LauncherPage::Quickplay(
                cx.new(|cx| QuickplayPage::new(GameId::Minecraft, data, window, cx)),
            )),
            PageType::Instances => Ok(LauncherPage::Instances(cx.new(|cx| InstancesPage::new(data, window, cx)))),
            PageType::Skins => Ok(LauncherPage::Skins(cx.new(|cx| SkinsPage::new(data, window, cx)))),
            PageType::Capes => Ok(LauncherPage::Capes(cx.new(|cx| CapesPage::new(data, window, cx)))),
            PageType::SkinEditor | PageType::CapeEditor | PageType::EarsEditor => {
                let kind = match page {
                    PageType::SkinEditor => Kind::Skin,
                    PageType::CapeEditor => Kind::Cape,
                    _ => Kind::Ears,
                };
                // Nothing's open after a restart
                let Some(session) = crate::skin_editor::session(kind, cx) else {
                    return Err(crate::skin_editor::pages(kind).1);
                };
                Ok(LauncherPage::SkinEditor(cx.new(|cx| SkinEditorPage::new(session, data, window, cx))))
            },
            PageType::Modrinth { installing_for } => {
                let installing_for = installing_for.as_ref().map(install_id);

                if let Some(None) = installing_for {
                    return Err(PageType::Modrinth { installing_for: None });
                }

                let page = cx.new(|cx| ModrinthSearchPage::new(installing_for.flatten(), data, window, cx));
                Ok(LauncherPage::Modrinth(page))
            },
            PageType::Curseforge { installing_for } => {
                let installing_for = installing_for.as_ref().map(install_id);

                if let Some(None) = installing_for {
                    return Err(PageType::Curseforge { installing_for: None });
                }

                let page = cx.new(|cx| CurseforgeSearchPage::new(installing_for.flatten(), data, window, cx));
                Ok(LauncherPage::Curseforge(page))
            },
            PageType::Import => Ok(LauncherPage::Import(cx.new(|cx| ImportPage::new(data, window, cx)))),
            PageType::Syncing => Ok(LauncherPage::Syncing(cx.new(|cx| SyncingPage::new(data, window, cx)))),
            PageType::ModrinthProject {
                project_id,
                install_for,
                project_title,
            } => {
                let install_for_id = install_for.as_ref().map(install_id);

                if let Some(None) = install_for_id {
                    return Err(PageType::ModrinthProject {
                        project_id,
                        install_for: None,
                        project_title,
                    });
                }

                let project_id = project_id.clone();
                let page =
                    cx.new(|cx| ModrinthProjectPage::new(project_id, install_for_id.flatten(), data, window, cx));
                Ok(LauncherPage::ModrinthProject(page))
            },
            PageType::CurseforgeProject {
                project_id,
                install_for,
                project_title,
            } => {
                let install_for_id = install_for.as_ref().map(install_id);

                if let Some(None) = install_for_id {
                    return Err(PageType::CurseforgeProject {
                        project_id,
                        install_for: None,
                        project_title,
                    });
                }

                let page = cx.new(|cx| {
                    crate::pages::curseforge_project_page::CurseforgeProjectPage::new(
                        project_id,
                        install_for_id.flatten(),
                        data,
                        window,
                        cx,
                    )
                });
                Ok(LauncherPage::CurseforgeProject(page))
            },
            PageType::InstancePage { .. } => {
                let Some(entry) = page.minecraft_entry(data, cx) else {
                    return Err(PageType::Instances);
                };

                let id = entry.id;
                Ok(LauncherPage::InstancePage(cx.new(|cx| InstancePage::new(id, data, window, cx))))
            },
            PageType::Servers => Ok(LauncherPage::Servers(cx.new(|cx| ServersPage::new(data, window, cx)))),
            PageType::Horizon {
                page: WorkspacePage::Quickplay,
            } => Ok(LauncherPage::Quickplay(
                cx.new(|cx| QuickplayPage::new(GameId::Horizon, data, window, cx)),
            )),
            PageType::Horizon {
                page: WorkspacePage::Discover,
            } => Ok(LauncherPage::HorizonDiscover(
                cx.new(|cx| crate::pages::horizon::discover::HorizonDiscoverPage::new(data, window, cx)),
            )),
            PageType::Horizon { page } => {
                use crate::pages::horizon::list::{HorizonListPage, ListKind};
                let kind = match page {
                    WorkspacePage::Servers => ListKind::Servers,
                    _ => ListKind::Instances,
                };
                Ok(LauncherPage::Horizon(cx.new(|cx| HorizonListPage::new(kind, data, window, cx))))
            },
            PageType::HorizonInstance { id } => {
                use crate::pages::horizon::instance::HorizonInstancePage;
                Ok(LauncherPage::HorizonInstance(cx.new(|cx| HorizonInstancePage::new(id, data, window, cx))))
            },
            PageType::HorizonServer { dir } => {
                use crate::pages::horizon::server::HorizonServerPage;
                Ok(LauncherPage::HorizonServer(cx.new(|cx| HorizonServerPage::new(dir, data, window, cx))))
            },
            PageType::Hytale {
                page: WorkspacePage::Servers,
            } => Ok(LauncherPage::HytaleServers(
                cx.new(|cx| crate::pages::hytale_servers_page::HytaleServersPage::new(data, window, cx)),
            )),
            PageType::Hytale {
                page: WorkspacePage::Quickplay,
            } => Ok(LauncherPage::Quickplay(cx.new(|cx| QuickplayPage::new(GameId::Hytale, data, window, cx)))),
            PageType::Hytale {
                page: WorkspacePage::Discover,
            } => {
                let source = match InterfaceConfig::get(cx).workspace.provider(GameId::Hytale) {
                    DiscoverProvider::Modtale => HytaleContentSource::Modtale,
                    _ => HytaleContentSource::Curseforge,
                };
                Ok(LauncherPage::HytaleBrowse(cx.new(|cx| {
                    crate::pages::hytale_server::browse_page::HytaleBrowsePage::new(None, source, data, window, cx)
                })))
            },
            PageType::Hytale { .. } => {
                Ok(LauncherPage::HytaleInstances(cx.new(|cx| {
                    crate::pages::hytale_instances_page::HytaleInstancesPage::new(data, window, cx)
                })))
            },
            PageType::HytaleServerPage { ref name } => {
                let servers = data.hytale_servers.read(cx);
                let Some(id) = servers.servers.iter().find(|server| *server.name == **name).map(|server| server.id)
                else {
                    return Err(PageType::Hytale {
                        page: WorkspacePage::Servers,
                    });
                };
                Ok(LauncherPage::HytaleServerPage(cx.new(|cx| {
                    crate::pages::hytale_server::server_page::HytaleServerPage::new(id, data, window, cx)
                })))
            },
            PageType::HytaleBrowse { ref server, source } => {
                let servers = data.hytale_servers.read(cx);
                let Some(id) = servers.servers.iter().find(|entry| *entry.name == **server).map(|entry| entry.id)
                else {
                    return Err(PageType::Hytale {
                        page: WorkspacePage::Servers,
                    });
                };
                Ok(LauncherPage::HytaleBrowse(cx.new(|cx| {
                    crate::pages::hytale_server::browse_page::HytaleBrowsePage::new(Some(id), source, data, window, cx)
                })))
            },
            PageType::ServerPage { .. } => {
                let Some(entry) = page.minecraft_entry(data, cx) else {
                    return Err(PageType::Servers);
                };

                let id = entry.id;
                Ok(LauncherPage::ServerPage(cx.new(|cx| ServerPage::new(id, data, window, cx))))
            },
            PageType::Changelog => Ok(LauncherPage::Changelog(cx.new(|cx| ChangelogPage::new(data, window, cx)))),
            PageType::Settings => {
                Ok(LauncherPage::Settings(crate::settings::SettingsRoot::new_embedded(data, window, cx)))
            },
        }
    }

    pub fn switch_page(&mut self, page: PageType, page_path: &[PageType], window: &mut Window, cx: &mut Context<Self>) {
        let page_path: Arc<[PageType]> = page_path.into();

        let config = InterfaceConfig::get(cx);
        if config.main_page == page {
            return;
        }

        self.page_history_forwards.clear();
        if self.page_history_backwards.len() >= 32 {
            self.page_history_backwards.pop_back();
        }
        self.page_history_backwards
            .push_front((config.main_page.clone(), config.page_path.clone()));

        self.switch_page_without_history(page, page_path, window, cx);
    }

    fn switch_page_without_history(
        &mut self,
        page: PageType,
        page_path: Arc<[PageType]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_page = None;

        let config = InterfaceConfig::get_mut(cx);
        let effective_page = workspace_route(&page, config);
        let page_path = if page == effective_page { page_path } else { [].into() };
        let page = effective_page;
        let previous_page_type = std::mem::replace(&mut config.main_page, page.clone());
        config.page_path = page_path.clone();
        config.workspace.record_route(&page);

        if let Some(previous_page) = self.previous_pages.remove(&page) {
            self.page = previous_page;
            self.previous_pages.retain(|k, _| page_path.contains(k));
            cx.notify();
            return;
        }

        // Quickplay is one page for every game: switching game keeps it, and its background and
        // skin carry on moving rather than starting over
        if let Some(game) = quickplay_game(&page)
            && let LauncherPage::Quickplay(quickplay) = &self.page
        {
            quickplay.update(cx, |quickplay, cx| quickplay.set_game(game, cx));
            self.previous_pages.retain(|k, _| page_path.contains(k));
            cx.notify();
            return;
        }

        match Self::create_page(&self.data, page, &page_path, window, cx) {
            Ok(page) => {
                let previous_page = std::mem::replace(&mut self.page, page);
                if page_path.contains(&previous_page_type) {
                    self.previous_pages.insert(previous_page_type, previous_page);
                }
                self.previous_pages.retain(|k, _| page_path.contains(k));
            },
            Err(fallback) => {
                let config = InterfaceConfig::get_mut(cx);
                config.main_page = fallback.clone();
                config.page_path = [].into();
                config.workspace.record_route(&fallback);
                self.previous_pages.clear();
                self.page = Self::create_page(&self.data, fallback, &[], window, cx).unwrap();
            },
        }

        cx.notify();
    }

    /// Goes back a page, or to the first page when there's nothing to go back to, as after a
    /// restart.
    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.page_history_backwards.is_empty() {
            self.nav_backwards(window, cx);
            return;
        }
        let config = InterfaceConfig::get(cx);
        let page = config.workspace.target(
            config.workspace.active_game(&config.main_page),
            Some(if config.show_quickplay_page {
                WorkspacePage::Quickplay
            } else {
                WorkspacePage::Instances
            }),
            config.show_quickplay_page,
            !config.hide_skins,
        );
        self.switch_page(page, &[], window, cx);
    }

    pub fn nav_backwards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((page, page_path)) = self.page_history_backwards.pop_front() else {
            return;
        };

        let config = InterfaceConfig::get(cx);
        self.page_history_forwards.push((config.main_page.clone(), config.page_path.clone()));

        self.switch_page_without_history(page, page_path, window, cx);
    }

    pub fn nav_forwards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((page, page_path)) = self.page_history_forwards.pop() else {
            return;
        };

        let config = InterfaceConfig::get(cx);
        self.page_history_backwards
            .push_front((config.main_page.clone(), config.page_path.clone()));

        self.switch_page_without_history(page, page_path, window, cx);
    }
}

impl Render for LauncherUI {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(pending_page) = self.pending_page.clone() {
            if let Ok(page) = Self::create_page(&self.data, pending_page.0.clone(), &pending_page.1, window, cx) {
                self.pending_page = None;
                self.previous_pages.clear();
                self.page_history_forwards.clear();
                self.page_history_backwards.clear();

                let config = InterfaceConfig::get_mut(cx);
                config.main_page = pending_page.0.clone();
                config.page_path = pending_page.1.clone();
                config.workspace.record_route(&pending_page.0);

                self.page = page;
            }
        }

        let config = InterfaceConfig::get(cx);
        let effective = workspace_route(&config.main_page, config);
        if effective != config.main_page {
            self.switch_page_without_history(effective, [].into(), window, cx);
        }
        let config = InterfaceConfig::get(cx);
        let game = config.workspace.active_game(&config.main_page);
        let classic_look = config.workspace.classic_look;
        let layout = SidebarLayout::from_width(self.sidebar_state.width().as_f32());
        let iconized_sidebar = layout != SidebarLayout::Expanded;
        let sidebar_pages = if classic_look {
            self.classic_sidebar_navigation(iconized_sidebar, window, cx)
        } else {
            self.sidebar_navigation(layout, window, cx)
        };

        let account_button = match account_provider(game) {
            Some(AccountProvider::Microsoft) => {
                let accounts = self.data.accounts.read(cx);
                let (account_head, account_name) = if let Some(account) = &accounts.selected_account {
                    let account_name = account.username(InterfaceConfig::get(cx).hide_usernames);
                    let hide_skins = InterfaceConfig::get(cx).hide_skins;

                    let head = if hide_skins {
                        png_render_cache::embedded_image("images/hidden_head.png")
                    } else if let Some(head) = &account.head {
                        let resize = png_render_cache::ImageTransformation::Resize { width: 32, height: 32 };
                        png_render_cache::render_with_transform(head.clone(), resize, cx)
                    } else {
                        png_render_cache::embedded_image("images/default_head.png")
                    };
                    (head, account_name)
                } else {
                    (png_render_cache::embedded_image("images/default_head.png"), t::account::none().into())
                };

                h_flex()
                    .id("account-button")
                    .flex_1()
                    .p_2()
                    .max_w_full()
                    .gap_2()
                    .justify_center()
                    .text_size(rems(0.9375))
                    .line_height(rems(1.0))
                    .rounded(cx.theme().radius)
                    .hover(|this| this.bg(cx.theme().sidebar_accent).text_color(cx.theme().sidebar_accent_foreground))
                    .child(account_head.size_8().min_w_8().min_h_8())
                    .when(!iconized_sidebar, |this| this.child(ShrinkingText::new(account_name)))
                    .on_click({
                        let data = self.data.clone();
                        move |_, window, cx| {
                            if data.accounts.read(cx).accounts.is_empty() {
                                crate::root::start_new_account_login(&data.backend_handle, window, cx);
                                return;
                            }

                            let build = crate::modals::accounts::build_accounts_sheet(&data, window, cx);
                            window.open_sheet_at(gpui_component::Placement::Left, cx, build);
                        }
                    })
                    .into_any_element()
            },
            Some(AccountProvider::HytaleConnect) => {
                let profile = self.data.hytale_account.read(cx).state.profile.clone();
                let button = Button::new("hytale-account").ghost().icon(PandoraIcon::CircleUser);
                match profile {
                    Some(profile) => {
                        let username = redact_username(&profile.username, InterfaceConfig::get(cx).hide_usernames);
                        let backend_handle = self.data.backend_handle.clone();
                        button
                            .tooltip(t::workspace::hytale_account())
                            .when(!iconized_sidebar, |button| button.label(username.clone()))
                            .dropdown_menu(move |menu, _, _| {
                                let backend_handle = backend_handle.clone();
                                menu.item(
                                    PopupMenuItem::new(SharedString::from(t::hytale::account::linked(&username)))
                                        .disabled(true),
                                )
                                .item(
                                    PopupMenuItem::new(t::hytale::account::remove()).on_click(move |_, _, _| {
                                        backend_handle.send(MessageToBackend::SignOutHytale);
                                    }),
                                )
                            })
                            .into_any_element()
                    },
                    None => {
                        let data = self.data.clone();
                        button
                            .tooltip(t::hytale::account::add())
                            .when(!iconized_sidebar, |button| button.label(t::hytale::account::add()))
                            .on_click(move |_, window, cx| {
                                crate::modals::hytale_sign_in::open_hytale_sign_in(&data, window, cx);
                            })
                            .into_any_element()
                    },
                }
            },
            None => div().into_any_element(),
        };

        let settings_button = div()
            .id("settings-button")
            .tooltip(move |window, cx| Tooltip::new(t::settings::title()).build(window, cx))
            .p_2()
            .rounded(cx.theme().radius)
            .hover(|this| this.bg(cx.theme().sidebar_accent).text_color(cx.theme().sidebar_accent_foreground))
            .child(PandoraIcon::Settings)
            .on_click({
                let data = self.data.clone();
                move |_, window, cx| {
                    crate::settings::open_settings_window(window, &data, cx);
                }
            });
        let bug_report_button = div()
            .id("bug-report-button")
            .p_2()
            .rounded(cx.theme().radius)
            .hover(|this| this.bg(cx.theme().sidebar_accent).text_color(cx.theme().sidebar_accent_foreground))
            .child(PandoraIcon::Bug)
            .tooltip(move |window, cx| Tooltip::new(t::system::report_bug()).build(window, cx))
            .on_click({
                move |_, window, cx| {
                    open_bug_report_url(window, cx);
                }
            });
        let discord_invite = option_env!("DISCORD_INVITE").unwrap_or("https://discord.gg/D6CeVTtJpF");
        let discord_button = div()
            .id("discord-button")
            .p_2()
            .rounded(cx.theme().radius)
            .hover(|this| this.bg(cx.theme().sidebar_accent).text_color(cx.theme().sidebar_accent_foreground))
            .child(PandoraIcon::Discord)
            .tooltip(move |window, cx| Tooltip::new(t::system::join_discord()).build(window, cx))
            .on_click({
                move |_, _, cx| {
                    cx.open_url(discord_invite);
                }
            });

        let header_drag_state =
            window.use_keyed_state("sidebar-header-drag-state", cx, |_, _| TitleBarState::default());
        let header = h_flex()
            .id("sidebar-header")
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down_out(window.listener_for(&header_drag_state, |state, _, _, _| {
                state.should_move = false;
            }))
            .when(cfg!(target_os = "linux"), |this| {
                this.on_double_click(|_, window, _| window.zoom_window())
            })
            .when(cfg!(target_os = "macos"), |this| {
                this.on_double_click(|_, window, _| window.titlebar_double_click())
            })
            .on_mouse_down(
                MouseButton::Left,
                window.listener_for(&header_drag_state, |state, _, _, _| {
                    state.should_move = true;
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                window.listener_for(&header_drag_state, |state, _, _, _| {
                    state.should_move = false;
                }),
            )
            .on_mouse_move(window.listener_for(&header_drag_state, |state, _, window, _| {
                if state.should_move {
                    state.should_move = false;
                    window.start_window_move();
                }
            }))
            .when_else(cfg!(target_os = "macos"), |this| this.pt(px(41.0)), |this| this.pt(px(14.0)))
            .px_5()
            .pb_2()
            .gap_2()
            .w_full()
            .justify_center()
            .text_size(rems(0.9375))
            .child(Icon::new(PandoraIcon::Pandora).size_8().min_w_8().min_h_8())
            .when(!iconized_sidebar, |this| {
                // Stretched so the enhanced label spans the app name's width and can centre
                // under it, while the app name itself stays where it was
                this.child(v_flex().items_stretch().child(div().child(t::common::app_name())).child(enhanced_label()))
            });
        let footer_buttons = h_flex()
            .when(iconized_sidebar, |this| this.flex_col())
            .child(settings_button)
            .child(bug_report_button)
            .when(!discord_invite.is_empty(), |this| this.child(discord_button));
        let footer = v_flex()
            .pb_2()
            .px_2()
            .items_center()
            .min_w_full()
            .max_w_full()
            .w_full()
            .when(!classic_look, |this| this.pt_1().border_t_1().border_color(cx.theme().border))
            .child(footer_buttons)
            .child(account_button);
        let sidebar = v_flex()
            .size_full()
            .min_size_full()
            .max_size_full()
            .relative()
            .child(glass(cx.theme().sidebar))
            .text_color(cx.theme().sidebar_foreground)
            .child(header)
            .child(sidebar_pages)
            .child(footer);

        let snow = InterfaceConfig::get(cx).snow_effect;

        // A drag that ended or left the window leaves nothing to say it did, so the hint goes as
        // soon as there's no drag
        if !cx.has_active_drag() {
            self.file_drag_active = false;
            crate::component::file_drop::set_over_content(false, window, cx);
        }
        let show_drop_hint =
            cx.has_active_drag() && self.file_drag_active && !crate::component::file_drop::is_over_content(cx);

        div()
            .id("launcher-root")
            .relative()
            .size_full()
            .on_drag_move(cx.listener(|this, _: &DragMoveEvent<ExternalPaths>, _, cx| {
                if !this.file_drag_active {
                    this.file_drag_active = true;
                    cx.notify();
                }
            }))
            // Files dropped anywhere but an instance's content: which instance or server is asked
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.file_drag_active = false;
                cx.notify();
                let request = crate::modals::drop_install::DropRequest {
                    files: paths.paths().to_vec(),
                    target: None,
                    fallback_folder: None,
                };
                crate::modals::drop_install::handle_drop(request, &this.data, window, cx);
            }))
            .child(ResizePanel::new(
                &self.sidebar_state,
                sidebar,
                self.page.clone().render(&self, window, cx),
            ))
            .when(snow, |this| this.child(self.snow.clone()))
            .when(show_drop_hint, |this| {
                this.child(div().absolute().top_0().left_0().size_full().p_4().child(
                    crate::component::file_drop::drop_overlay(
                        "file-drop-anywhere",
                        t::instance::content::drop::anywhere().into(),
                        cx,
                    ),
                ))
            })
    }
}

/// Validates stored routes and routes requested after changing the sidebar settings.
fn workspace_route(route: &PageType, config: &InterfaceConfig) -> PageType {
    if *route == PageType::Quickplay && !config.show_quickplay_page {
        return PageType::Instances;
    }
    let Some((game, page)) = route.workspace().filter(|(game, _)| *game != GameId::Minecraft) else {
        return route.clone();
    };
    let target = |game, page| {
        let navigation = &config.workspace;
        navigation.target(game, Some(page), config.show_quickplay_page, !config.hide_skins)
    };
    if !config.workspace.visible(game) {
        // The same page for the game that's always there
        target(GameId::Minecraft, page)
    } else if !page.supported(game) || (page == WorkspacePage::Quickplay && !config.show_quickplay_page) {
        target(game, WorkspacePage::Instances)
    } else {
        route.clone()
    }
}

/// The game a Quickplay route shows, if `route` is one.
fn quickplay_game(route: &PageType) -> Option<GameId> {
    match route {
        PageType::Quickplay => Some(GameId::Minecraft),
        PageType::Hytale {
            page: WorkspacePage::Quickplay,
        } => Some(GameId::Hytale),
        PageType::Horizon {
            page: WorkspacePage::Quickplay,
        } => Some(GameId::Horizon),
        _ => None,
    }
}

/// Which site Minecraft's Discover looks on. Other games' pages have their own choice of site.
/// What there is to do on a page, between the title bar and the page. Either is part of the glass
/// that the page is on, or like the page right on the background.
fn toolbar(parts: Vec<AnyElement>, on_glass: bool, cx: &App) -> impl IntoElement {
    h_flex()
        .relative()
        .w_full()
        .flex_shrink_0()
        .px_4()
        .gap_4()
        .overflow_hidden()
        .map(|this| {
            if on_glass {
                this.py_2().child(glass(cx.theme().background))
            } else {
                this.pt_3()
            }
        })
        .children(parts)
}

/// Where to discover content for Minecraft.
fn discover_selector(route: &PageType, cx: &App) -> Option<AnyElement> {
    let provider = match route {
        PageType::Modrinth { installing_for: None } => DiscoverProvider::Modrinth,
        PageType::Curseforge { installing_for: None } => DiscoverProvider::CurseForge,
        _ => return None,
    };
    let button =
        Button::new("discover-provider")
            .outline()
            .small()
            .label(provider.name())
            .tooltip(t::workspace::provider())
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                DiscoverProvider::for_game(GameId::Minecraft).iter().copied().fold(menu, |menu, choice| {
                    menu.item(PopupMenuItem::new(choice.name()).checked(choice == provider).on_click(
                        move |_, window, cx| crate::root::switch_page(choice.minecraft_route(), &[], window, cx),
                    ))
                })
            });
    let title = div().text_sm().text_color(cx.theme().muted_foreground).child(t::workspace::provider());
    Some(h_flex().gap_2().child(title).child(button).into_any_element())
}

/// Asks the backend for the Vanilla, Performance and Expanded instances the first time the
/// launcher starts, or on a later start if it couldn't set them up then.
///
/// Only a confirmed setup is remembered, and nothing ever asks again after that, so deleting the
/// instances or their group is permanent.
fn request_preset_instances(data: &DataEntities, cx: &mut Context<LauncherUI>) {
    static REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    if InterfaceConfig::get(cx).created_preset_instances || REQUESTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }

    let config = InterfaceConfig::get_mut(cx);
    // The group starts out closed, so the presets don't crowd out instances people made themselves
    config.instance_groups_closed.insert(schema::quickplay::GROUP_NAME.into());
    let legacy_preset = config.quickplay_preset;

    let (send, recv) = tokio::sync::oneshot::channel();
    data.backend_handle.send(MessageToBackend::CreatePresetInstances {
        legacy_preset,
        result: send,
    });

    cx.spawn(async move |_, cx| {
        if let Ok(true) = recv.await {
            cx.update(|cx| {
                InterfaceConfig::get_mut(cx).created_preset_instances = true;
                InterfaceConfig::force_save(cx);
            });
        }
    })
    .detach();
}

fn enhanced_label() -> impl IntoElement {
    const TOP: u32 = 0xf3f5f8;
    const BOTTOM: u32 = 0xa9b0bc;

    // Full width so the label can sit centred under the app name rather than hanging off
    // the left of it, which is where the wider of the two would otherwise put it
    let text = |color: u32| {
        div()
            .w_full()
            .text_size(px(9.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(color))
            .text_center()
            .child("ENHANCED")
    };

    div()
        .relative()
        .w_full()
        .mt(px(-8.0))
        .child(text(BOTTOM))
        .child(div().absolute().top_0().left_0().w_full().h(px(5.0)).overflow_hidden().child(text(TOP)))
}

fn open_bug_report_url(window: &mut Window, cx: &mut App) {
    let mut body = String::from(
        r#"## Description of bug
(Write here)

## Steps to reproduce
(Write here)

## This issue is unique
- [ ] I've searched the other issues and didn't see an issue describing the same bug

## Environment
"#,
    );

    use std::fmt::Write;
    _ = writeln!(&mut body, "Version: {}", option_env!("PANDORA_RELEASE_VERSION").unwrap_or("unknown"));
    _ = writeln!(&mut body, "Distributor: {}", option_env!("PANDORA_DISTRIBUTION").unwrap_or("unknown"));
    _ = writeln!(&mut body, "OS: {} ({})", std::env::consts::OS, std::env::consts::ARCH);

    if cfg!(target_os = "linux") {
        if let Ok(os_release) = std::fs::read_to_string("/etc/os-release") {
            for line in os_release.lines() {
                let line = line.trim_ascii().trim_matches('"');
                if let Some(name) = line.strip_prefix("NAME=") {
                    _ = writeln!(&mut body, "OS Name: {}", name.trim_matches('"'));
                } else if let Some(version) = line.strip_prefix("VERSION=") {
                    _ = writeln!(&mut body, "OS Version: {}", version.trim_matches('"'));
                }
            }
        }

        _ = writeln!(
            &mut body,
            "Desktop: {}",
            std::env::var_os("XDG_CURRENT_DESKTOP").unwrap_or_default().to_string_lossy()
        );

        if let Some(snap_name) = std::env::var_os("SNAP_NAME") {
            _ = writeln!(&mut body, "Snap: {}", snap_name.to_string_lossy());
        }
        if let Some(snap_name) = std::env::var_os("FLATPAK_ID") {
            _ = writeln!(&mut body, "Flatpak ID: {}", snap_name.to_string_lossy());
        }
        if bridge::launcher::current().kind == bridge::launcher::LauncherKind::AppImage {
            body.push_str("AppImage: true\n");
        }
    }

    let Some(github) = option_env!("GITHUB_REPOSITORY_URL") else {
        let mut notification: Notification = (
            NotificationType::Error,
            SharedString::from("Unable to report bug, GITHUB_REPOSITORY_URL was not set at compile time"),
        )
            .into();
        notification = notification.autohide(false);
        window.push_notification(notification, cx);
        return;
    };

    cx.open_url(&format!("{}/issues/new?body={}", github, urlencoding::encode(&body)));
}

#[cfg(test)]
mod workspace_route_tests {
    use super::{InterfaceConfig, PageType, WorkspacePage, workspace_route};

    #[test]
    fn minecraft_routes_keep_same_named_clients_and_servers_separate() {
        use schema::game::InstanceKind;

        let name = gpui::SharedString::from("Forge 1.7.10");
        for (page, kind) in [
            (PageType::InstancePage { name: name.clone() }, InstanceKind::Client),
            (PageType::ServerPage { name: name.clone() }, InstanceKind::DedicatedServer),
        ] {
            assert_eq!(page.minecraft_target(), Some((&name, kind)));
            for provider in [
                PageType::Modrinth {
                    installing_for: Some(name.clone()),
                },
                PageType::Curseforge {
                    installing_for: Some(name.clone()),
                },
            ] {
                let path = [page.clone(), provider];
                assert_eq!(PageType::install_kind(&path[..1], &name), Some(kind));
                assert_eq!(PageType::install_kind(&path, &name), Some(kind));
                assert_eq!(PageType::install_kind(&path, &"Other".into()), None);
            }
        }
        assert_eq!(PageType::install_kind(&[], &name), None);
    }

    #[test]
    fn validates_restored_hytale_routes_at_the_launcher_entry_point() {
        let mut config = InterfaceConfig::default();
        let server_page = PageType::HytaleServerPage { name: "Lobby".into() };
        config.workspace.classic_look = true;
        // In the classic look, Hytale's pages are Minecraft's
        assert_eq!(workspace_route(&server_page, &config), PageType::Servers);
        assert_eq!(
            workspace_route(
                &PageType::Hytale {
                    page: WorkspacePage::Quickplay
                },
                &config
            ),
            PageType::Quickplay,
        );

        config.workspace.classic_look = false;
        assert_eq!(workspace_route(&server_page, &config), server_page);
        assert_eq!(
            workspace_route(
                &PageType::Hytale {
                    page: WorkspacePage::Skins
                },
                &config
            ),
            PageType::Hytale {
                page: WorkspacePage::Instances
            },
        );
        config.workspace.show_hytale = false;
        assert_eq!(
            workspace_route(
                &PageType::Hytale {
                    page: WorkspacePage::Servers
                },
                &config
            ),
            PageType::Servers,
        );
    }

    #[test]
    fn hidden_horizon_pages_go_to_the_page_that_stands_in_for_them() {
        let horizon = |page| PageType::Horizon { page };
        let mut config = InterfaceConfig::default();
        config.workspace.show_horizon = false;
        assert_eq!(workspace_route(&horizon(WorkspacePage::Quickplay), &config), PageType::Quickplay);
        assert_eq!(workspace_route(&horizon(WorkspacePage::Servers), &config), PageType::Servers);

        config.workspace.show_horizon = true;
        for page in [
            WorkspacePage::Quickplay,
            WorkspacePage::Servers,
            WorkspacePage::Discover,
        ] {
            assert_eq!(workspace_route(&horizon(page), &config), horizon(page));
        }
        let instances = horizon(WorkspacePage::Instances);
        assert_eq!(workspace_route(&horizon(WorkspacePage::Capes), &config), instances);
        config.show_quickplay_page = false;
        assert_eq!(workspace_route(&horizon(WorkspacePage::Quickplay), &config), instances);
        assert_eq!(workspace_route(&PageType::Quickplay, &config), PageType::Instances);
    }
}
