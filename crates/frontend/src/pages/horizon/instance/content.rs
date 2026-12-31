//! An instance's mods, resource packs or shaders. What comes from Horizon's own registry is switched and
//! removed by its launcher, and packs put there by hand are files like a Minecraft instance's.
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use bridge::{
    horizon::{Content, FolderRequest, FolderResponse, Installed, Instance, Kind},
    install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget},
    instance::{
        ContentFolder, ContentSummary, ContentUpdateContext, ContentUpdateStatus, InstanceContentID,
        InstanceContentSummary, InstanceStatus, UNKNOWN_CONTENT_SUMMARY,
    },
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
};

/// Everything there is to list: what a row shows, and what's behind it.
struct Entries {
    summaries: Vec<InstanceContentSummary>,
    rows: FxHashMap<u64, HorizonRow>,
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
    let filename: Arc<str> = installed.file.as_str().into();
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
        relative_path: SafePath::new(&installed.file)?,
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
    let mut installed: Vec<&Installed> =
        installed.iter().filter(|installed| registry_folder(&installed.file) == folder).collect();
    for file in files {
        let known = installed.iter().position(|installed| instance.home.join(&installed.file) == *file.path);
        let registry = known.map(|index| installed.swap_remove(index).project.clone());
        let mut summary = file.summary.clone();
        // Its launcher would lose track of a pack it installed if that got another name
        summary.can_toggle &= registry.is_none();
        let row = HorizonRow {
            path: Some(file.path.clone()),
            registry,
        };
        entries.rows.insert(summary.filename_hash, row);
        entries.summaries.push(summary);
    }
    for installed in installed {
        let Some(summary) = registry_summary(folder, installed, instance.java.is_none(), mods_on) else {
            continue;
        };
        let row = HorizonRow {
            path: None,
            registry: Some(installed.project.clone()),
        };
        entries.rows.insert(summary.filename_hash, row);
        entries.summaries.push(summary);
    }
    entries
}

pub struct HorizonContentSubpage {
    data: DataEntities,
    instance: Instance,
    content_type: ContentType,
    /// What's in the folders, once they've been read.
    files: Option<Arc<[Content]>>,
    mods_on: Arc<[String]>,
    error: Option<SharedString>,
    entries: Entries,
    list: Entity<ListState<ContentListDelegate>>,
    sort_dropdown: Entity<SelectState<NamedDropdown<InstanceContentSortKey>>>,
    file_drag_over: bool,
    _load_task: Task<()>,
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
            locked: false,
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
            // What the registry has put here is known a little later
            cx.observe(&data.horizon, |page, _, cx| page.update_rows(cx)),
            cx.subscribe(&data.horizon, move |page, _, FolderChanged(changed), cx| {
                if *changed == home {
                    page.load(cx);
                }
            }),
            // Files are also put in by hand
            cx.observe_window_activation(window, |page, window, cx| {
                if window.is_window_active() {
                    page.load(cx);
                }
            }),
        ];
        data.horizon.update(cx, |state, cx| state.load_installed(&instance.id, cx));
        let mut page = Self {
            data: data.clone(),
            instance: instance.clone(),
            content_type,
            files: None,
            mods_on: Arc::from([]),
            error: None,
            entries: entries(instance, content_type.content_folder(), &[], &[], &[]),
            list,
            sort_dropdown,
            file_drag_over: false,
            _load_task: Task::ready(()),
            _subscriptions: subscriptions,
        };
        page.load(cx);
        page
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let request = FolderRequest::Content(self.folder());
        let answer = ask_folder(&self.data.backend_handle, self.instance.home.as_path().into(), request);
        self._load_task = cx.spawn(async move |page, cx| {
            let answer = answer.await;
            _ = page.update(cx, |page, cx| {
                page.error = None;
                match answer {
                    Ok(FolderResponse::Content { files, mods_on }) => {
                        page.files = Some(files);
                        page.mods_on = mods_on;
                    },
                    Ok(_) => {},
                    Err(error) => page.error = Some(error.into()),
                }
                page.update_rows(cx);
            });
        });
    }

    fn folder(&self) -> ContentFolder {
        self.content_type.content_folder()
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        // Shown as loading until then
        let Some(files) = &self.files else { return };
        let installed = self.data.horizon.read(cx).installed(&self.instance.id);
        self.entries = entries(&self.instance, self.folder(), files, &self.mods_on, installed);
        self.update_list(cx);
    }

    fn update_list(&mut self, cx: &mut Context<Self>) {
        if self.files.is_none() {
            return;
        }
        let config = InterfaceConfig::get(cx);
        let enabled_first = self.content_type.sort_enabled_first(config);
        let sort_key = self.content_type.saved_sort_key(cx);
        let locked = self.running(cx);
        let entries = &self.entries;
        self.list.update(cx, |list, cx| {
            let list = list.delegate_mut();
            if let Some(horizon) = list.horizon_mut() {
                horizon.rows = entries.rows.clone();
                horizon.locked = locked;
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
            _ => Kind::Mod,
        }
    }

    /// Packs are files. Mods only come from Horizon's registry.
    fn takes_files(&self) -> bool {
        self.folder() != ContentFolder::Mods
    }

    fn running(&self, cx: &App) -> bool {
        self.data.horizon.read(cx).status(&self.instance.id) != InstanceStatus::NotRunning
    }

    fn add(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let fits =
            |path: &&PathBuf| path.is_file() && path.extension().is_some_and(|found| found.eq_ignore_ascii_case("zip"));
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
            let message = SharedString::from(t::horizon::content::wrong_files("zip"));
            window.push_notification((NotificationType::Warning, message), cx);
        }
        if files.is_empty() {
            return;
        }
        let content = ContentInstall {
            target: InstallTarget::Folder(self.instance.home.as_path().into()),
            loader: Loader::Vanilla,
            minecraft_version: Ustr::from("26.3"),
            files: files.into(),
        };
        horizon::install_files(&self.data, &self.instance.home, content, window, cx);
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

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        super::discover_for(&self.data, &self.instance.id, self.kind(), window, cx);
    }

    fn add_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let label = SharedString::from(t::horizon::content::add_from(schema::game::GameId::Horizon.name()));
        let from_registry = self.instance.takes_content();
        let button = Button::new("horizon-add").compact();
        let button = if from_registry {
            button
                .label(label.clone())
                .on_click(cx.listener(|page, _, window, cx| page.browse(window, cx)))
        } else {
            button
                .label(t::instance::content::install::from_file())
                .on_click(cx.listener(|page, _, window, cx| page.add_from_file(window, cx)))
        };
        match (from_registry, self.takes_files()) {
            (false, false) => return None,
            (true, true) => {},
            _ => return Some(button.success().small().into_any_element()),
        }
        let page = cx.entity();
        let menu = DropdownButton::new("horizon-add-menu").success().small().button(button);
        let menu = menu.dropdown_menu(move |menu, window, _| {
            let browse = window.listener_for(&page, |page: &mut Self, _, window, cx| page.browse(window, cx));
            let from_file = window.listener_for(&page, |page: &mut Self, _, window, cx| page.add_from_file(window, cx));
            menu.item(PopupMenuItem::new(label.clone()).on_click(browse))
                .item(PopupMenuItem::new(t::instance::content::install::from_file()).on_click(from_file))
        });
        Some(menu.into_any_element())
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

        let header = h_flex()
            .gap_3()
            .mb_1()
            .ml_1()
            .child(div().text_lg().child(self.content_type.title()))
            .children(self.add_button(cx));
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
            .when(self.takes_files(), |area| {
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

        v_flex()
            .p_4()
            .size_full()
            .child(header)
            .children(
                self.error
                    .clone()
                    .map(|error| div().ml_1().mb_2().text_sm().text_color(theme.danger).child(error)),
            )
            .child(area)
    }
}
