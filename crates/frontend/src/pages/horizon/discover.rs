//! Browsing the Horizon registry, laid out like the Modrinth and CurseForge pages. The list is
//! public; Horizon itself says what installing something means, and does it.
use std::{collections::BTreeSet, ops::Range, sync::Arc};

use bridge::{
    horizon::{Instance, Kind, Project, Request, Response, Review, is_server},
    instance::InstanceStatus,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Selectable, Sizable, WindowExt,
    button::{Button, ButtonGroup, ButtonVariants},
    dialog::Dialog,
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    notification::NotificationType,
    scroll::{ScrollableElement, Scrollbar},
    skeleton::Skeleton,
    spinner::Spinner,
    tab::{Tab, TabBar},
    tooltip::Tooltip,
    v_flex,
};
use schema::game::GameId;

use crate::{
    component::error_alert::ErrorAlert,
    entity::{
        DataEntities,
        horizon::{self, Connection, Registry},
    },
    format_downloads,
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    pages::page::Page,
    root,
    ui::PageType,
    workspace::{DiscoverProvider, WorkspacePage},
};

use super::skyline_browse::{SkylineBrowse, Source};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    Relevance,
    Downloads,
    Updated,
    Newest,
}

impl Sort {
    pub(super) const ALL: [Self; 4] = [Self::Relevance, Self::Downloads, Self::Updated, Self::Newest];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Relevance => t::modrinth::sort::relevance(),
            Self::Downloads => t::modrinth::sort::downloads(),
            Self::Updated => t::modrinth::sort::updated(),
            Self::Newest => t::modrinth::sort::newest(),
        }
    }
}

pub(super) fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Mod => t::instance::content::mods(),
        Kind::Resource => t::instance::content::resourcepacks(),
        Kind::Shader => t::instance::content::shaders(),
        Kind::Modpack => t::instance::content::modpacks(),
        Kind::Datapack => t::instance::content::datapacks(),
    }
}

pub(super) fn search_hint(kind: Kind) -> &'static str {
    match kind {
        Kind::Mod => t::instance::content::search::mod_(),
        Kind::Resource => t::instance::content::search::resourcepack(),
        Kind::Shader => t::instance::content::search::shader(),
        Kind::Modpack => t::instance::content::search::modpack(),
        Kind::Datapack => t::instance::content::search::datapack(),
    }
}

/// `game-mechanics` as `Game mechanics`.
fn category_name(category: &str) -> SharedString {
    let mut letters = category.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).map(|c| if c == '-' { ' ' } else { c }).collect::<String>().into()
}

/// The projects to show, as places in `projects`, best first.
fn find(projects: &[Project], kind: Kind, categories: &BTreeSet<Arc<str>>, search: &str, sort: Sort) -> Vec<usize> {
    let search = search.to_lowercase();
    let words: Vec<&str> = search.split_whitespace().collect();
    let mut found: Vec<usize> = (0..projects.len())
        .filter(|&index| {
            let project = &projects[index];
            project.kind == kind
                && (categories.is_empty() || project.categories.iter().any(|category| categories.contains(category)))
                && words.iter().all(|word| project.keywords.contains(word))
        })
        .collect();
    let phrase = words.join(" ");
    // How far a name is from what was typed: it, starting with it, containing it, or not
    let distance = |project: &Project| {
        let title = project.title.to_lowercase();
        if phrase.is_empty() || title == phrase || *project.id == *phrase {
            0
        } else if title.starts_with(&phrase) {
            1
        } else if title.contains(&phrase) {
            2
        } else {
            3
        }
    };
    let popular = |project: &Project| std::cmp::Reverse(project.downloads);
    match sort {
        Sort::Relevance => found.sort_by_cached_key(|&index| (distance(&projects[index]), popular(&projects[index]))),
        Sort::Downloads => found.sort_by_key(|&index| popular(&projects[index])),
        Sort::Updated => found.sort_by_cached_key(|&index| {
            (std::cmp::Reverse(projects[index].updated.clone()), popular(&projects[index]))
        }),
        Sort::Newest => found.sort_by_cached_key(|&index| {
            (std::cmp::Reverse(projects[index].published.clone()), popular(&projects[index]))
        }),
    }
    found
}

pub struct HorizonDiscoverPage {
    data: DataEntities,
    kind: Kind,
    sort: Sort,
    categories: BTreeSet<Arc<str>>,
    show_categories: bool,
    show_sort: bool,
    search: Entity<InputState>,
    /// What's shown, kept until the filters or the list change.
    found: Vec<usize>,
    looked_at: Option<String>,
    scroll_handle: UniformListScrollHandle,
    image_cache: Entity<RetainAllImageCache>,
    /// Modrinth and CurseForge, for Skyline, once one of them has been opened.
    browse: Option<Entity<SkylineBrowse>>,
    _subscriptions: Vec<Subscription>,
}

impl HorizonDiscoverPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The tab it was opened from says what to look for, once
        let kind = data.horizon.update(cx, |state, _| std::mem::replace(&mut state.discover_kind, Kind::Mod));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(search_hint(kind)).clean_on_escape());
        let mut subscriptions = super::keep_fresh(data, window, cx);
        subscriptions.push(cx.subscribe(&search, |page, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                page.search(cx);
            }
        }));
        subscriptions.push(cx.observe(&data.horizon, |page, _, cx| {
            page.find_projects(cx);
            page.look_at_target(cx);
        }));
        data.horizon.update(cx, |state, cx| state.load_registry(cx));
        let mut page = Self {
            data: data.clone(),
            kind,
            sort: Sort::Relevance,
            categories: BTreeSet::new(),
            show_categories: true,
            show_sort: false,
            search,
            found: Vec::new(),
            looked_at: None,
            scroll_handle: UniformListScrollHandle::new(),
            image_cache: RetainAllImageCache::new(cx),
            browse: None,
            _subscriptions: subscriptions,
        };
        page.find_projects(cx);
        page.look_at_target(cx);
        page
    }

    fn find_projects(&mut self, cx: &App) {
        self.found = match &self.data.horizon.read(cx).registry {
            Registry::Loaded(projects) => {
                find(projects, self.kind, &self.categories, &self.search.read(cx).value(), self.sort)
            },
            _ => Vec::new(),
        };
    }

    /// Shows the results of a changed search or filter, from the top.
    fn search(&mut self, cx: &mut Context<Self>) {
        self.find_projects(cx);
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn set_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.kind == kind {
            return;
        }
        self.kind = kind;
        // Each kind has its own
        self.categories.clear();
        self.search.update(cx, |search, cx| search.set_placeholder(search_hint(kind), window, cx));
        self.search(cx);
    }

    /// Finds out what the instance installed into already has, once for each.
    fn look_at_target(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.data.horizon.read(cx).target(cx).map(|instance| instance.id.clone()) else {
            return;
        };
        if self.looked_at.as_ref() != Some(&target) {
            self.looked_at = Some(target.clone());
            self.data.horizon.update(cx, |state, cx| state.load_installed(&target, cx));
        }
    }

    fn install(&mut self, project: &Project, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.data.horizon.read(cx);
        let Some(target) = state.target(cx).cloned().filter(|_| state.connection == Connection::Ready) else {
            // The Instances page has the way to get Horizon, or to make an instance
            let instances = PageType::Horizon {
                page: WorkspacePage::Instances,
            };
            root::switch_page(instances, &[], window, cx);
            return;
        };
        if state.status(&target.id) != InstanceStatus::NotRunning && project.kind != Kind::Modpack {
            let message = SharedString::from(t::horizon::discover::close_first(&target.name));
            window.push_notification((NotificationType::Error, message), cx);
            return;
        }
        open_review(&self.data, project.clone(), target, window, cx);
    }

    fn render_items(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let theme = cx.theme().clone();
        let bg_opacity = InterfaceConfig::get(cx).bg_opacity();
        let state = self.data.horizon.read(cx);
        let Registry::Loaded(projects) = &state.registry else {
            return range
                .map(|_| div().pl_3().pt_3().child(Skeleton::new().w_full().h(px(28.0 * 4.0)).rounded_lg()))
                .collect();
        };
        let projects = projects.clone();
        let target = state.target(cx).map(|instance| instance.id.clone());
        let installing = state.installing.clone();

        range
            .filter_map(|row| projects.get(*self.found.get(row)?).map(|project| (row, project)))
            .map(|(row, project)| {
                let installed = target
                    .as_deref()
                    .is_some_and(|target| self.data.horizon.read(cx).is_installed(target, &project.id));
                let image = match &project.icon {
                    Some(icon) => gpui::img(SharedUri::from(icon.to_string()))
                        .with_fallback(|| Skeleton::new().rounded_lg().size_16().into_any_element()),
                    None => gpui::img(ImageSource::Resource(Resource::Embedded("images/default_mod.png".into()))),
                };
                let this = installing.as_deref() == Some(&*project.id);
                let action = if installed {
                    Button::new(("horizon-installed", row))
                        .icon(PandoraIcon::Check)
                        .label(t::hytale::browse::installed())
                        .disabled(true)
                } else {
                    let project = project.clone();
                    Button::new(("horizon-install", row))
                        .success()
                        .icon(PandoraIcon::Download)
                        .label(t::instance::content::install::label())
                        .loading(this)
                        .disabled(installing.is_some() && !this)
                        .on_click(cx.listener(move |page, _, window, cx| {
                            cx.stop_propagation();
                            page.install(&project, window, cx);
                        }))
                };
                let muted = |text: SharedString| div().text_sm().text_color(theme.muted_foreground).child(text);
                let categories: Vec<_> = project.categories.iter().map(|category| category_name(category)).collect();
                let page = project.page();
                let item = h_flex()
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
                            .id(("horizon-project", row))
                            .h(px(104.0))
                            .flex_grow(1.0)
                            .min_w_0()
                            .gap_1()
                            .overflow_hidden()
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .tooltip(|window, cx| {
                                Tooltip::new(t::hytale::browse::open_page("Horizon")).build(window, cx)
                            })
                            .on_click(move |_, _, cx| cx.open_url(&page))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_end()
                                    .line_clamp(1)
                                    .text_lg()
                                    .child(SharedString::from(project.title.clone()))
                                    .when(!project.authors.is_empty(), |title| {
                                        let by = t::instance::content::by(&project.authors);
                                        title.child(muted(by.into()).pb_px())
                                    }),
                            )
                            .child(
                                div()
                                    .text_decoration_0()
                                    .flex_auto()
                                    .line_height(px(20.0))
                                    .line_clamp(2)
                                    .child(SharedString::from(project.summary.clone())),
                            )
                            .when(!categories.is_empty(), |item| {
                                item.child(
                                    h_flex()
                                        .text_decoration_0()
                                        .gap_1()
                                        .text_color(theme.muted_foreground)
                                        .child(Icon::new(PandoraIcon::Tags).size_4())
                                        .child(muted(categories.join(" • ").into())),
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
                                    .child(format_downloads(project.downloads)),
                            )
                            .child(action),
                    );
                div().pl_3().pt_3().child(item)
            })
            .collect()
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let unselected = cx.theme().button_foreground.opacity(0.5);
        let kinds = ButtonGroup::new("horizon-kind")
            .layout(Axis::Vertical)
            .outline()
            .children(Kind::ALL.into_iter().enumerate().map(|(index, kind)| {
                let selected = kind == self.kind;
                Button::new(("horizon-kind", index))
                    .label(kind_name(kind))
                    .selected(selected)
                    .when(!selected, |button| button.text_color(unselected))
            }))
            .on_click(cx.listener(|page, clicked: &Vec<usize>, window, cx| {
                if let Some(kind) = clicked.first().and_then(|index| Kind::ALL.get(*index)) {
                    page.set_kind(*kind, window, cx);
                }
            }));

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
        let left = |text: SharedString| h_flex().w_full().justify_start().gap_2().child(text);

        let available: Vec<Arc<str>> = match &self.data.horizon.read(cx).registry {
            Registry::Loaded(projects) => projects
                .iter()
                .filter(|project| project.kind == self.kind)
                .flat_map(|project| project.categories.iter().cloned())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            _ => Vec::new(),
        };
        let categories = (!available.is_empty()).then(|| {
            let buttons = available.iter().enumerate().map(|(index, category)| {
                Button::new(("horizon-category", index))
                    .child(left(category_name(category)))
                    .selected(self.categories.contains(category))
            });
            let group = ButtonGroup::new("horizon-categories")
                .layout(Axis::Vertical)
                .outline()
                .multiple(true)
                .children(buttons);
            v_flex()
                .gap_1()
                .child(
                    toggle("horizon-show-categories", t::instance::content::categories(), self.show_categories)
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.show_categories = !page.show_categories;
                            cx.notify();
                        })),
                )
                .when(self.show_categories, |section| {
                    section.child(group.on_click(cx.listener(move |page, clicked: &Vec<usize>, _, cx| {
                        page.categories = clicked.iter().filter_map(|index| available.get(*index).cloned()).collect();
                        page.search(cx);
                    })))
                })
        });
        let sorts = v_flex()
            .gap_1()
            .child(
                toggle("horizon-show-sort", t::instance::content::sort(), self.show_sort).on_click(cx.listener(
                    |page, _, _, cx| {
                        page.show_sort = !page.show_sort;
                        cx.notify();
                    },
                )),
            )
            .when(self.show_sort, |section| {
                section.child(
                    ButtonGroup::new("horizon-sort")
                        .layout(Axis::Vertical)
                        .outline()
                        .children(Sort::ALL.into_iter().enumerate().map(|(index, sort)| {
                            Button::new(("horizon-sort", index))
                                .child(left(sort.name().into()))
                                .selected(sort == self.sort)
                        }))
                        .on_click(cx.listener(|page, clicked: &Vec<usize>, _, cx| {
                            if let Some(sort) = clicked.first().and_then(|index| Sort::ALL.get(*index)) {
                                page.sort = *sort;
                                page.search(cx);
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
            .children(categories)
            .child(sorts)
    }
}

/// Where there is to look for what's installed into. Horizon's own registry isn't for servers.
fn providers(data: &DataEntities, cx: &App) -> Vec<DiscoverProvider> {
    let server = data.horizon.read(cx).target(cx).is_some_and(|target| is_server(&target.id));
    let all = DiscoverProvider::for_game(GameId::Horizon).iter().copied();
    all.filter(|provider| !server || *provider != DiscoverProvider::Horizon).collect()
}

/// Whether what's installed into runs Java mods, which are found on the other sites.
fn java_mods(data: &DataEntities, cx: &App) -> bool {
    let state = data.horizon.read(cx);
    let target = state.target(cx).map_or("", |target| &target.id);
    state.runs_java_mods(target, cx)
}

fn provider(data: &DataEntities, cx: &App) -> DiscoverProvider {
    if !java_mods(data, cx) {
        return DiscoverProvider::Horizon;
    }
    let picked = InterfaceConfig::get(cx).workspace.provider(GameId::Horizon);
    if providers(data, cx).contains(&picked) {
        picked
    } else {
        DiscoverProvider::Modrinth
    }
}

/// The instance that installing goes into, and changing it.
pub(super) fn target_picker(data: &DataEntities, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let state = data.horizon.read(cx);
    let heading = |text: &'static str| div().text_xs().text_color(theme.muted_foreground).child(text);
    if let Connection::Missing(_) = state.connection {
        return v_flex()
            .gap_2()
            .child(heading(t::horizon::discover::connect_first()))
            .child(Button::new("horizon-connect").w_full().label(t::horizon::discover::set_up()).on_click(
                |_, window, cx| {
                    let instances = PageType::Horizon {
                        page: WorkspacePage::Instances,
                    };
                    root::switch_page(instances, &[], window, cx);
                },
            ))
            .into_any_element();
    }
    let Some(target) = state.target(cx) else {
        return heading(t::horizon::discover::loading_instances()).into_any_element();
    };
    let choices: Vec<_> = state
        .instances
        .iter()
        .chain(if InterfaceConfig::get(cx).workspace.skyline() {
            state.server_places()
        } else {
            &[]
        })
        .filter(|instance| instance.takes_content() && (!is_server(&instance.id) || instance.plays_skyline()))
        .map(|instance| (instance.id.clone(), SharedString::from(instance.name.clone())))
        .collect();
    let selected = target.id.clone();
    let horizon = data.horizon.clone();
    v_flex()
        .gap_1()
        .child(heading(t::instance::content::drop::install_into()))
        .child(
            Button::new("horizon-target")
                .w_full()
                .outline()
                .label(SharedString::from(target.name.clone()))
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, _| {
                    choices.iter().fold(menu, |menu, (id, name)| {
                        let horizon = horizon.clone();
                        let id = id.clone();
                        menu.item(PopupMenuItem::new(name.clone()).checked(id == selected).on_click(move |_, _, cx| {
                            InterfaceConfig::get_mut(cx).workspace.horizon_target = Some(id.clone());
                            // Whatever shows what it has looks at the new one
                            horizon.update(cx, |_, cx| cx.notify());
                        }))
                    })
                }),
        )
        .into_any_element()
}

impl Page for HorizonDiscoverPage {
    /// Skyline also runs Java mods, so with it there's a choice of where to look.
    fn controls(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !java_mods(&self.data, cx) {
            return None;
        }
        let provider = provider(&self.data, cx);
        let providers = providers(&self.data, cx);
        let tabs = TabBar::new("horizon-provider")
            .segmented()
            .selected_index(providers.iter().position(|shown| *shown == provider).unwrap_or(0))
            .children(providers.iter().map(|provider| Tab::new().label(provider.name())))
            .on_click(cx.listener(move |_, index: &usize, _, cx| {
                if let Some(provider) = providers.get(*index) {
                    InterfaceConfig::get_mut(cx).workspace.set_provider(GameId::Horizon, *provider);
                    cx.notify();
                }
            }));
        Some(tabs.into_any_element())
    }

    fn scrollable(&self, _: &App) -> bool {
        false
    }
}

impl Render for HorizonDiscoverPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let source = match provider(&self.data, cx) {
            DiscoverProvider::Modrinth => Some(Source::Modrinth),
            DiscoverProvider::CurseForge => Some(Source::Curseforge),
            _ => None,
        };
        if let Some(source) = source {
            let browse = match &self.browse {
                Some(browse) => browse.clone(),
                None => {
                    let browse = cx.new(|cx| SkylineBrowse::new(source, self.kind, &self.data, window, cx));
                    self.browse = Some(browse.clone());
                    browse
                },
            };
            browse.update(cx, |browse, cx| browse.set_source(source, cx));
            return browse.into_any_element();
        }
        if !Kind::ALL.contains(&self.kind) {
            self.set_kind(Kind::Mod, window, cx);
        }
        let theme = cx.theme().clone();
        let bg_opacity = InterfaceConfig::get(cx).bg_opacity();
        let scroll_handle = self.scroll_handle.clone();
        let count = match &self.data.horizon.read(cx).registry {
            Registry::Loaded(_) => self.found.len(),
            Registry::Failed(_) => 0,
            // Shown as placeholders
            Registry::Unloaded | Registry::Loading => 6,
        };
        let results = match &self.data.horizon.read(cx).registry {
            Registry::Failed(error) => {
                let title = t::instance::content::requesting_from_error("Horizon");
                v_flex()
                    .p_3()
                    .gap_3()
                    .items_start()
                    .child(ErrorAlert::new(title.into(), error.clone()))
                    .child(
                        Button::new("horizon-retry")
                            .icon(PandoraIcon::RefreshCcw)
                            .label(t::hytale::account::try_again())
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.data.horizon.update(cx, |state, cx| state.load_registry(cx));
                            })),
                    )
                    .into_any_element()
            },
            _ if count == 0 => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(t::hytale::browse::no_results())
                .into_any_element(),
            _ => h_flex()
                .image_cache(self.image_cache.clone())
                .size_full()
                .overflow_y_hidden()
                .child(
                    uniform_list("horizon-projects", count, cx.processor(Self::render_items))
                        .size_full()
                        .track_scroll(&scroll_handle),
                )
                .child(div().w_3().h_full().py_3().child(Scrollbar::vertical(&scroll_handle)))
                .into_any_element(),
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
        h_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(self.render_filters(cx))
            .child(content)
            .into_any_element()
    }
}

/// What Horizon says about a project, to agree to before it's installed.
struct ReviewState {
    data: DataEntities,
    project: Project,
    target: Instance,
    review: Option<Result<Review, SharedString>>,
    _task: Task<()>,
}

fn open_review(data: &DataEntities, project: Project, target: Instance, window: &mut Window, cx: &mut App) {
    let review = horizon::review(data, &target.id, &project, cx);
    let state = cx.new(|cx| ReviewState {
        data: data.clone(),
        project,
        target,
        review: None,
        _task: cx.spawn(async move |this: WeakEntity<ReviewState>, cx| {
            let review = review.await;
            _ = this.update(cx, |this, cx| {
                this.review = Some(review.map_err(SharedString::from));
                cx.notify();
            });
        }),
    });
    window.open_dialog(cx, move |dialog, _, cx| state.update(cx, |state, cx| state.render(dialog, cx)));
}

impl ReviewState {
    fn render(&self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let project = &self.project;
        let destination = match project.kind {
            Kind::Modpack => t::horizon::discover::pack_desc().to_owned(),
            _ => t::horizon::discover::into(&self.target.name),
        };
        let warning = |text: SharedString| {
            h_flex()
                .gap_2()
                .items_start()
                .p_3()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.warning.opacity(0.5))
                .bg(theme.warning.opacity(0.08))
                .text_sm()
                .child(
                    Icon::new(PandoraIcon::TriangleAlert)
                        .size_4()
                        .mt_0p5()
                        .flex_shrink_0()
                        .text_color(theme.warning),
                )
                .child(div().flex_1().min_w_0().child(text))
        };
        // Horizon's own words on native code go in the warning rather than being said twice
        let on_native = |fact: &&String| project.native && fact.starts_with("Native code");
        let native_warning = match &self.review {
            Some(Ok(review)) => review.about.iter().find(on_native).cloned(),
            _ => None,
        };
        let facts =
            match &self.review {
                None => h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(muted)
                    .child(Spinner::new().color(muted).with_size(px(16.)))
                    .child(t::horizon::discover::checking())
                    .into_any_element(),
                Some(Err(error)) => div().text_sm().text_color(theme.danger).child(error.clone()).into_any_element(),
                Some(Ok(review)) => v_flex()
                    .gap_3()
                    .children(review.reason.clone().map(|reason| warning(reason.into())))
                    .child(v_flex().gap_1p5().children(review.about.iter().filter(|fact| !on_native(fact)).map(
                        |fact| {
                            h_flex()
                                .gap_2()
                                .items_start()
                                .text_sm()
                                .text_color(muted)
                                .child(Icon::new(PandoraIcon::Info).size_4().mt_0p5().flex_shrink_0())
                                .child(div().flex_1().min_w_0().child(SharedString::from(fact.clone())))
                        },
                    )))
                    .into_any_element(),
            };
        let ready = matches!(&self.review, Some(Ok(review)) if review.installable());
        let state = cx.entity();
        dialog
            .title(SharedString::from(t::horizon::discover::install_title(&project.title)))
            .w(px(520.))
            .child(v_flex().gap_4().child(div().text_sm().child(destination)).child(facts).when(
                project.native,
                |body| {
                    let text = native_warning.unwrap_or_else(|| t::horizon::discover::native_desc().into());
                    body.child(warning(text.into()))
                },
            ))
            .footer(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        Button::new("cancel")
                            .flex_1()
                            .label(t::common::cancel())
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("install")
                            .flex_1()
                            .success()
                            .icon(PandoraIcon::Download)
                            .label(if project.native {
                                t::horizon::discover::install_native()
                            } else {
                                t::instance::content::install::label()
                            })
                            .disabled(!ready)
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                state.update(cx, |state, cx| state.install(window, cx));
                            }),
                    ),
            )
    }

    fn install(&self, window: &mut Window, cx: &mut App) {
        let request = Request::Install {
            instance: self.target.id.clone(),
            project: self.project.id.to_string(),
            native: self.project.native,
        };
        let title = self.project.title.clone();
        let error = t::hytale::browse::install_failed();
        horizon::change(&self.data, request, error, true, window, cx, move |answer, window, cx| {
            let message = match answer {
                Response::NativeModsOff => {
                    let message = SharedString::from(t::horizon::discover::native_off(&title));
                    (NotificationType::Warning, message)
                },
                _ => (NotificationType::Success, t::horizon::discover::installed(&title).into()),
            };
            window.push_notification(message, cx);
        });
    }
}

#[cfg(test)]
mod tests {
    // Not a glob: gpui exports its own `test` macro, which would shadow the standard one
    use super::{Arc, BTreeSet, Kind, Project, Sort, category_name, find};

    fn project(id: &str, kind: Kind, categories: &[&str], downloads: u64, published: &str, updated: &str) -> Project {
        Project {
            id: id.into(),
            title: id.replace('-', " ").into(),
            summary: "".into(),
            authors: "".into(),
            kind,
            native: false,
            icon: None,
            categories: categories.iter().map(|category| Arc::from(*category)).collect(),
            keywords: format!("{} {}", id.replace('-', " "), categories.join(" ")).into(),
            downloads,
            published: published.into(),
            updated: updated.into(),
        }
    }

    fn registry() -> Vec<Project> {
        vec![
            project("Big Map", Kind::Mod, &["map", "utility"], 900, "2026-01-01", "2026-05-01"),
            project("Map", Kind::Mod, &["map"], 10, "2026-03-01", "2026-04-01"),
            project("Mapper", Kind::Mod, &["utility"], 50, "2026-02-01", "2026-12-01"),
            project("Glow", Kind::Shader, &["shadows"], 999, "2026-06-01", "2026-06-01"),
        ]
    }

    fn titles(kind: Kind, categories: &[&str], search: &str, sort: Sort) -> Vec<String> {
        let registry = registry();
        let categories: BTreeSet<Arc<str>> = categories.iter().map(|category| Arc::from(*category)).collect();
        // The backend's keywords are lowercase
        let registry: Vec<_> = registry
            .into_iter()
            .map(|project| Project {
                keywords: project.keywords.to_lowercase().into(),
                ..project
            })
            .collect();
        find(&registry, kind, &categories, search, sort)
            .into_iter()
            .map(|index| registry[index].title.to_string())
            .collect()
    }

    #[test]
    fn a_search_puts_the_closest_names_first() {
        assert_eq!(titles(Kind::Mod, &[], "map", Sort::Relevance), ["Map", "Mapper", "Big Map"]);
        // Every word has to be there, in any order and case
        assert_eq!(titles(Kind::Mod, &[], " MAP  big ", Sort::Relevance), ["Big Map"]);
        assert!(titles(Kind::Mod, &[], "map nothing", Sort::Relevance).is_empty());
    }

    #[test]
    fn without_a_search_the_most_downloaded_come_first() {
        assert_eq!(titles(Kind::Mod, &[], "", Sort::Relevance), ["Big Map", "Mapper", "Map"]);
        assert_eq!(titles(Kind::Shader, &[], "", Sort::Relevance), ["Glow"]);
        assert!(titles(Kind::Modpack, &[], "", Sort::Relevance).is_empty());
    }

    #[test]
    fn sorting_overrides_how_close_a_name_is() {
        assert_eq!(titles(Kind::Mod, &[], "map", Sort::Downloads), ["Big Map", "Mapper", "Map"]);
        assert_eq!(titles(Kind::Mod, &[], "map", Sort::Updated), ["Mapper", "Big Map", "Map"]);
        assert_eq!(titles(Kind::Mod, &[], "map", Sort::Newest), ["Map", "Mapper", "Big Map"]);
    }

    #[test]
    fn any_of_the_picked_categories_will_do() {
        assert_eq!(titles(Kind::Mod, &["utility"], "", Sort::Relevance), ["Big Map", "Mapper"]);
        assert_eq!(titles(Kind::Mod, &["map", "utility"], "", Sort::Relevance), ["Big Map", "Mapper", "Map"]);
    }

    #[test]
    fn categories_read_as_words() {
        assert_eq!(category_name("game-mechanics"), "Game mechanics");
        assert_eq!(category_name(""), "");
    }
}
