//! An instance's mods, resource packs, datapacks or shaders. Skyline also has the Java mods in its
//! `mods` folder and in the folders it sorts them into. What comes from Horizon's own registry is
//! listed with them, and switched and removed by its launcher.
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use bridge::{
    horizon::{
        Content, FolderRequest, FolderResponse, GAME_VERSION, Installed, Instance, Kind, Request, Response,
        SkylineMods, is_server,
    },
    install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget},
    instance::{
        ContentFolder, ContentSummary, ContentUpdateContext, ContentUpdateStatus, InstanceContentID,
        InstanceContentSummary, InstanceStatus, UNKNOWN_CONTENT_SUMMARY,
    },
    modal_action::ModalAction,
    safe_path::SafePath,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Sizable, WindowExt,
    button::{Button, ButtonVariants, DropdownButton},
    h_flex,
    input::SelectAll,
    list::{List, ListState},
    menu::PopupMenuItem,
    notification::NotificationType,
    select::{Select, SelectEvent, SelectState},
    switch::Switch,
    v_flex,
};
use rustc_hash::FxHashMap;
use schema::{
    content::{ContentInstallReason, ContentSource},
    loader::Loader,
};
use ustr::Ustr;

use crate::{
    component::{
        content_list::{ContentListDelegate, HorizonFiles, HorizonRow},
        named_dropdown::NamedDropdown,
    },
    entity::{
        DataEntities,
        horizon::{self, FolderChanged, ask_folder},
    },
    interface_config::{InstanceContentSortKey, InterfaceConfig},
    pages::instance::content_subpage::{Changed, ContentType},
    workspace::DiscoverProvider,
};

/// The heading of what's from Horizon's own registry.
const HORIZON: &str = "Horizon";

/// Everything there is to list: what a row shows, and what's behind it.
#[derive(Default)]
struct Entries {
    summaries: Vec<InstanceContentSummary>,
    rows: FxHashMap<u64, HorizonRow>,
}

impl Entries {
    fn packs(&self) -> impl Iterator<Item = (&InstanceContentSummary, &Arc<Path>)> {
        self.local()
            .filter(|(summary, row, _)| row.knows_version(summary))
            .map(|(summary, _, path)| (summary, path))
    }

    /// The archives Pandora may replace, with the rows that have their loader and version.
    fn local(&self) -> impl Iterator<Item = (&InstanceContentSummary, &HorizonRow, &Arc<Path>)> {
        self.summaries.iter().filter_map(|summary| {
            let row = self.rows.get(&summary.filename_hash)?;
            Some((summary, row, row.pack_path(summary)?))
        })
    }
}

/// The kind of content something from the registry is, going by the folder it's in.
fn registry_folder(file: &str) -> ContentFolder {
    match file.split(['/', '\\']).next() {
        Some("resourcepacks") => ContentFolder::ResourcePacks,
        Some("shaderpacks") => ContentFolder::Shaders,
        _ => ContentFolder::Mods,
    }
}

/// A row for what only Horizon's launcher knows about, such as a mod in a folder of its own.
fn registry_summary(
    folder: ContentFolder,
    installed: &Installed,
    switchable: bool,
    mods_on: &[String],
) -> Option<InstanceContentSummary> {
    let mut hasher = DefaultHasher::new();
    ("registry", &installed.project).hash(&mut hasher);
    let title: Arc<str> = if installed.title.is_empty() {
        installed.project.as_str().into()
    } else {
        installed.title.as_str().into()
    };
    let filename: Arc<str> = if installed.file.is_empty() {
        installed.project.as_str().into()
    } else {
        installed.file.as_str().into()
    };
    let summary = ContentSummary {
        name: Some(title.clone()),
        version_str: installed.number.as_str().into(),
        ..ContentSummary::clone(&UNKNOWN_CONTENT_SUMMARY)
    };
    let can_toggle = switchable && folder == ContentFolder::Mods;
    Some(InstanceContentSummary {
        content_summary: summary.into(),
        id: InstanceContentID::dangling(),
        lowercase_search_keys: [title.to_lowercase().into(), filename.to_lowercase().into()].into(),
        filename_hash: hasher.finish(),
        modified_unix_ms: 0,
        content_folder: folder,
        relative_path: SafePath::new(&filename.replace('\\', "/"))?,
        filename,
        can_toggle,
        enabled: !can_toggle || mods_on.contains(&installed.project),
        content_source: ContentSource::Manual,
        update: ContentUpdateContext::new(ContentUpdateStatus::ManualInstall, Loader::Vanilla, ""),
        disabled_children: Default::default(),
        label: Default::default(),
        child_labels: Default::default(),
    })
}

fn entries(
    instance: &Instance,
    folder: ContentFolder,
    files: &[Content],
    mods_on: &[String],
    installed: &[Installed],
) -> Entries {
    let mut entries = Entries {
        summaries: Vec::with_capacity(files.len()),
        rows: Default::default(),
    };
    let mut installed: FxHashMap<PathBuf, _> = installed
        .iter()
        .filter(|item| registry_folder(&item.file) == folder)
        .map(|item| {
            let file = if item.file.is_empty() {
                &item.project
            } else {
                &item.file
            };
            (instance.home.join(file.replace('\\', "/")), item)
        })
        .collect();
    for file in files {
        let registry = installed.remove(file.path.as_ref()).map(|item| item.project.clone());
        let mut summary = file.summary.clone();
        // The shared summary strips .disabled from its hash. Both files can exist,
        // and Horizon routes actions by this key rather than by an instance content ID.
        let mut hasher = DefaultHasher::new();
        ("file", &file.path).hash(&mut hasher);
        summary.filename_hash = hasher.finish();
        // Its launcher would lose track of a pack it installed if that got another name
        summary.can_toggle &= registry.is_none();
        let section = match (&registry, folder) {
            (Some(_), _) => HORIZON.into(),
            (None, ContentFolder::Mods) if file.loader == Loader::Vanilla => {
                t::instance::content::label::other().into()
            },
            (None, _) => format!("{} {}", file.loader.pretty_name(), file.version).into(),
        };
        let row = HorizonRow {
            path: Some(file.path.clone()),
            registry,
            loader: file.loader,
            version: file.version,
            section,
        };
        entries.rows.insert(summary.filename_hash, row);
        entries.summaries.push(summary);
    }
    for installed in installed.into_values() {
        let Some(summary) = registry_summary(folder, installed, instance.java.is_none(), mods_on) else {
            continue;
        };
        entries.rows.insert(
            summary.filename_hash,
            HorizonRow {
                path: None,
                registry: Some(installed.project.clone()),
                loader: Loader::Vanilla,
                version: Ustr::default(),
                section: HORIZON.into(),
            },
        );
        entries.summaries.push(summary);
    }
    entries
}

fn add_label(provider: DiscoverProvider) -> SharedString {
    match provider {
        DiscoverProvider::Modrinth => t::instance::content::install::from_modrinth().into(),
        DiscoverProvider::CurseForge => t::instance::content::install::from_curseforge().into(),
        provider => t::horizon::content::add_from(provider.name()).into(),
    }
}

pub struct HorizonContentSubpage {
    data: DataEntities,
    instance: Instance,
    content_type: ContentType,
    loaded: bool,
    error: Option<SharedString>,
    entries: Entries,
    list: Entity<ListState<ContentListDelegate>>,
    sort_dropdown: Entity<SelectState<NamedDropdown<InstanceContentSortKey>>>,
    file_drag_over: bool,
    _load_task: Task<()>,
    _worlds_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl HorizonContentSubpage {
    pub fn new(
        instance: &Instance,
        content_type: ContentType,
        data: &DataEntities,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let home = instance.home.clone();
        let files = HorizonFiles {
            instance: instance.id.as_str().into(),
            home: home.as_path().into(),
            rows: Default::default(),
            worlds: Default::default(),
            locked: false,
            sections: Vec::new(),
        };
        let enabled_first = content_type.sort_enabled_first(InterfaceConfig::get(cx));
        let sort_key = content_type.saved_sort_key(cx);
        let list =
            ContentListDelegate::for_horizon(files, content_type.content_folder(), data, sort_key, enabled_first);
        let list = cx.new(|cx| ListState::new(list, window, cx).selectable(false).searchable(true));
        let sort_dropdown = content_type.sort_dropdown(window, cx);
        let subscriptions = vec![
            cx.subscribe(
                &sort_dropdown,
                |page, _, event: &SelectEvent<NamedDropdown<InstanceContentSortKey>>, cx| {
                    if let SelectEvent::Confirm(Some(sort_key)) = event {
                        page.content_type.set_sort_key(InterfaceConfig::get_mut(cx), *sort_key);
                        page.update_list(cx);
                    }
                },
            ),
            cx.observe(&data.horizon, |page, _, cx| page.update_list(cx)),
            cx.subscribe(&data.horizon, move |page, _, FolderChanged(changed), cx| {
                if *changed == home {
                    page.load(cx);
                }
            }),
            // Files are also put in by hand, and sorted by the game
            cx.observe_window_activation(window, |page, window, cx| {
                if window.is_window_active() {
                    page.load(cx);
                }
            }),
        ];
        let mut page = Self {
            data: data.clone(),
            instance: instance.clone(),
            content_type,
            loaded: false,
            error: None,
            entries: Entries::default(),
            list,
            sort_dropdown,
            file_drag_over: false,
            _load_task: Task::ready(()),
            _worlds_task: Task::ready(()),
            _subscriptions: subscriptions,
        };
        page.load(cx);
        page
    }

    /// Whether these are datapacks to add to worlds. A server's are its world's already.
    fn is_library(&self) -> bool {
        self.folder() == ContentFolder::Datapacks && !is_server(&self.instance.id)
    }

    /// Finds the worlds datapacks can be added to.
    fn load_worlds(&mut self, cx: &mut Context<Self>) {
        if !self.is_library() {
            return;
        }
        let home: Arc<Path> = self.instance.home.as_path().into();
        let answer = ask_folder(&self.data.backend_handle, home.clone(), FolderRequest::Worlds);
        self._worlds_task = cx.spawn(async move |page, cx| {
            let Ok(FolderResponse::Worlds(worlds)) = answer.await else {
                return;
            };
            let saves = home.join("saves");
            let worlds = worlds.iter().map(|world| (world.title.clone(), world.path(&saves).into())).collect();
            _ = page.update(cx, |page, cx| {
                page.list.update(cx, |list, _| {
                    if let Some(horizon) = list.delegate_mut().horizon_mut() {
                        horizon.worlds = worlds;
                    }
                });
            });
        });
    }

    /// What's on screen stays there meanwhile.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.load_worlds(cx);
        let folder = self.folder();
        let home: Arc<Path> = self.instance.home.as_path().into();
        let backend = self.data.backend_handle.clone();
        let files = ask_folder(&backend, home.clone(), FolderRequest::Content(folder));
        // Horizon goes online for this, which takes a second or more
        // It only knows what it put in instances, not in servers
        let installed = (!is_server(&self.instance.id))
            .then(|| horizon::send(&self.data, Request::Installed(self.instance.id.clone()), cx));
        let generation = self.data.horizon.read(cx).generation();
        self._load_task = cx.spawn(async move |page, cx| {
            let files = files.await;
            _ = page.update(cx, |page, cx| page.show_known(&files, generation, cx));
            let installed = match installed {
                Some(installed) => installed.await,
                None => Ok(Response::Installed(Vec::new())),
            };
            let Ok(packs) = page.update(cx, |page, cx| {
                if generation != page.data.horizon.read(cx).generation() {
                    return Vec::new();
                }
                let complete =
                    matches!((&files, &installed), (Ok(FolderResponse::Content { .. }), Ok(Response::Installed(_))));
                page.show(&files, installed, cx);
                if !complete {
                    return Vec::new();
                }
                page.entries
                    .local()
                    .map(|(summary, row, path)| Content {
                        path: path.clone(),
                        sorted: None,
                        loader: row.loader,
                        version: row.version,
                        summary: summary.clone(),
                    })
                    .collect()
            }) else {
                return;
            };
            // Only ask about local archives after checking ownership against the fresh registry.
            if !packs.is_empty()
                && let Ok(FolderResponse::Identified(true)) =
                    ask_folder(&backend, home.clone(), FolderRequest::Identify(packs)).await
            {
                let files = ask_folder(&backend, home, FolderRequest::Content(folder)).await;
                _ = page.update(cx, |page, cx| page.show_known(&files, generation, cx));
            }
        });
    }

    /// Shows the folder without waiting for Horizon, when it's known which files are Horizon's.
    fn show_known(&mut self, files: &Result<FolderResponse, String>, generation: u64, cx: &mut Context<Self>) {
        let Ok(FolderResponse::Content { files, mods_on }) = files else {
            return;
        };
        let folder = self.folder();
        let state = self.data.horizon.read(cx);
        if state.generation() != generation {
            return;
        }
        let Some(known) = state.known_content(&self.instance, folder, files) else {
            return;
        };
        self.entries = entries(&self.instance, folder, files, mods_on, known);
        self.loaded = true;
        self.error = None;
        self.update_list(cx);
    }

    fn show(
        &mut self,
        files: &Result<FolderResponse, String>,
        installed: Result<Response, String>,
        cx: &mut Context<Self>,
    ) {
        let folder = self.folder();
        match (files, installed) {
            (Ok(FolderResponse::Content { files, mods_on }), Ok(Response::Installed(installed))) => {
                self.entries = entries(&self.instance, folder, files, mods_on, &installed);
                self.error = None;
                self.data.horizon.update(cx, |state, _| {
                    state.keep_content(&self.instance.id, folder, files, installed);
                });
            },
            // Keep the cached list offline only if the current folder still matches it.
            (Ok(FolderResponse::Content { files, .. }), Err(_))
                if self.loaded
                    && self.error.is_none()
                    && self.data.horizon.read(cx).known_content(&self.instance, folder, files).is_some() => {},
            (Err(error), _) => self.error = Some(error.clone().into()),
            (_, Err(error)) => self.error = Some(error.into()),
            _ => self.error = Some(t::horizon::interrupted().into()),
        }
        if self.error.is_some() {
            self.entries = Entries::default();
        }
        self.loaded = true;
        self.update_list(cx);
    }

    fn folder(&self) -> ContentFolder {
        self.content_type.content_folder()
    }

    fn update_list(&mut self, cx: &mut Context<Self>) {
        if !self.loaded {
            return;
        }
        let config = InterfaceConfig::get(cx);
        let enabled_first = self.content_type.sort_enabled_first(config);
        let sort_key = self.content_type.saved_sort_key(cx);
        let locked = self.running(cx);
        let entries = &self.entries;
        // Only mods are for a loader and version. The newest come first, and what's in none last
        let mut sections: Vec<SharedString> = Vec::new();
        if self.folder() == ContentFolder::Mods {
            let known = std::iter::once(HORIZON.into())
                .chain(SkylineMods::ALL.into_iter().map(|mods| mods.name().into()))
                .chain(std::iter::once(t::instance::content::label::other().into()));
            sections.extend(known.filter(|name| entries.rows.values().any(|row| row.section == *name)));
        }
        self.list.update(cx, |list, cx| {
            let list = list.delegate_mut();
            if let Some(horizon) = list.horizon_mut() {
                horizon.rows = entries.rows.clone();
                horizon.locked = locked;
                horizon.sections = sections;
            }
            list.set_sort_options(sort_key, enabled_first);
            list.set_content(&entries.summaries, cx);
            cx.notify();
        });
        cx.notify();
    }

    fn kind(&self) -> Kind {
        match self.folder() {
            ContentFolder::ResourcePacks => Kind::Resource,
            ContentFolder::Shaders => Kind::Shader,
            ContentFolder::Datapacks => Kind::Datapack,
            _ => Kind::Mod,
        }
    }

    /// Java mods are files to Skyline alone. Packs are to any Horizon.
    fn takes_files(&self, cx: &App) -> bool {
        self.folder() != ContentFolder::Mods || self.data.horizon.read(cx).runs_java_mods(&self.instance.id, cx)
    }

    fn running(&self, cx: &App) -> bool {
        self.data.horizon.read(cx).status(&self.instance.id) != InstanceStatus::NotRunning
    }

    fn add(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        if self.running(cx) {
            let message = SharedString::from(t::horizon::content::close_first());
            window.push_notification((NotificationType::Warning, message), cx);
            return;
        }
        let extension = if self.folder() == ContentFolder::Mods {
            "jar"
        } else {
            "zip"
        };
        let fits = |path: &&PathBuf| {
            path.is_file() && path.extension().is_some_and(|found| found.eq_ignore_ascii_case(extension))
        };
        let files: Vec<_> = paths
            .iter()
            .filter(fits)
            .map(|path| ContentInstallFile {
                replace_old: None,
                path: ContentInstallPath::InContentFolder {
                    folder: Some(self.folder()),
                    path: None,
                },
                download: ContentDownload::File { path: path.clone() },
                content_source: ContentSource::Manual,
                reason: ContentInstallReason::Standalone,
            })
            .collect();
        if files.len() < paths.len() {
            let message = SharedString::from(t::horizon::content::wrong_files(extension));
            window.push_notification((NotificationType::Warning, message), cx);
        }
        if files.is_empty() {
            return;
        }
        let content = ContentInstall {
            target: InstallTarget::Folder(self.instance.home.as_path().into()),
            loader: Loader::Vanilla,
            minecraft_version: Ustr::from(GAME_VERSION),
            files: files.into(),
        };
        horizon::install_files(&self.data, &self.instance.home, content, window, cx).detach();
    }

    fn add_from_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(self.content_type.install_select().into()),
        });
        cx.spawn_in(window, async move |page, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                _ = page.update_in(cx, |page, window, cx| page.add(&paths, window, cx));
            }
        })
        .detach();
    }

    fn browse(&mut self, provider: DiscoverProvider, window: &mut Window, cx: &mut Context<Self>) {
        super::discover_for(&self.data, &self.instance, self.kind(), provider, window, cx);
    }

    fn add_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let skyline = self.data.horizon.read(cx).runs_java_mods(&self.instance.id, cx);
        // Horizon's own registry has no datapacks
        let datapacks = self.folder() == ContentFolder::Datapacks;
        let from_sites = self.instance.takes_content() && (skyline || !datapacks);
        // Its launcher only installs into instances
        let from_horizon = from_sites && !datapacks && !is_server(&self.instance.id);
        let files = self.takes_files(cx);
        if !from_sites && !files {
            return None;
        }
        let page = cx.entity();
        let button = if from_sites {
            let provider = InterfaceConfig::get(cx).workspace.provider(schema::game::GameId::Horizon);
            let provider = match provider {
                _ if !skyline => DiscoverProvider::Horizon,
                DiscoverProvider::Horizon if !from_horizon => DiscoverProvider::Modrinth,
                provider => provider,
            };
            Button::new("horizon-add")
                .label(add_label(provider))
                .on_click(cx.listener(move |page, _, window, cx| page.browse(provider, window, cx)))
        } else {
            Button::new("horizon-add")
                .label(t::instance::content::install::from_file())
                .on_click(cx.listener(|page, _, window, cx| page.add_from_file(window, cx)))
        };
        Some(
            DropdownButton::new("horizon-add-menu")
                .success()
                .small()
                .button(button.compact())
                .dropdown_menu(move |mut menu, window, _| {
                    let providers = DiscoverProvider::for_game(schema::game::GameId::Horizon).iter().copied();
                    let offered = |provider: &DiscoverProvider| {
                        if *provider == DiscoverProvider::Horizon {
                            from_horizon
                        } else {
                            from_sites && skyline
                        }
                    };
                    for provider in providers.filter(offered) {
                        menu = menu.item(PopupMenuItem::new(add_label(provider)).on_click(window.listener_for(
                            &page,
                            move |page, _, window, cx| {
                                page.browse(provider, window, cx);
                            },
                        )));
                    }
                    menu.when(files, |menu| {
                        menu.item(PopupMenuItem::new(t::instance::content::install::from_file()).on_click(
                            window.listener_for(&page, |page, _, window, cx| {
                                page.add_from_file(window, cx);
                            }),
                        ))
                    })
                }),
        )
    }

    fn check_updates(&self, window: &mut Window, cx: &mut App) {
        let modal_action = ModalAction::default();
        let content = self.entries.local().filter(|(summary, row, _)| row.knows_version(summary));
        let content = content.map(|(item, row, _)| (item.content_summary.clone(), row.loader, row.version));
        let request = FolderRequest::CheckUpdates(content.collect());
        horizon::work_in_folder(&self.data, &self.instance.home, request, modal_action.clone(), cx);
        let title = t::instance::content::update::check::title().into();
        let error = t::instance::content::update::check::error().into();
        crate::modals::generic::show_modal(window, cx, title, error, modal_action);
    }

    fn update_all_label(&self, count: usize) -> String {
        match self.folder() {
            ContentFolder::ResourcePacks => t::instance::content::update_all_resourcepacks(count),
            ContentFolder::Shaders => t::instance::content::update_all_shaders(count),
            ContentFolder::Datapacks => t::instance::content::update_all_datapacks(count),
            _ => t::instance::content::update_all_mods(count),
        }
    }
}

impl Render for HorizonContentSubpage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.list.read(cx).delegate().labels_changed(cx) {
            self.update_list(cx);
        }
        let theme = cx.theme().clone();
        let bg_opacity = InterfaceConfig::get(cx).bg_opacity();
        if !cx.has_active_drag() {
            self.file_drag_over = false;
        }

        // Horizon's launcher keeps the mods up to date
        let packs = self.entries.packs().next().is_some();
        let updatable = self.list.read(cx).delegate().updatable();
        let header = h_flex()
            .gap_3()
            .mb_1()
            .ml_1()
            .child(div().text_lg().child(self.content_type.title()))
            .when(packs, |header| {
                header.child(
                    Button::new("update_check")
                        .label(t::instance::content::update::check::label(false))
                        .success()
                        .compact()
                        .small()
                        .on_click(cx.listener(|page, _, window, cx| page.check_updates(window, cx))),
                )
            })
            .children(self.add_button(cx))
            .when(!updatable.is_empty(), |header| {
                header.child(
                    Button::new("update_all")
                        .label(self.update_all_label(updatable.len()))
                        .success()
                        .compact()
                        .small()
                        .on_click(cx.listener(move |page, _, window, cx| {
                            let updatable = updatable.clone();
                            page.list.update(cx, |list, cx| {
                                list.delegate().update_horizon(updatable, window, cx);
                                cx.notify();
                            });
                        })),
                )
            });
        // The same choices a Minecraft instance's list has
        let changed: Changed = {
            let page = cx.weak_entity();
            Rc::new(move |cx| {
                _ = page.update(cx, |page, cx| {
                    page.list.update(cx, |_, cx| cx.notify());
                    cx.notify();
                });
            })
        };
        let enabled_first = self.content_type.sort_enabled_first(InterfaceConfig::get(cx));
        let controls = h_flex()
            .cursor_default()
            .block_mouse_except_scroll()
            .gap_3()
            .items_center()
            .child(self.content_type.label_toggles(changed.clone(), cx))
            .child(
                div().child(Select::new(&self.sort_dropdown).small().title_prefix(t::instance::content::sort_prefix())),
            )
            .child(div().child(self.content_type.view_menu(changed, cx)))
            .child(
                h_flex()
                    .gap_1()
                    .child(div().text_sm().child(t::instance::content::enabled_first()))
                    .child(Switch::new("enabled_first").checked(enabled_first).on_click(cx.listener(
                        |page, checked: &bool, _, cx| {
                            page.content_type.set_sort_enabled_first(InterfaceConfig::get_mut(cx), *checked);
                            page.update_list(cx);
                        },
                    ))),
            )
            .absolute()
            .top(px(4.0))
            .right(px(12.0));

        let area = div()
            .id("horizon-content-area")
            .relative()
            .size_full()
            .border_1()
            .rounded(theme.radius)
            .border_color(theme.border)
            .bg(theme.group_box.opacity(bg_opacity * 0.4))
            .child(List::new(&self.list).search_placeholder(t::common::search()))
            .child(controls)
            .on_click({
                let list = self.list.clone();
                move |_, _, cx| {
                    list.update(cx, |list, cx| {
                        list.delegate_mut().clear_selection();
                        cx.notify();
                    });
                }
            })
            .key_context("Input")
            .on_action({
                let list = self.list.clone();
                move |_: &SelectAll, _, cx| {
                    list.update(cx, |list, cx| {
                        list.delegate_mut().select_all();
                        cx.notify();
                    });
                }
            })
            .when(self.takes_files(cx), |area| {
                area.on_drag_move(cx.listener(|page, event: &DragMoveEvent<ExternalPaths>, window, cx| {
                    let over = event.bounds.contains(&event.event.position);
                    crate::component::file_drop::set_over_content(over, window, cx);
                    if page.file_drag_over != over {
                        page.file_drag_over = over;
                        cx.notify();
                    }
                }))
                .on_drop(cx.listener(|page, paths: &ExternalPaths, window, cx| {
                    page.file_drag_over = false;
                    crate::component::file_drop::set_over_content(false, window, cx);
                    page.add(paths.paths(), window, cx);
                }))
            })
            .when(self.file_drag_over && cx.has_active_drag(), |area| {
                let hint = t::instance::content::drop::into(&self.instance.name).into();
                area.child(crate::component::file_drop::drop_overlay("horizon-content-drop", hint, cx))
            });

        let hint = (self.folder() == ContentFolder::Datapacks).then(|| {
            if self.is_library() {
                t::instance::content::datapacks::hint()
            } else {
                t::instance::content::datapacks::server_hint()
            }
        });
        v_flex()
            .p_4()
            .size_full()
            .child(header)
            .children(
                self.error
                    .clone()
                    .map(|error| div().ml_1().mb_2().text_sm().text_color(theme.danger).child(error)),
            )
            .children(
                hint.and_then(|hint| crate::explained(hint, cx))
                    .map(|hint| div().ml_1().mb_2().text_sm().text_color(theme.muted_foreground).child(hint)),
            )
            .child(area)
    }
}

#[cfg(test)]
mod tests {
    use super::{Content, ContentFolder, Installed, Instance, Loader, entries, registry_summary};

    #[test]
    fn horizon_pack_actions_distinguish_disabled_files_and_registry_ownership() {
        let instance: Instance = serde_json::from_str(r#"{"id":"a","home":"game","name":"A"}"#).unwrap();
        let folder = ContentFolder::ResourcePacks;
        let pack = Installed {
            project: "my-pack".into(),
            file: r"resourcepacks\pack.zip".into(),
            ..Default::default()
        };
        let mut summary = registry_summary(folder, &pack, false, &[]).unwrap();
        summary.can_toggle = true;
        let files = ["pack.zip", "pack.zip.disabled"].map(|name| Content {
            sorted: None,
            loader: Loader::Vanilla,
            version: Default::default(),
            path: instance.home.join("resourcepacks").join(name).into(),
            summary: summary.clone(),
        });
        let list = entries(&instance, folder, &files, &[], &[pack]);
        assert_eq!(list.rows.len(), 2);
        assert_eq!(list.summaries.len(), 2);
        for (index, summary) in list.summaries.iter().enumerate() {
            let row = &list.rows[&summary.filename_hash];
            assert_eq!(row.path.as_ref(), Some(&files[index].path));
            assert_eq!(row.registry.as_deref(), (index == 0).then_some("my-pack"));
            assert_eq!(summary.can_toggle, index == 1);
        }
    }
    #[test]
    fn only_local_archives_are_sent_for_project_lookup_and_updates() {
        let instance: Instance = serde_json::from_str(r#"{"id":"a","home":"game","name":"A"}"#).unwrap();
        let folder = ContentFolder::ResourcePacks;
        let managed = Installed {
            project: "managed".into(),
            file: "resourcepacks/managed.zip".into(),
            ..Default::default()
        };
        let files = ["managed.zip", "local.zip.disabled", "folder", "unknown.zip"].map(|name| {
            let mut summary = registry_summary(folder, &managed, false, &[]).unwrap();
            summary.can_toggle = name != "folder";
            if name != "unknown.zip" {
                std::sync::Arc::make_mut(&mut summary.content_summary).hash = [1; 20];
            }
            Content {
                sorted: None,
                loader: Loader::Vanilla,
                version: Default::default(),
                path: instance.home.join("resourcepacks").join(name).into(),
                summary,
            }
        });
        let entries = entries(&instance, folder, &files, &[], &[managed]);
        let paths: Vec<_> = entries.packs().map(|(_, path)| path).collect();
        assert_eq!(paths, vec![&files[1].path]);
    }
    #[test]
    fn version_dialog_rechecks_the_game_and_pack_before_installing() {
        let instance: Instance = serde_json::from_str(r#"{"id":"a","home":"game","name":"A"}"#).unwrap();
        let folder = ContentFolder::Shaders;
        let pack = Installed {
            project: "shader".into(),
            file: "shaderpacks/test.zip".into(),
            ..Default::default()
        };
        let mut summary = registry_summary(folder, &pack, false, &[]).unwrap();
        summary.can_toggle = true;
        std::sync::Arc::make_mut(&mut summary.content_summary).hash = [7; 20];
        let file = Content {
            sorted: None,
            loader: Loader::Vanilla,
            version: Default::default(),
            path: instance.home.join(&pack.file).into(),
            summary,
        };
        let entries = entries(&instance, folder, &[file], &[], &[]);
        let key = entries.summaries[0].filename_hash;
        let mut files = super::HorizonFiles {
            instance: "a".into(),
            home: instance.home.into(),
            rows: entries.rows,
            locked: false,
            sections: Vec::new(),
            worlds: Vec::new(),
        };
        assert!(files.validate_pack(&entries.summaries, key, &[7; 20]).is_ok());
        assert!(files.validate_pack(&entries.summaries, key, &[8; 20]).is_err());
        files.locked = true;
        assert!(files.validate_pack(&entries.summaries, key, &[7; 20]).is_err());
        files.locked = false;
        files.rows.get_mut(&key).unwrap().registry = Some(pack.project);
        assert!(files.validate_pack(&entries.summaries, key, &[7; 20]).is_err());
    }
    #[test]
    fn cached_registry_cannot_claim_new_or_replaced_packs_as_manual() {
        let instance: Instance = serde_json::from_str(r#"{"id":"a","home":"game","name":"A"}"#).unwrap();
        let folder = ContentFolder::ResourcePacks;
        let managed = Installed {
            project: "managed".into(),
            file: r"resourcepacks\managed.zip".into(),
            ..Default::default()
        };
        let file = |name: &str, hash: u8| {
            let mut summary = registry_summary(folder, &managed, false, &[]).unwrap();
            summary.can_toggle = true;
            std::sync::Arc::make_mut(&mut summary.content_summary).hash = [hash; 20];
            Content {
                sorted: None,
                loader: Loader::Vanilla,
                version: Default::default(),
                path: instance.home.join("resourcepacks").join(name).into(),
                summary,
            }
        };
        let mut state = super::horizon::HorizonState::new(bridge::handle::create_pair().1);
        state.keep_content(&instance.id, folder, &[file("manual.zip", 1)], vec![managed.clone()]);
        assert!(state.known_content(&instance, folder, &[file("manual.zip", 1)]).is_some());
        assert!(state.known_content(&instance, folder, &[file("manual.zip", 2)]).is_none());
        assert!(state.known_content(&instance, folder, &[file("fresh.zip", 3)]).is_none());
        let files = [file("managed.zip", 4)];
        let known = state.known_content(&instance, folder, &files).unwrap();
        assert_eq!(entries(&instance, folder, &files, &[], known).packs().count(), 0);
    }
}
