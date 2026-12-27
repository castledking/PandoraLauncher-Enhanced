//! Finding Hytale mods on CurseForge and Modtale, laid out like Minecraft's CurseForge page: filters
//! down the side, results beside them. Installing puts the project's file for a server's version
//! straight in that server's `mods` folder. The page is either for one server, opened from its Mods
//! tab, or the workspace's Discover page, where the server is picked.

use std::{ops::Range, sync::Arc, time::Duration};

use bridge::{
    hytale::{
        HytaleContentHit, HytaleContentKind, HytaleContentQuery, HytaleContentSort, HytaleContentSource,
        HytaleModChange, HytaleModList, HytaleServerId, HytaleServerSummary,
    },
    message::MessageToBackend,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Selectable, Sizable,
    button::{Button, ButtonGroup, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    scroll::{ScrollableElement, Scrollbar},
    skeleton::Skeleton,
    v_flex,
};
use rustc_hash::FxHashSet;
use schema::game::GameId;

use crate::{
    component::error_alert::ErrorAlert,
    entity::DataEntities,
    format_downloads,
    icon::PandoraIcon,
    interface_config::{HytaleAddSource, InterfaceConfig},
    pages::{
        hytale_servers_page::{open_add_dialog, server_busy},
        page::Page,
    },
    ui::PageType,
    workspace::DiscoverProvider,
};

/// CurseForge serves no results past this many.
const CURSEFORGE_RESULT_LIMIT: u64 = 10_000;
const SORTS: [HytaleContentSort; 4] = [
    HytaleContentSort::Relevance,
    HytaleContentSort::Downloads,
    HytaleContentSort::Updated,
    HytaleContentSort::Newest,
];

fn sort_name(sort: HytaleContentSort) -> &'static str {
    match sort {
        HytaleContentSort::Relevance => t::modrinth::sort::relevance(),
        HytaleContentSort::Downloads => t::modrinth::sort::downloads(),
        HytaleContentSort::Updated => t::modrinth::sort::updated(),
        HytaleContentSort::Newest => t::modrinth::sort::newest(),
    }
}

fn kind_name(source: HytaleContentSource, kind: HytaleContentKind) -> &'static str {
    match (source, kind) {
        (HytaleContentSource::Curseforge, HytaleContentKind::Mods) => t::hytale::browse::kind_mods(),
        (_, HytaleContentKind::Mods) => t::hytale::browse::kind_plugins(),
        (_, HytaleContentKind::DataPacks) => t::hytale::browse::kind_data_packs(),
        (_, HytaleContentKind::ArtPacks) => t::hytale::browse::kind_art_packs(),
    }
}

pub fn source_title(source: HytaleContentSource) -> &'static str {
    match source {
        HytaleContentSource::Curseforge => t::instance::content::install::from_curseforge(),
        HytaleContentSource::Modtale => t::hytale::mods::from_modtale(),
    }
}

type ProjectKey = (HytaleContentSource, Arc<str>);

pub struct HytaleBrowsePage {
    data: DataEntities,
    /// Whether the server is picked on the page, rather than being the one it was opened for.
    discover: bool,
    server: Option<HytaleServerId>,
    source: HytaleContentSource,
    kind: HytaleContentKind,
    sort: HytaleContentSort,
    search: Entity<InputState>,
    last_search: Arc<str>,
    hits: Vec<HytaleContentHit>,
    total: u64,
    /// The next page of results to ask for. 0 until the first arrives.
    next_page: u32,
    /// The last page was short, so there's nothing more.
    exhausted: bool,
    loading: bool,
    /// Counts searches, so a late answer to an old one is dropped.
    generation: u64,
    search_error: Option<SharedString>,
    /// The projects the server has mods from.
    installed: FxHashSet<ProjectKey>,
    installing: Option<ProjectKey>,
    install_error: Option<SharedString>,
    scroll_handle: UniformListScrollHandle,
    image_cache: Entity<RetainAllImageCache>,
    _debounce_task: Task<()>,
    _search_task: Task<()>,
    _install_task: Task<()>,
    _mods_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl HytaleBrowsePage {
    pub fn new(
        server: Option<HytaleServerId>,
        source: HytaleContentSource,
        data: &DataEntities,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t::instance::content::search::mod_())
                .clean_on_escape()
        });
        let subscriptions = vec![
            cx.subscribe(&search, Self::on_search_event),
            cx.observe(&data.hytale_servers, |page, _, cx| {
                page.pick_server(cx);
                cx.notify();
            }),
        ];
        let mut this = Self {
            data: data.clone(),
            discover: server.is_none(),
            server,
            source,
            kind: HytaleContentKind::Mods,
            sort: HytaleContentSort::Relevance,
            search,
            last_search: "".into(),
            hits: Vec::new(),
            total: 0,
            next_page: 0,
            exhausted: false,
            loading: false,
            generation: 0,
            search_error: None,
            installed: FxHashSet::default(),
            installing: None,
            install_error: None,
            scroll_handle: UniformListScrollHandle::new(),
            image_cache: RetainAllImageCache::new(cx),
            _debounce_task: Task::ready(()),
            _search_task: Task::ready(()),
            _install_task: Task::ready(()),
            _mods_task: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.pick_server(cx);
        this.load_installed(cx);
        this.reload(cx);
        this
    }

    /// Discover starts with the first server, and moves to another when the one picked is deleted.
    fn pick_server(&mut self, cx: &mut Context<Self>) {
        if !self.discover {
            return;
        }
        let servers = self.data.hytale_servers.read(cx);
        if self.server.is_none_or(|id| servers.get(id).is_none()) {
            let first = servers.servers.first().map(|server| server.id);
            self.set_server(first, cx);
        }
    }

    fn set_server(&mut self, server: Option<HytaleServerId>, cx: &mut Context<Self>) {
        if self.server != server {
            self.server = server;
            self.installed.clear();
            self.load_installed(cx);
            cx.notify();
        }
    }

    fn on_search_event(&mut self, state: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>) {
        let InputEvent::Change = event else {
            return;
        };
        let search: Arc<str> = state.read(cx).value().trim().into();
        if search == self.last_search {
            return;
        }
        self.last_search = search;
        // Waits for a pause in typing before asking the site
        self._debounce_task = cx.spawn(async |page, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            _ = page.update(cx, |page, cx| page.reload(cx));
        });
    }

    fn set_source(&mut self, source: HytaleContentSource, cx: &mut Context<Self>) {
        if self.source == source {
            return;
        }
        self.source = source;
        if !source.kinds().contains(&self.kind) {
            self.kind = HytaleContentKind::Mods;
        }
        // The route follows, so the title and a restart open this site, and so does the Mods tab's
        // Add button
        let config = InterfaceConfig::get_mut(cx);
        if self.discover {
            config.workspace.set_provider(
                GameId::Hytale,
                match source {
                    HytaleContentSource::Curseforge => DiscoverProvider::CurseForge,
                    HytaleContentSource::Modtale => DiscoverProvider::Modtale,
                },
            );
            self.reload(cx);
            return;
        }
        config.hytale_add_source = match source {
            HytaleContentSource::Curseforge => HytaleAddSource::Curseforge,
            HytaleContentSource::Modtale => HytaleAddSource::Modtale,
        };
        if let PageType::HytaleBrowse { server, .. } = &config.main_page {
            config.main_page = PageType::HytaleBrowse {
                server: server.clone(),
                source,
            };
        }
        self.reload(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.hits.clear();
        self.total = 0;
        self.next_page = 0;
        self.exhausted = false;
        self.loading = false;
        self.search_error = None;
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        self.load_more(cx);
        cx.notify();
    }

    fn can_load_more(&self) -> bool {
        if self.search_error.is_some() || self.exhausted {
            return false;
        }
        if self.next_page == 0 {
            return true;
        }
        let total = match self.source {
            HytaleContentSource::Curseforge => self.total.min(CURSEFORGE_RESULT_LIMIT),
            HytaleContentSource::Modtale => self.total,
        };
        (self.hits.len() as u64) < total
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading || !self.can_load_more() {
            return;
        }
        self.loading = true;
        let generation = self.generation;
        let (send, recv) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::SearchHytaleContent {
            query: HytaleContentQuery {
                source: self.source,
                search: self.last_search.clone(),
                kind: self.kind,
                sort: self.sort,
                page: self.next_page,
            },
            channel: send,
        });
        self._search_task = cx.spawn(async move |page, cx| {
            let result = recv.await;
            _ = page.update(cx, |page, cx| {
                if page.generation != generation {
                    return;
                }
                page.loading = false;
                match result {
                    Ok(Ok(results)) => {
                        page.next_page += 1;
                        page.total = results.total;
                        page.exhausted = (results.hits.len() as u32) < results.page_size;
                        // A project can move between pages while they're read
                        for hit in results.hits.iter() {
                            if !page.hits.iter().any(|shown| shown.project_id == hit.project_id) {
                                page.hits.push(hit.clone());
                            }
                        }
                    },
                    Ok(Err(error)) => page.search_error = Some(error.to_string().into()),
                    Err(_) => page.search_error = Some(t::hytale::mods::unavailable().into()),
                }
                cx.notify();
            });
        });
    }

    fn server_busy(&self, cx: &App) -> bool {
        self.server
            .is_some_and(|id| self.data.hytale_servers.read(cx).get(id).is_none_or(server_busy))
    }

    fn set_installed(&mut self, list: &HytaleModList) {
        self.installed = list
            .mods
            .iter()
            .filter_map(|installed| installed.origin.as_ref())
            .map(|origin| (origin.source, origin.project_id.clone()))
            .collect();
    }

    fn load_installed(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.server else {
            return;
        };
        let (send, recv) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetHytaleMods { id, channel: send });
        self._mods_task = cx.spawn(async move |page, cx| {
            if let Ok(Ok(list)) = recv.await {
                _ = page.update(cx, |page, cx| {
                    if page.server == Some(id) {
                        page.set_installed(&list);
                        cx.notify();
                    }
                });
            }
        });
    }

    fn install(&mut self, hit: &HytaleContentHit, window: &mut Window, cx: &mut Context<Self>) {
        if self.installing.is_some() {
            return;
        }
        let Some(id) = self.server else {
            // There's nowhere to put it until there's a server
            open_add_dialog(&self.data, window, cx);
            return;
        };
        let key: ProjectKey = (hit.source, hit.project_id.clone());
        self.installing = Some(key);
        self.install_error = None;
        let (send, recv) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::ChangeHytaleMods {
            id,
            change: HytaleModChange::Install {
                source: hit.source,
                project_id: hit.project_id.clone(),
            },
            channel: send,
        });
        let title = hit.title.clone();
        self._install_task = cx.spawn(async move |page, cx| {
            let result = recv.await;
            _ = page.update(cx, |page, cx| {
                page.installing = None;
                match result {
                    Ok(Ok(list)) if page.server == Some(id) => page.set_installed(&list),
                    // Another server has been picked since
                    Ok(Ok(_)) => {},
                    Ok(Err(error)) => page.install_error = Some(format!("{title}: {error}").into()),
                    Err(_) => page.install_error = Some(t::hytale::mods::unavailable().into()),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn render_items(&mut self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let theme = cx.theme().clone();
        // An install of this page's own locks the server's files while it runs
        let busy = self.installing.is_none() && self.server_busy(cx);
        let mut load_more = false;
        let items = range
            .map(|index| {
                let Some(hit) = self.hits.get(index) else {
                    if let Some(error) = self.search_error.clone() {
                        return div().pl_3().pt_3().child(ErrorAlert::new(
                            t::instance::content::requesting_from_error(self.source.name()).into(),
                            error,
                        ));
                    }
                    load_more = true;
                    return div().pl_3().pt_3().child(Skeleton::new().w_full().h(px(28.0 * 4.0)).rounded_lg());
                };

                let image = match &hit.icon_url {
                    Some(url) => gpui::img(SharedUri::from(url.to_string()))
                        .with_fallback(|| Skeleton::new().rounded_lg().size_16().into_any_element()),
                    None => gpui::img(ImageSource::Resource(Resource::Embedded("images/default_mod.png".into()))),
                };
                let author = if hit.authors.is_empty() {
                    None
                } else {
                    Some(
                        div()
                            .text_color(theme.muted_foreground)
                            .text_sm()
                            .pb_px()
                            .child(t::instance::content::by(&hit.authors)),
                    )
                };
                let key: ProjectKey = (hit.source, hit.project_id.clone());
                let installed = self.installed.contains(&key);
                let installing = self.installing.as_ref() == Some(&key);
                let action = if installed {
                    Button::new(("hytale-installed", index))
                        .icon(PandoraIcon::Check)
                        .label(t::hytale::browse::installed())
                        .disabled(true)
                } else {
                    let hit = hit.clone();
                    Button::new(("hytale-install", index))
                        .success()
                        .icon(PandoraIcon::Download)
                        .label(t::instance::content::install::label())
                        .loading(installing)
                        .disabled(busy || (self.installing.is_some() && !installing))
                        .when(busy, |button| button.tooltip(t::hytale::mods::stop_to_change()))
                        .on_click(cx.listener(move |page, _, window, cx| {
                            cx.stop_propagation();
                            page.install(&hit, window, cx);
                        }))
                };
                let url = hit.page_url.to_string();
                let item = h_flex()
                    .rounded_lg()
                    .px_4()
                    .py_2()
                    .gap_4()
                    .h_32()
                    .bg(theme.background)
                    .border_color(theme.border)
                    .border_1()
                    .size_full()
                    .child(image.rounded_lg().size_16().min_w_16().min_h_16())
                    .child(
                        v_flex()
                            .id(("hytale-open-project", index))
                            .h(px(104.0))
                            .flex_grow(1.0)
                            .min_w_0()
                            .gap_1()
                            .overflow_hidden()
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .tooltip({
                                let site = self.source.name();
                                move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(t::hytale::browse::open_page(site))
                                        .build(window, cx)
                                }
                            })
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_end()
                                    .line_clamp(1)
                                    .text_lg()
                                    .child(SharedString::from(hit.title.clone()))
                                    .children(author),
                            )
                            .child(
                                div()
                                    .text_decoration_0()
                                    .flex_auto()
                                    .line_height(px(20.0))
                                    .line_clamp(2)
                                    .child(SharedString::from(hit.summary.clone())),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_shrink_0()
                            .items_end()
                            .gap_2()
                            .child(
                                h_flex()
                                    .gap_1()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(PandoraIcon::Download)
                                    .child(format_downloads(hit.downloads)),
                            )
                            .child(action),
                    );
                div().pl_3().pt_3().child(item)
            })
            .collect();
        if load_more {
            self.load_more(cx);
        }
        items
    }

    fn render_server_picker(&self, picked: &HytaleServerSummary, cx: &Context<Self>) -> impl IntoElement {
        let servers = self.data.hytale_servers.read(cx).servers.iter();
        let choices: Vec<_> = servers.map(|server| (server.id, SharedString::from(server.name.clone()))).collect();
        let picked_id = picked.id;
        let page = cx.weak_entity();
        Button::new("hytale-browse-server")
            .w_full()
            .outline()
            .label(SharedString::from(picked.name.clone()))
            .disabled(self.installing.is_some())
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                choices.iter().fold(menu, |menu, (id, name)| {
                    let id = *id;
                    let page = page.clone();
                    menu.item(PopupMenuItem::new(name.clone()).checked(id == picked_id).on_click(move |_, _, cx| {
                        _ = page.update(cx, |page, cx| page.set_server(Some(id), cx));
                    }))
                })
            })
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let unselected = theme.button_foreground.opacity(0.5);
        let choice = |id: ElementId, selected: bool| -> Button {
            Button::new(id).selected(selected).when(!selected, |button| button.text_color(unselected))
        };
        let heading = |text: SharedString| div().text_xs().text_color(theme.muted_foreground).child(text);

        const SOURCES: [HytaleContentSource; 2] = [HytaleContentSource::Curseforge, HytaleContentSource::Modtale];
        let sources = ButtonGroup::new("hytale-browse-site")
            .layout(Axis::Vertical)
            .outline()
            .children(SOURCES.iter().enumerate().map(|(index, source)| {
                choice(("hytale-site", index).into(), *source == self.source).label(source.name())
            }))
            .on_click(cx.listener(|page, clicked: &Vec<usize>, _, cx| {
                if let Some(source) = clicked.first().and_then(|index| SOURCES.get(*index)) {
                    page.set_source(*source, cx);
                }
            }));

        let kinds = self.source.kinds();
        let source = self.source;
        let kind_group = ButtonGroup::new("hytale-browse-kind")
            .layout(Axis::Vertical)
            .outline()
            .children(kinds.iter().enumerate().map(|(index, kind)| {
                choice(("hytale-kind", index).into(), *kind == self.kind).label(kind_name(source, *kind))
            }))
            .on_click(cx.listener(move |page, clicked: &Vec<usize>, _, cx| {
                if let Some(kind) = clicked.first().and_then(|index| page.source.kinds().get(*index))
                    && *kind != page.kind
                {
                    page.kind = *kind;
                    page.reload(cx);
                }
            }));

        let sorts =
            ButtonGroup::new("hytale-browse-sort")
                .layout(Axis::Vertical)
                .outline()
                .children(SORTS.iter().enumerate().map(|(index, sort)| {
                    choice(("hytale-sort", index).into(), *sort == self.sort).label(sort_name(*sort))
                }))
                .on_click(cx.listener(|page, clicked: &Vec<usize>, _, cx| {
                    if let Some(sort) = clicked.first().and_then(|index| SORTS.get(*index))
                        && *sort != page.sort
                    {
                        page.sort = *sort;
                        page.reload(cx);
                    }
                }));

        let server = self.server.and_then(|id| self.data.hytale_servers.read(cx).get(id)).cloned();
        let about = match &server {
            None if self.discover => {
                let data = self.data.clone();
                v_flex().gap_2().child(heading(t::hytale::browse::needs_server().into())).child(
                    Button::new("hytale-browse-add-server")
                        .success()
                        .icon(PandoraIcon::Plus)
                        .label(t::hytale::server::add())
                        .on_click(move |_, window, cx| open_add_dialog(&data, window, cx)),
                )
            },
            Some(server) if self.discover => v_flex()
                .gap_1()
                .child(heading(t::instance::content::drop::install_into().into()))
                .child(self.render_server_picker(server, cx))
                .when_some(server.version.clone(), |about, version| {
                    about.child(heading(t::hytale::browse::picked_for(&version).into()))
                })
                .when(self.installing.is_none() && server_busy(server), |about| {
                    let warning = t::hytale::mods::stop_to_change();
                    about.child(div().text_xs().text_color(theme.warning).child(warning))
                }),
            Some(server) => v_flex()
                .gap_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.foreground)
                        .child(t::hytale::browse::adding_to(&server.name)),
                )
                .when_some(server.version.clone(), |about, version| {
                    about.child(t::hytale::browse::picked_for(&version))
                })
                .when(self.installing.is_none() && server_busy(server), |about| {
                    about.child(div().text_color(theme.warning).child(t::hytale::mods::stop_to_change()))
                }),
            None => v_flex().text_xs().text_color(theme.danger).child(t::hytale::browse::server_missing()),
        };

        v_flex()
            .h_full()
            .overflow_y_scrollbar()
            .w(px(220.0))
            .flex_shrink_0()
            .p_3()
            .gap_3()
            .child(about)
            .child(v_flex().gap_1().child(heading(t::hytale::browse::site().into())).child(sources))
            .child(v_flex().gap_1().child(heading(t::hytale::browse::kind().into())).child(kind_group))
            .child(v_flex().gap_1().child(heading(t::instance::content::sort().into())).child(sorts))
    }
}

impl Page for HytaleBrowsePage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }

    fn scrollable(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for HytaleBrowsePage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let extra_row = self.can_load_more() || self.search_error.is_some();
        let item_count = self.hits.len() + usize::from(extra_row);
        let scroll_handle = self.scroll_handle.clone();

        let results = if item_count == 0 {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(t::hytale::browse::no_results())
                .into_any_element()
        } else {
            h_flex()
                .image_cache(self.image_cache.clone())
                .size_full()
                .overflow_y_hidden()
                .child(
                    uniform_list("hytale-browse-results", item_count, cx.processor(Self::render_items))
                        .size_full()
                        .track_scroll(&scroll_handle),
                )
                .child(div().w_3().h_full().py_3().child(Scrollbar::vertical(&scroll_handle)))
                .into_any_element()
        };

        let content = v_flex()
            .flex_1()
            .min_w_0()
            .size_full()
            .gap_3()
            .p_3()
            .pl_0()
            .child(Input::new(&self.search).prefix(PandoraIcon::Search))
            .when_some(self.install_error.clone(), |content, error| {
                content.child(
                    h_flex()
                        .gap_2()
                        .child(ErrorAlert::new(t::hytale::browse::install_failed().into(), error))
                        .child(
                            Button::new("hytale-install-error-close")
                                .ghost()
                                .small()
                                .icon(PandoraIcon::Close)
                                .on_click(cx.listener(|page, _, _, cx| {
                                    page.install_error = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                div()
                    .size_full()
                    .min_h_0()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .child(results),
            );

        h_flex().flex_1().min_h_0().size_full().child(self.render_filters(cx)).child(content)
    }
}
