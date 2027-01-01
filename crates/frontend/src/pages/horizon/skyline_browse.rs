//! Modrinth and CurseForge for Skyline, which runs Java mods made for a few loaders and versions of
//! Minecraft. Laid out like Horizon's own registry beside it. What's installed goes in the
//! instance's `mods` folder with the mods it needs, and Skyline sorts that when the game starts.
use std::{collections::BTreeSet, ops::Range, path::PathBuf, sync::Arc, time::Duration};

use bridge::{
    horizon::{FolderRequest, FolderResponse, GAME_VERSION, Instance, Kind, SkylineMods},
    install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget},
    instance::ContentFolder,
    meta::MetadataRequest,
    notify_signal::KeepAliveNotifySignalHandle,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Selectable,
    button::{Button, ButtonGroup, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::{ScrollableElement, Scrollbar},
    skeleton::Skeleton,
    tooltip::Tooltip,
    v_flex,
};
use rustc_hash::FxHashSet;
use schema::{
    content::{ContentInstallReason, ContentSource},
    curseforge::{CurseforgeClassId, CurseforgeSearchRequest, CurseforgeSearchResult, CurseforgeSortField},
    loader::Loader,
    modrinth::{ModrinthLoader, ModrinthProjectType, ModrinthSearchIndex, ModrinthSearchRequest, ModrinthSearchResult},
};
use ustr::Ustr;

use crate::{
    component::error_alert::ErrorAlert,
    entity::{
        DataEntities,
        horizon::{self, FolderChanged, ask_folder},
        metadata::{AsMetadataResult, FrontendMetadata, FrontendMetadataResult, FrontendMetadataState},
    },
    format_downloads,
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    pages::{curseforge_page, modrinth_page},
};

use super::discover::{Sort, kind_name, search_hint, target_picker};

const PAGE_SIZE: usize = 20;
/// CurseForge serves no results past this many.
const CURSEFORGE_LIMIT: usize = 10_000;
const KINDS: [Kind; 4] = [Kind::Mod, Kind::Resource, Kind::Datapack, Kind::Shader];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Source {
    Modrinth,
    Curseforge,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Modrinth => t::modrinth::name(),
            Self::Curseforge => t::curseforge::name(),
        }
    }

    fn sorts(self) -> &'static [Sort] {
        match self {
            Self::Modrinth => &Sort::ALL,
            // CurseForge can't sort by when something was first published
            Self::Curseforge => &[Sort::Relevance, Sort::Downloads, Sort::Updated],
        }
    }

    /// What there is to narrow a kind down by: what the site calls it, and what to show.
    fn categories(self, kind: Kind) -> Vec<(SharedString, SharedString)> {
        match self {
            Self::Modrinth => modrinth_page::categories_for(modrinth_type(kind))
                .iter()
                .map(|id| ((*id).into(), t::modrinth::category::get(id, false).unwrap_or(id).into()))
                .collect(),
            Self::Curseforge => match kind {
                Kind::Resource => curseforge_page::FILTER_RESOURCEPACK_CATEGORIES,
                Kind::Shader => curseforge_page::FILTER_SHADERPACK_CATEGORIES,
                Kind::Datapack => curseforge_page::FILTER_DATAPACK_CATEGORIES,
                _ => curseforge_page::FILTER_MOD_CATEGORIES,
            }
            .iter()
            .map(|(name, id)| (id.to_string().into(), (*name).into()))
            .collect(),
        }
    }
}

fn modrinth_type(kind: Kind) -> ModrinthProjectType {
    match kind {
        Kind::Resource => ModrinthProjectType::Resourcepack,
        Kind::Shader => ModrinthProjectType::Shader,
        Kind::Datapack => ModrinthProjectType::Datapack,
        _ => ModrinthProjectType::Mod,
    }
}

fn content_folder(kind: Kind) -> ContentFolder {
    match kind {
        Kind::Resource => ContentFolder::ResourcePacks,
        Kind::Shader => ContentFolder::Shaders,
        Kind::Datapack => ContentFolder::Datapacks,
        _ => ContentFolder::Mods,
    }
}

/// What to look for.
#[derive(Clone)]
struct Query {
    kind: Kind,
    mods: SkylineMods,
    categories: BTreeSet<SharedString>,
    sort: Sort,
    search: Arc<str>,
}

impl Query {
    fn text(&self) -> Option<Arc<str>> {
        (!self.search.is_empty()).then(|| self.search.clone())
    }

    /// The Minecraft version it has to be for. Resource packs and shaders work whatever version they
    /// were made for.
    fn version(&self) -> Option<&'static str> {
        match self.kind {
            Kind::Mod => Some(self.mods.version()),
            Kind::Datapack => Some(GAME_VERSION),
            _ => None,
        }
    }

    fn modrinth(&self, offset: usize) -> ModrinthSearchRequest {
        let mut facets = vec![vec![format!("project_type={}", modrinth_type(self.kind).as_str())]];
        if let Some(version) = self.version() {
            facets.push(vec![format!("versions={version}")]);
        }
        if self.kind == Kind::Mod {
            facets.push(vec![format!("loaders:{}", self.mods.loader().as_modrinth_loader().id())]);
        }
        if !self.categories.is_empty() {
            facets.push(self.categories.iter().map(|category| format!("categories:{category}")).collect());
        }
        let facets = serde_json::to_string(&facets).expect("facets contain only strings");
        ModrinthSearchRequest {
            query: self.text(),
            facets: Some(facets.into()),
            index: match self.sort {
                Sort::Relevance => ModrinthSearchIndex::Relevance,
                Sort::Downloads => ModrinthSearchIndex::Downloads,
                Sort::Updated => ModrinthSearchIndex::Updated,
                Sort::Newest => ModrinthSearchIndex::Newest,
            },
            offset,
            limit: PAGE_SIZE,
        }
    }

    fn curseforge(&self, offset: usize) -> CurseforgeSearchRequest {
        let list = |items: Vec<&str>| Arc::<str>::from(serde_json::to_string(&items).expect("only strings"));
        let mods = self.kind == Kind::Mod;
        CurseforgeSearchRequest {
            class_id: match self.kind {
                Kind::Resource => CurseforgeClassId::Resourcepack,
                Kind::Shader => CurseforgeClassId::Shader,
                Kind::Datapack => CurseforgeClassId::Datapack,
                _ => CurseforgeClassId::Mod,
            } as u32,
            category_ids: (!self.categories.is_empty())
                .then(|| list(self.categories.iter().map(|category| category.as_ref()).collect())),
            game_version: self.version().map(Ustr::from),
            search_filter: self.text(),
            mod_loader_types: mods.then(|| list(vec![self.mods.loader().pretty_name()])),
            sort_field: match self.sort {
                Sort::Downloads => CurseforgeSortField::Downloads,
                Sort::Updated => CurseforgeSortField::LastUpdated,
                Sort::Relevance | Sort::Newest => CurseforgeSortField::Popularity,
            } as u32,
            index: offset as u32,
            page_size: PAGE_SIZE as u32,
        }
    }

    /// The install of a project found with this.
    fn install(&self, project: &ContentSource, instance: &Instance) -> Option<ContentInstall> {
        let download = match project {
            ContentSource::ModrinthProject { project_id } => ContentDownload::Modrinth {
                project_id: project_id.clone(),
                version_id: None,
                install_dependencies: self.kind == Kind::Mod,
                // Its mod build isn't what was picked
                only_loaders: (self.kind == Kind::Datapack).then(|| [ModrinthLoader::Datapack].into()),
            },
            ContentSource::CurseforgeProject { project_id } => ContentDownload::Curseforge {
                project_id: *project_id,
                install_dependencies: self.kind == Kind::Mod,
            },
            _ => return None,
        };
        let (loader, version) = match self.kind {
            Kind::Mod => (self.mods.loader(), self.mods.version()),
            _ => (Loader::Vanilla, GAME_VERSION),
        };
        Some(ContentInstall {
            target: InstallTarget::Folder(instance.home.as_path().into()),
            loader,
            minecraft_version: Ustr::from(version),
            files: [ContentInstallFile {
                replace_old: None,
                path: ContentInstallPath::InContentFolder {
                    folder: Some(content_folder(self.kind)),
                    path: None,
                },
                download,
                content_source: project.clone(),
                reason: ContentInstallReason::Standalone,
            }]
            .into(),
        })
    }
}

/// A project of either site.
struct Hit {
    project: ContentSource,
    title: SharedString,
    author: SharedString,
    summary: SharedString,
    icon: Option<SharedString>,
    categories: SharedString,
    downloads: u64,
    page: String,
}

fn one_line(text: &str) -> SharedString {
    text.replace('\n', " ").into()
}

fn modrinth_hits(result: &ModrinthSearchResult, kind: Kind) -> Vec<Hit> {
    let hits = result.hits.iter().map(|hit| {
        let slug = hit.slug.as_deref().unwrap_or(&hit.project_id);
        let categories = hit.display_categories.iter().flat_map(|categories| categories.iter());
        let categories: Vec<_> =
            categories.filter_map(|category| t::modrinth::category::get(category, false)).collect();
        Hit {
            project: ContentSource::ModrinthProject {
                project_id: hit.project_id.clone(),
            },
            title: hit
                .title
                .clone()
                .map(SharedString::new)
                .unwrap_or_else(|| t::instance::content::unnamed().into()),
            author: hit.author.clone().into(),
            summary: one_line(hit.description.as_deref().unwrap_or_default()),
            icon: hit.icon_url.clone().filter(|icon| !icon.is_empty()).map(SharedString::new),
            categories: categories.join(" • ").into(),
            downloads: hit.downloads,
            page: format!("https://modrinth.com/{}/{slug}", modrinth_type(kind).as_str()),
        }
    });
    hits.collect()
}

fn curseforge_hits(result: &CurseforgeSearchResult, kind: Kind) -> Vec<Hit> {
    let section = match kind {
        Kind::Resource => "texture-packs",
        Kind::Shader => "shaders",
        Kind::Datapack => "data-packs",
        _ => "mc-mods",
    };
    let hits = result.data.iter().map(|hit| {
        let authors: Vec<&str> = hit.authors.iter().map(|author| &*author.name).collect();
        let categories = hit.categories.iter().filter(|category| !category.is_class);
        let categories: Vec<&str> = categories.map(|category| &*category.name).collect();
        Hit {
            project: ContentSource::CurseforgeProject { project_id: hit.id },
            title: hit.name.clone().into(),
            author: authors.join(", ").into(),
            summary: one_line(&hit.summary),
            icon: hit.logo.as_ref().map(|logo| logo.thumbnail_url.clone().into()),
            categories: categories.join(" • ").into(),
            downloads: hit.download_count,
            page: format!("https://www.curseforge.com/minecraft/{section}/{}", hit.slug),
        }
    });
    hits.collect()
}

pub(super) struct SkylineBrowse {
    data: DataEntities,
    source: Source,
    query: Query,
    show_categories: bool,
    show_sort: bool,
    search: Entity<InputState>,
    hits: Vec<Hit>,
    /// Where the next page starts, or nothing when that was the last.
    next: Option<usize>,
    /// Counts searches, so a late answer to an old one is dropped.
    generation: u64,
    loading: Option<Subscription>,
    error: Option<SharedString>,
    /// The projects the instance has, for the loader and version looked for.
    installed: FxHashSet<ContentSource>,
    /// The instance's folder those were read from.
    looked_at: Option<PathBuf>,
    installing: FxHashSet<ContentSource>,
    scroll: UniformListScrollHandle,
    image_cache: Entity<RetainAllImageCache>,
    _search_task: Task<()>,
    _retry_task: Task<()>,
    _installed_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl SkylineBrowse {
    pub fn new(source: Source, kind: Kind, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Modpacks are only Horizon's own
        let kind = if KINDS.contains(&kind) { kind } else { Kind::Mod };
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(search_hint(kind)).clean_on_escape());
        let subscriptions = vec![
            cx.subscribe(&search, Self::on_search),
            cx.observe(&data.horizon, |page, _, cx| {
                page.look_at_target(false, cx);
                cx.notify();
            }),
            cx.subscribe(&data.horizon, |page, _, FolderChanged(home), cx| {
                if page.looked_at.as_ref() == Some(home) {
                    page.look_at_target(true, cx);
                }
            }),
        ];
        let mut page = Self {
            data: data.clone(),
            source,
            query: Query {
                kind,
                mods: InterfaceConfig::get(cx).workspace.skyline_mods,
                categories: BTreeSet::new(),
                sort: Sort::Relevance,
                search: "".into(),
            },
            show_categories: false,
            show_sort: false,
            search,
            hits: Vec::new(),
            next: Some(0),
            generation: 0,
            loading: None,
            error: None,
            installed: Default::default(),
            looked_at: None,
            installing: Default::default(),
            scroll: UniformListScrollHandle::new(),
            image_cache: RetainAllImageCache::new(cx),
            _search_task: Task::ready(()),
            _retry_task: Task::ready(()),
            _installed_task: Task::ready(()),
            _subscriptions: subscriptions,
        };
        page.look_at_target(true, cx);
        page.load_more(cx);
        page
    }

    fn on_search(&mut self, search: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>) {
        let text: Arc<str> = search.read(cx).value().trim().into();
        if !matches!(event, InputEvent::Change) || text == self.query.search {
            return;
        }
        self.query.search = text;
        // Waits for a pause in typing before asking the site
        self._search_task = cx.spawn(async |page, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            _ = page.update(cx, |page, cx| page.reload(cx));
        });
    }

    pub fn set_source(&mut self, source: Source, cx: &mut Context<Self>) {
        if self.source == source {
            return;
        }
        self.source = source;
        // Each site has its own
        self.query.categories.clear();
        if !source.sorts().contains(&self.query.sort) {
            self.query.sort = Sort::Relevance;
        }
        self.reload(cx);
    }

    fn set_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.query.kind == kind {
            return;
        }
        self.query.kind = kind;
        self.query.categories.clear();
        self.search.update(cx, |search, cx| search.set_placeholder(search_hint(kind), window, cx));
        self.look_at_target(true, cx);
        self.reload(cx);
    }

    fn set_mods(&mut self, mods: SkylineMods, cx: &mut Context<Self>) {
        if self.query.mods == mods {
            return;
        }
        self.query.mods = mods;
        InterfaceConfig::get_mut(cx).workspace.skyline_mods = mods;
        self.look_at_target(true, cx);
        self.reload(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.hits.clear();
        self.next = Some(0);
        self.loading = None;
        self.error = None;
        self._retry_task = Task::ready(());
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.load_more(cx);
        cx.notify();
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(offset) = self.next.filter(|_| self.loading.is_none() && self.error.is_none()) else {
            return;
        };
        let request = match self.source {
            Source::Modrinth => MetadataRequest::ModrinthSearch(self.query.modrinth(offset)),
            Source::Curseforge => MetadataRequest::CurseforgeSearch(self.query.curseforge(offset)),
        };
        let answer = FrontendMetadata::request(&self.data.metadata, request, cx);
        let generation = self.generation;
        self.loading = Some(cx.observe(&answer, move |page, answer, cx| {
            if page.generation == generation {
                page.take_answer(offset, &answer, cx);
            }
        }));
        // It may have been asked before, and then there's nothing to wait for
        self.take_answer(offset, &answer, cx);
    }

    fn take_answer(&mut self, offset: usize, answer: &Entity<FrontendMetadataState>, cx: &mut Context<Self>) {
        // Told about it again once it's been taken in
        if self.next != Some(offset) || self.loading.is_none() {
            return;
        }
        let kind = self.query.kind;
        let found = match self.source {
            Source::Modrinth => {
                let result: FrontendMetadataResult<ModrinthSearchResult> = answer.read(cx).result();
                Found::of(result, |result| (modrinth_hits(result, kind), result.total_hits))
            },
            Source::Curseforge => {
                let result: FrontendMetadataResult<CurseforgeSearchResult> = answer.read(cx).result();
                Found::of(result, |result| {
                    let total = result.pagination.total_count as usize;
                    (curseforge_hits(result, kind), total.min(CURSEFORGE_LIMIT - PAGE_SIZE))
                })
            },
        };
        match found {
            Found::Waiting => return,
            Found::Here((hits, total)) => {
                let after = offset + hits.len();
                self.next = (!hits.is_empty() && after < total).then_some(after);
                // A project can move between pages while they're read
                for hit in hits {
                    if !self.hits.iter().any(|shown| shown.project == hit.project) {
                        self.hits.push(hit);
                    }
                }
            },
            Found::Failed(error, retry) => {
                self.error = Some(error);
                if let Some(retry) = retry {
                    self._retry_task = cx.spawn(async move |page, cx| {
                        retry.await_notification().await;
                        _ = page.update(cx, |page, cx| {
                            page.error = None;
                            page.load_more(cx);
                            cx.notify();
                        });
                    });
                }
            },
        }
        self.loading = None;
        cx.notify();
    }

    /// Finds out what the instance installed into already has, when it's another one or `again`.
    fn look_at_target(&mut self, again: bool, cx: &mut Context<Self>) {
        let home = self.data.horizon.read(cx).target(cx).map(|instance| instance.home.clone());
        if !again && home == self.looked_at {
            return;
        }
        if home != self.looked_at {
            self.installed.clear();
        }
        self.looked_at = home.clone();
        let Some(home) = home else { return };
        let Query { kind, mods, .. } = self.query;
        let request = FolderRequest::Content(content_folder(kind));
        let answer = ask_folder(&self.data.backend_handle, home.into(), request);
        self._installed_task = cx.spawn(async move |page, cx| {
            let Ok(FolderResponse::Content { files, .. }) = answer.await else {
                return;
            };
            let installed = files
                .iter()
                .filter(|file| kind != Kind::Mod || file.is_for(mods.loader(), mods.version()))
                .map(|file| file.summary.content_source.clone())
                .collect();
            _ = page.update(cx, |page, cx| {
                page.installed = installed;
                cx.notify();
            });
        });
    }

    fn install(&mut self, project: &ContentSource, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.data.horizon.read(cx).target(cx).cloned() else {
            return;
        };
        let Some(content) = self.query.install(project, &target) else {
            return;
        };
        if !self.installing.insert(project.clone()) {
            return;
        }
        let done = horizon::install_files(&self.data, &target.home, content, window, cx);
        let project = project.clone();
        // Leaving the page doesn't stop it
        cx.spawn(async move |page, cx| {
            done.await;
            _ = page.update(cx, |page, cx| {
                page.installing.remove(&project);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_items(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let theme = cx.theme().clone();
        let bg_opacity = InterfaceConfig::get(cx).bg_opacity();
        let has_target = self.data.horizon.read(cx).target(cx).is_some();
        let site = self.source.name();
        let mut load_more = false;
        let items = range
            .map(|row| {
                let Some(hit) = self.hits.get(row) else {
                    load_more = true;
                    return div().pl_3().pt_3().child(Skeleton::new().w_full().h(px(28.0 * 4.0)).rounded_lg());
                };
                let image = match &hit.icon {
                    Some(icon) => gpui::img(SharedUri::from(icon.to_string()))
                        .with_fallback(|| Skeleton::new().rounded_lg().size_16().into_any_element()),
                    None => gpui::img(ImageSource::Resource(Resource::Embedded("images/default_mod.png".into()))),
                };
                let installing = self.installing.contains(&hit.project);
                let action = if self.installed.contains(&hit.project) && !installing {
                    Button::new(("skyline-installed", row))
                        .icon(PandoraIcon::Check)
                        .label(t::hytale::browse::installed())
                        .disabled(true)
                } else {
                    let project = hit.project.clone();
                    Button::new(("skyline-install", row))
                        .success()
                        .icon(PandoraIcon::Download)
                        .label(t::instance::content::install::label())
                        .loading(installing)
                        .disabled(!has_target)
                        .on_click(cx.listener(move |page, _, window, cx| {
                            cx.stop_propagation();
                            page.install(&project, window, cx);
                        }))
                };
                let muted = |text: SharedString| div().text_sm().text_color(theme.muted_foreground).child(text);
                let page = hit.page.clone();
                let item =
                    h_flex()
                        .rounded_lg()
                        .px_4()
                        .py_2()
                        .gap_4()
                        .h_32()
                        .size_full()
                        .bg(theme.group_box.opacity(bg_opacity * 0.4))
                        .border_1()
                        .border_color(theme.border)
                        .child(image.rounded_lg().size_16().min_w_16().min_h_16())
                        .child(
                            v_flex()
                                .id(("skyline-project", row))
                                .h(px(104.0))
                                .flex_grow(1.0)
                                .min_w_0()
                                .gap_1()
                                .overflow_hidden()
                                .cursor_pointer()
                                .hover(|style| style.underline())
                                .tooltip(move |window, cx| {
                                    Tooltip::new(t::hytale::browse::open_page(site)).build(window, cx)
                                })
                                .on_click(move |_, _, cx| cx.open_url(&page))
                                .child(
                                    h_flex().gap_1().items_end().line_clamp(1).text_lg().child(hit.title.clone()).when(
                                        !hit.author.is_empty(),
                                        |title| {
                                            title.child(muted(t::instance::content::by(&hit.author).into()).pb_px())
                                        },
                                    ),
                                )
                                .child(
                                    div()
                                        .text_decoration_0()
                                        .flex_auto()
                                        .line_height(px(20.0))
                                        .line_clamp(2)
                                        .child(hit.summary.clone()),
                                )
                                .when(!hit.categories.is_empty(), |item| {
                                    item.child(
                                        h_flex()
                                            .text_decoration_0()
                                            .gap_1()
                                            .text_color(theme.muted_foreground)
                                            .child(Icon::new(PandoraIcon::Tags).size_4())
                                            .child(muted(hit.categories.clone())),
                                    )
                                }),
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

    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let unselected = theme.button_foreground.opacity(0.5);
        let muted = theme.muted_foreground;
        let small = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let left = |text: SharedString| h_flex().w_full().justify_start().gap_2().child(text);
        let toggle = |id: &'static str, label: &'static str, shown: bool| {
            Button::new(id)
                .label(label)
                .icon(if shown {
                    PandoraIcon::ChevronDown
                } else {
                    PandoraIcon::ChevronRight
                })
                .when(!shown, |button| button.outline())
        };

        let kinds = ButtonGroup::new("skyline-kind")
            .layout(Axis::Vertical)
            .outline()
            .children(KINDS.into_iter().enumerate().map(|(index, kind)| {
                let selected = kind == self.query.kind;
                Button::new(("skyline-kind", index))
                    .label(kind_name(kind))
                    .selected(selected)
                    .when(!selected, |button| button.text_color(unselected))
            }))
            .on_click(cx.listener(|page, clicked: &Vec<usize>, window, cx| {
                if let Some(kind) = clicked.first().and_then(|index| KINDS.get(*index)) {
                    page.set_kind(*kind, window, cx);
                }
            }));

        let runs_on = (self.query.kind == Kind::Mod).then(|| {
            let choices = SkylineMods::ALL.into_iter().enumerate().map(|(index, mods)| {
                Button::new(("skyline-mods", index))
                    .child(left(mods.name().into()))
                    .selected(mods == self.query.mods)
            });
            v_flex().gap_1().child(small(t::horizon::browse::runs_on())).child(
                ButtonGroup::new("skyline-mods")
                    .layout(Axis::Vertical)
                    .outline()
                    .children(choices)
                    .on_click(cx.listener(|page, clicked: &Vec<usize>, _, cx| {
                        if let Some(mods) = clicked.first().and_then(|index| SkylineMods::ALL.get(*index)) {
                            page.set_mods(*mods, cx);
                        }
                    })),
            )
        });

        let available = self.source.categories(self.query.kind);
        let categories = (!available.is_empty()).then(|| {
            let buttons: Vec<_> = available
                .iter()
                .enumerate()
                .map(|(index, (id, name))| {
                    Button::new(("skyline-category", index))
                        .child(left(name.clone()))
                        .selected(self.query.categories.contains(id))
                })
                .collect();
            v_flex()
                .gap_1()
                .child(
                    toggle("skyline-show-categories", t::instance::content::categories(), self.show_categories)
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.show_categories = !page.show_categories;
                            cx.notify();
                        })),
                )
                .when(self.show_categories, |section| {
                    section.child(
                        ButtonGroup::new("skyline-categories")
                            .layout(Axis::Vertical)
                            .outline()
                            .multiple(true)
                            .children(buttons)
                            .on_click(cx.listener(move |page, clicked: &Vec<usize>, _, cx| {
                                let picked = clicked.iter().filter_map(|index| available.get(*index));
                                page.query.categories = picked.map(|(id, _)| id.clone()).collect();
                                page.reload(cx);
                            })),
                    )
                })
        });

        let source = self.source;
        let sorts = v_flex()
            .gap_1()
            .child(
                toggle("skyline-show-sort", t::instance::content::sort(), self.show_sort).on_click(cx.listener(
                    |page, _, _, cx| {
                        page.show_sort = !page.show_sort;
                        cx.notify();
                    },
                )),
            )
            .when(self.show_sort, |section| {
                section.child(
                    ButtonGroup::new("skyline-sort")
                        .layout(Axis::Vertical)
                        .outline()
                        .children(source.sorts().iter().enumerate().map(|(index, sort)| {
                            Button::new(("skyline-sort", index))
                                .child(left(sort.name().into()))
                                .selected(*sort == self.query.sort)
                        }))
                        .on_click(cx.listener(move |page, clicked: &Vec<usize>, _, cx| {
                            if let Some(sort) = clicked.first().and_then(|index| source.sorts().get(*index)) {
                                page.query.sort = *sort;
                                page.reload(cx);
                            }
                        })),
                )
            });

        v_flex()
            .h_full()
            .overflow_y_scrollbar()
            .w(px(200.0))
            .flex_shrink_0()
            .p_3()
            .gap_3()
            .child(target_picker(&self.data, cx))
            .child(kinds)
            .children(runs_on)
            .children(categories)
            .child(sorts)
    }
}

/// How a search stands.
enum Found<T> {
    Waiting,
    Here(T),
    Failed(SharedString, Option<KeepAliveNotifySignalHandle>),
}

impl<T> Found<T> {
    fn of<R>(answer: FrontendMetadataResult<R>, take: impl FnOnce(&R) -> T) -> Self {
        match answer {
            FrontendMetadataResult::Loading => Self::Waiting,
            FrontendMetadataResult::Loaded(result) => Self::Here(take(result)),
            FrontendMetadataResult::Error(error, retry) => Self::Failed(error, retry),
        }
    }
}

impl Render for SkylineBrowse {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let bg_opacity = InterfaceConfig::get(cx).bg_opacity();
        // One more stands for the next page, and has it loaded when it comes into view
        let count = self.hits.len() + usize::from(self.next.is_some() && self.error.is_none());
        let error = self.error.clone().map(|error| {
            let title = t::instance::content::requesting_from_error(self.source.name());
            v_flex().p_3().gap_3().items_start().child(ErrorAlert::new(title.into(), error)).child(
                Button::new("skyline-retry")
                    .icon(PandoraIcon::RefreshCcw)
                    .label(t::hytale::account::try_again())
                    .on_click(cx.listener(|page, _, _, cx| page.reload(cx))),
            )
        });
        let scroll = self.scroll.clone();
        let results = if count == 0 && error.is_none() {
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
            v_flex()
                .size_full()
                .children(error)
                .child(
                    h_flex()
                        .image_cache(self.image_cache.clone())
                        .flex_1()
                        .min_h_0()
                        .size_full()
                        .overflow_y_hidden()
                        .child(
                            uniform_list("skyline-projects", count, cx.processor(Self::render_items))
                                .size_full()
                                .track_scroll(&scroll),
                        )
                        .child(div().w_3().h_full().py_3().child(Scrollbar::vertical(&scroll))),
                )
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
            .child(
                div()
                    .size_full()
                    .min_h_0()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.group_box.opacity(bg_opacity * 0.4))
                    .child(results),
            );
        h_flex().flex_1().min_h_0().size_full().child(self.render_filters(cx)).child(content)
    }
}
