use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use bridge::{
    handle::BackendHandle,
    install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget},
    instance::{ContentFolder, InstanceContentSummary, InstanceID},
    safe_path::SafePath,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, IndexPath, Selectable, Sizable, WindowExt,
    button::{Button, ButtonVariants, DropdownButton},
    h_flex,
    input::SelectAll,
    list::{List, ListState},
    menu::{DropdownMenu, PopupMenuItem},
    notification::{Notification, NotificationType},
    select::{Select, SelectEvent, SelectState},
    switch::Switch,
    v_flex,
};
use parking_lot::Mutex;
use rustc_hash::FxHashSet;
use schema::{
    content::{ContentInstallReason, ContentSource},
    curseforge::CurseforgeClassId,
    loader::Loader,
    modrinth::ModrinthProjectType,
};
use strum::IntoEnumIterator;
use ustr::Ustr;

use crate::{
    component::{
        content_list::ContentListDelegate,
        named_dropdown::{NamedDropdown, NamedDropdownItem},
    },
    entity::{
        DataEntities,
        instance::{ContentStates, InstanceEntry},
    },
    icon::PandoraIcon,
    interface_config::{
        ContentListDisplay, ContentListViewMode, InstanceContentSortKey, InterfaceConfig, PreferredAddContentSource,
    },
    root,
    ui::PageType,
};

pub struct InstanceContentSubpage {
    content_type: ContentType,
    instance: InstanceID,
    instance_loader: Loader,
    instance_version: Ustr,
    instance_name: SharedString,
    /// What the instance or server is called on screen, for the drop hint.
    instance_title: SharedString,
    data: DataEntities,
    /// Whether files from outside the launcher are being dragged over this content.
    file_drag_over: bool,
    /// When dragging a single file whose filename matches an existing item here, its filename.
    file_drag_replace: Option<SharedString>,
    is_server: bool,
    /// A client instance's worlds, which its datapacks can be added to.
    worlds_state: Option<bridge::message::BridgeDataLoadState>,
    worlds_serial: bridge::serial::AtomicOptionSerial,
    backend_handle: BackendHandle,
    content_states: ContentStates,
    content_list: Entity<ListState<ContentListDelegate>>,
    updating: Arc<Mutex<FxHashSet<u64>>>,
    content: Entity<Option<Arc<[InstanceContentSummary]>>>,
    mods_content: Option<Entity<Option<Arc<[InstanceContentSummary]>>>>,
    sort_dropdown: Entity<SelectState<NamedDropdown<InstanceContentSortKey>>>,

    needs_update_check: bool,
    update_count: usize,

    _add_from_file_task: Option<Task<()>>,
}

fn combined_content_of(
    folder: &Entity<Option<Arc<[InstanceContentSummary]>>>,
    mods: Option<&Entity<Option<Arc<[InstanceContentSummary]>>>>,
    cx: &App,
) -> Vec<InstanceContentSummary> {
    let mut combined: Vec<InstanceContentSummary> =
        folder.read(cx).as_ref().map(|content| content.to_vec()).unwrap_or_default();
    if let Some(mods) = mods {
        if let Some(items) = mods.read(cx).as_ref() {
            for item in items.iter() {
                if item.content_summary.extra.is_modpack() {
                    combined.push(item.clone());
                }
            }
        }
    }
    combined
}

#[derive(Clone, Copy)]
pub enum ContentType {
    Mods,
    ResourcePacks,
    Shaders,
    Plugins,
    Datapacks,
}

impl ContentType {
    pub fn content_folder(self) -> ContentFolder {
        match self {
            ContentType::Mods => ContentFolder::Mods,
            ContentType::ResourcePacks => ContentFolder::ResourcePacks,
            ContentType::Shaders => ContentFolder::Shaders,
            ContentType::Plugins => ContentFolder::Plugins,
            ContentType::Datapacks => ContentFolder::Datapacks,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            ContentType::Mods => t::instance::content::mods(),
            ContentType::ResourcePacks => t::instance::content::resourcepacks(),
            ContentType::Shaders => t::instance::content::shaders(),
            ContentType::Plugins => t::server::plugins(),
            ContentType::Datapacks => t::instance::content::datapacks(),
        }
    }

    pub fn install_select(self) -> &'static str {
        match self {
            ContentType::Mods => t::instance::content::install::select_mods(),
            ContentType::ResourcePacks => t::instance::content::install::select_resourcepacks(),
            ContentType::Shaders => t::instance::content::install::select_shaders(),
            ContentType::Plugins => t::server::select_plugins(),
            ContentType::Datapacks => t::instance::content::install::select_datapacks(),
        }
    }

    fn modrinth_project_type(self) -> ModrinthProjectType {
        match self {
            ContentType::Mods => ModrinthProjectType::Mod,
            ContentType::ResourcePacks => ModrinthProjectType::Resourcepack,
            ContentType::Shaders => ModrinthProjectType::Shader,
            ContentType::Plugins => ModrinthProjectType::Plugin,
            ContentType::Datapacks => ModrinthProjectType::Datapack,
        }
    }

    fn curseforge_class_id(self) -> CurseforgeClassId {
        match self {
            ContentType::Mods => CurseforgeClassId::Mod,
            ContentType::ResourcePacks => CurseforgeClassId::Resourcepack,
            ContentType::Shaders => CurseforgeClassId::Shader,
            ContentType::Plugins => CurseforgeClassId::BukkitPlugin,
            ContentType::Datapacks => CurseforgeClassId::Datapack,
        }
    }

    fn valid_sort_modes(self) -> &'static [InstanceContentSortKey] {
        match self {
            ContentType::Mods => &[
                InstanceContentSortKey::Name,
                InstanceContentSortKey::ModId,
                InstanceContentSortKey::Filename,
                InstanceContentSortKey::ModifiedTime,
                InstanceContentSortKey::FileSize,
                InstanceContentSortKey::Category,
            ],
            ContentType::ResourcePacks | ContentType::Shaders | ContentType::Plugins | ContentType::Datapacks => &[
                InstanceContentSortKey::Filename,
                InstanceContentSortKey::ModifiedTime,
                InstanceContentSortKey::FileSize,
                InstanceContentSortKey::Category,
            ],
        }
    }

    pub fn sort_key(self, config: &InterfaceConfig) -> InstanceContentSortKey {
        match self {
            ContentType::Mods => config.instance_mods_sort_key,
            ContentType::ResourcePacks => config.instance_resourcepacks_sort_key,
            ContentType::Shaders => config.instance_shaders_sort_key,
            ContentType::Plugins => config.instance_plugins_sort_key,
            ContentType::Datapacks => config.instance_datapacks_sort_key,
        }
    }

    pub fn sort_enabled_first(self, config: &InterfaceConfig) -> bool {
        match self {
            ContentType::Mods => config.instance_mods_sort_enabled_first,
            ContentType::ResourcePacks => config.instance_resourcepacks_sort_enabled_first,
            ContentType::Shaders => config.instance_shaders_sort_enabled_first,
            ContentType::Plugins => config.instance_plugins_sort_enabled_first,
            ContentType::Datapacks => config.instance_datapacks_sort_enabled_first,
        }
    }

    pub fn set_sort_key(self, config: &mut InterfaceConfig, value: InstanceContentSortKey) {
        match self {
            ContentType::Mods => config.instance_mods_sort_key = value,
            ContentType::ResourcePacks => config.instance_resourcepacks_sort_key = value,
            ContentType::Shaders => config.instance_shaders_sort_key = value,
            ContentType::Plugins => config.instance_plugins_sort_key = value,
            ContentType::Datapacks => config.instance_datapacks_sort_key = value,
        }
    }

    pub fn set_sort_enabled_first(self, config: &mut InterfaceConfig, value: bool) {
        match self {
            ContentType::Mods => config.instance_mods_sort_enabled_first = value,
            ContentType::ResourcePacks => config.instance_resourcepacks_sort_enabled_first = value,
            ContentType::Shaders => config.instance_shaders_sort_enabled_first = value,
            ContentType::Plugins => config.instance_plugins_sort_enabled_first = value,
            ContentType::Datapacks => config.instance_datapacks_sort_enabled_first = value,
        }
    }

    fn display(self, config: &InterfaceConfig) -> ContentListDisplay {
        config.content_list_display(self.content_folder())
    }
}

/// Told when how a list is shown has changed, to paint it again.
pub type Changed = std::rc::Rc<dyn Fn(&mut App)>;

/// How a list of content is shown, which Horizon's instances have the same choices for.
impl ContentType {
    pub fn sort_dropdown(
        self,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<SelectState<NamedDropdown<InstanceContentSortKey>>> {
        let sort_key = self.saved_sort_key(cx);
        let items: Vec<_> = self
            .valid_sort_modes()
            .iter()
            .map(|key| NamedDropdownItem {
                name: key.name(),
                item: *key,
            })
            .collect();
        let row = items.iter().position(|v| v.item == sort_key).unwrap_or(0);
        cx.new(|cx| SelectState::new(NamedDropdown::new(items), Some(IndexPath::new(row)), window, cx))
    }

    /// What it was last sorted by, as far as this kind can be.
    pub fn saved_sort_key(self, cx: &App) -> InstanceContentSortKey {
        let sort_key = self.sort_key(InterfaceConfig::get(cx));
        let valid = self.valid_sort_modes();
        if valid.contains(&sort_key) { sort_key } else { valid[0] }
    }

    /// Two buttons that show or hide the rows' highlight colours and their category names.
    pub fn label_toggles(self, changed: Changed, cx: &App) -> impl IntoElement + use<> {
        let display = self.display(InterfaceConfig::get(cx));
        let colors = display.show_label_colors;
        let names = display.show_label_names;
        h_flex()
            .gap_1()
            .child(
                Button::new("label_colors")
                    .outline()
                    .small()
                    .icon(PandoraIcon::Palette)
                    .selected(colors)
                    .toggled(colors)
                    .tooltip(if colors {
                        t::instance::content::view::hide_label_colors()
                    } else {
                        t::instance::content::view::show_label_colors()
                    })
                    .on_click({
                        let changed = changed.clone();
                        move |_, _, cx| {
                            self.update_display(
                                |display| display.show_label_colors = !display.show_label_colors,
                                &changed,
                                cx,
                            )
                        }
                    }),
            )
            .child(
                Button::new("label_names")
                    .outline()
                    .small()
                    .icon(PandoraIcon::Tags)
                    .selected(names)
                    .toggled(names)
                    .tooltip(if names {
                        t::instance::content::view::hide_label_names()
                    } else {
                        t::instance::content::view::show_label_names()
                    })
                    .on_click({
                        let changed = changed.clone();
                        move |_, _, cx| {
                            self.update_display(
                                |display| display.show_label_names = !display.show_label_names,
                                &changed,
                                cx,
                            )
                        }
                    }),
            )
    }

    /// The View menu: standard or compact rows, and whether standard rows show icons.
    pub fn view_menu(self, changed: Changed, cx: &App) -> impl IntoElement + use<> {
        let display = self.display(InterfaceConfig::get(cx));

        Button::new("view_mode")
            .outline()
            .small()
            .label(format!("{}{}", t::instance::content::view::prefix(), display.view_mode.name()))
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                let display = self.display(InterfaceConfig::get(cx));

                let menu = ContentListViewMode::iter().fold(menu, |menu, view_mode| {
                    let changed = changed.clone();
                    menu.item(PopupMenuItem::new(view_mode.name()).checked(display.view_mode == view_mode).on_click(
                        move |_, _, cx| self.update_display(|display| display.view_mode = view_mode, &changed, cx),
                    ))
                });

                // Compact rows never have icons, so the choice only applies to standard rows
                let show_icons_label = if display.is_compact() {
                    t::instance::content::view::icons_hidden_in_compact()
                } else {
                    t::instance::content::view::show_icons()
                };
                let changed = changed.clone();
                menu.separator().item(
                    PopupMenuItem::new(show_icons_label)
                        .checked(display.show_icons)
                        .disabled(display.is_compact())
                        .on_click(move |_, _, cx| {
                            self.update_display(|display| display.show_icons = !display.show_icons, &changed, cx);
                        }),
                )
            })
    }

    fn update_display(self, update: impl FnOnce(&mut ContentListDisplay), changed: &Changed, cx: &mut App) {
        update(InterfaceConfig::get_mut(cx).content_list_display_mut(self.content_folder()));
        changed(cx);
    }
}

impl InstanceContentSubpage {
    pub fn new(
        instance: &Entity<InstanceEntry>,
        content_type: ContentType,
        data: &DataEntities,
        backend_handle: BackendHandle,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let instance = instance.read(cx);
        let instance_loader = instance.configuration.loader;
        let instance_version = instance.configuration.minecraft_version;
        let instance_id = instance.id;
        let instance_name = instance.name.clone();
        let instance_title = instance.title.clone();
        let is_server = instance.configuration.server.is_some();
        let worlds_state =
            (matches!(content_type, ContentType::Datapacks) && !is_server).then(|| instance.worlds_state.clone());
        let content_states = instance.content_states.clone();

        let content_folder = content_type.content_folder();
        let content = instance.content[content_folder].clone();
        let mods_content =
            (content_folder != ContentFolder::Mods).then(|| instance.content[ContentFolder::Mods].clone());

        let config = InterfaceConfig::get(cx);
        let enabled_first = content_type.sort_enabled_first(config);
        let sort_key = content_type.saved_sort_key(cx);

        let updating = Arc::new(Mutex::new(FxHashSet::default()));
        let mut content_list_delegate = ContentListDelegate::new(
            instance_id,
            content_folder,
            data,
            instance_loader,
            instance_version,
            sort_key,
            enabled_first,
            updating.clone(),
        );

        let (needs_update_check, update_count) = if let Some(new_content) = content.read(cx) {
            content_list_delegate.set_content(&combined_content_of(&content, mods_content.as_ref(), cx), cx);
            calculate_update_count(instance_loader, instance_version, new_content)
        } else {
            (false, 0)
        };

        let sort_dropdown = content_type.sort_dropdown(window, cx);

        let content_list =
            cx.new(move |cx| ListState::new(content_list_delegate, window, cx).selectable(false).searchable(true));

        cx.observe(&content, |page, content, cx| {
            if let Some(new_content) = content.read(cx) {
                let (needs_update_check, update_count) =
                    calculate_update_count(page.instance_loader, page.instance_version, new_content);
                page.needs_update_check = needs_update_check;
                page.update_count = update_count;
            }

            let combined = combined_content_of(&content, page.mods_content.as_ref(), cx);
            page.content_list.update(cx, |list, cx| {
                list.delegate_mut().set_content(&combined, cx);
                cx.notify();
            });

            cx.notify();
        })
        .detach();

        if let Some(mods_entity) = mods_content.clone() {
            let content_entity = content.clone();
            let mods_entity_for_observe = mods_entity.clone();
            cx.observe(&mods_entity, move |page, _, cx| {
                let combined = combined_content_of(&content_entity, Some(&mods_entity_for_observe), cx);
                page.content_list.update(cx, |list, cx| {
                    list.delegate_mut().set_content(&combined, cx);
                    cx.notify();
                });

                cx.notify();
            })
            .detach();
        }

        cx.subscribe(
            &sort_dropdown,
            |this, _, event: &SelectEvent<NamedDropdown<InstanceContentSortKey>>, cx| {
                let SelectEvent::Confirm(Some(sort_key)) = event else {
                    return;
                };

                let sort_key = *sort_key;
                let config = InterfaceConfig::get_mut(cx);

                if this.content_type.sort_key(config) == sort_key {
                    return;
                }

                let enabled_first = this.content_type.sort_enabled_first(config);
                this.content_type.set_sort_key(config, sort_key);

                let content = combined_content_of(&this.content, this.mods_content.as_ref(), cx);
                let content_list = this.content_list.clone();
                cx.update_entity(&content_list, |list, cx| {
                    list.delegate_mut().set_sort_options(sort_key, enabled_first);
                    list.delegate_mut().set_content(&content, cx);
                    cx.notify();
                });
                cx.notify();
            },
        )
        .detach();

        Self {
            content_type,
            instance: instance_id,
            instance_loader,
            instance_version,
            instance_name,
            instance_title,
            data: data.clone(),
            file_drag_over: false,
            file_drag_replace: None,
            is_server,
            worlds_state,
            worlds_serial: Default::default(),
            backend_handle,
            content_states,
            content_list,
            updating,
            content,
            mods_content,
            sort_dropdown,
            needs_update_check,
            update_count,
            _add_from_file_task: None,
        }
    }

    fn install_paths(&self, paths: &[PathBuf], window: &mut Window, cx: &mut App) {
        let content_install = ContentInstall {
            target: InstallTarget::Instance(self.instance),
            loader: self.instance_loader,
            minecraft_version: self.instance_version,
            files: paths
                .into_iter()
                .filter_map(|path| {
                    Some(ContentInstallFile {
                        replace_old: None,
                        path: ContentInstallPath::InContentFolder {
                            folder: Some(self.content_type.content_folder()),
                            path: Some(SafePath::from_std_path(Path::new(path.file_name()?))?),
                        },
                        download: ContentDownload::File { path: path.clone() },
                        content_source: ContentSource::Manual,
                        reason: ContentInstallReason::Standalone,
                    })
                })
                .collect(),
        };
        crate::root::start_install(content_install, &self.backend_handle, window, cx);
    }
}

fn calculate_update_count(loader: Loader, version: Ustr, content: &Arc<[InstanceContentSummary]>) -> (bool, usize) {
    let mut update_count = 0;

    for content in content.iter() {
        let status = content.update.status_if_matches(loader, version.as_str());
        match status {
            bridge::instance::ContentUpdateStatus::Unknown => {
                return (true, 0);
            },
            bridge::instance::ContentUpdateStatus::Modrinth | bridge::instance::ContentUpdateStatus::Curseforge => {
                update_count += 1;
            },
            _ => {},
        }
    }

    (false, update_count)
}

impl Render for InstanceContentSubpage {
    fn render(&mut self, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        if self.content_list.read(cx).delegate().labels_changed(cx) {
            let content = combined_content_of(&self.content, self.mods_content.as_ref(), cx);
            self.content_list.update(cx, |list, cx| {
                list.delegate_mut().set_content(&content, cx);
                cx.notify();
            });
        }
        let (source, sort_enabled_first, bg_opacity) = {
            let config = InterfaceConfig::get(cx);
            (config.preferred_add_content_source, self.content_type.sort_enabled_first(config), config.bg_opacity())
        };

        self.content_states.observe(self.content_type.content_folder());
        if self.mods_content.is_some() {
            self.content_states.observe(ContentFolder::Mods);
        }
        // The worlds a datapack can be added to, for the right-click menu
        if let Some(worlds_state) = &self.worlds_state {
            worlds_state.set_observed();
            if worlds_state.should_load() {
                self.backend_handle.send_with_serial(
                    bridge::message::MessageToBackend::RequestLoadWorlds { id: self.instance },
                    &self.worlds_serial,
                );
            }
        }

        // If dropped content just landed in this folder, scroll straight to it and highlight it
        if let Some(reveal) = crate::component::file_drop::pending_reveal_for_instance(self.instance, cx)
            && reveal.folder == self.content_type.content_folder()
        {
            let revealed = self.content_list.update(cx, |list, cx| {
                if let Some(row) = list.delegate_mut().reveal_filenames(&reveal.filenames) {
                    list.scroll_to_item(IndexPath::new(row), ScrollStrategy::Center, window, cx);
                    true
                } else {
                    false
                }
            });
            if revealed {
                crate::component::file_drop::clear_pending_reveal(cx);
            }
        }

        let self_entity = cx.entity();
        let header = h_flex()
            .gap_3()
            .mb_1()
            .ml_1()
            .child(div().text_lg().child(self.content_type.title()))
            .child(
                Button::new("update_check")
                    .label(t::instance::content::update::check::label(false))
                    .success()
                    .compact()
                    .small()
                    .on_click({
                        let backend_handle = self.backend_handle.clone();
                        let instance_id = self.instance;
                        move |_, window, cx| {
                            crate::root::start_update_check(instance_id, &backend_handle, window, cx);
                        }
                    }),
            )
            .child(
                DropdownButton::new("addcontent")
                    .success()
                    .small()
                    .button(match source {
                        PreferredAddContentSource::Modrinth => Button::new("addmr")
                            .compact()
                            .label(t::instance::content::install::from_modrinth())
                            .on_click(cx.listener(InstanceContentSubpage::add_from_modrinth)),
                        PreferredAddContentSource::CurseForge => Button::new("addcf")
                            .compact()
                            .label(t::instance::content::install::from_curseforge())
                            .on_click(cx.listener(InstanceContentSubpage::add_from_curseforge)),
                        PreferredAddContentSource::File => Button::new("addfile")
                            .compact()
                            .label(t::instance::content::install::from_file())
                            .on_click(cx.listener(InstanceContentSubpage::add_from_file)),
                    })
                    .dropdown_menu(move |this, window, _| {
                        let mr = PopupMenuItem::new(t::instance::content::install::from_modrinth())
                            .on_click(window.listener_for(&self_entity, InstanceContentSubpage::add_from_modrinth));
                        let cf = PopupMenuItem::new(t::instance::content::install::from_curseforge())
                            .on_click(window.listener_for(&self_entity, InstanceContentSubpage::add_from_curseforge));
                        let file = PopupMenuItem::new(t::instance::content::install::from_file())
                            .on_click(window.listener_for(&self_entity, InstanceContentSubpage::add_from_file));

                        this.item(mr).item(cf).item(file)
                    }),
            )
            .when(!self.needs_update_check && self.update_count > 0, |this| {
                this.child(
                    Button::new("update_all")
                        .label(match self.content_type {
                            ContentType::Mods => t::instance::content::update_all_mods(self.update_count),
                            ContentType::ResourcePacks => {
                                t::instance::content::update_all_resourcepacks(self.update_count)
                            },
                            ContentType::Shaders => t::instance::content::update_all_shaders(self.update_count),
                            ContentType::Plugins => t::server::update_all_plugins(self.update_count),
                            ContentType::Datapacks => t::instance::content::update_all_datapacks(self.update_count),
                        })
                        .success()
                        .compact()
                        .small()
                        .on_click({
                            cx.listener(move |page, _, window, cx| {
                                if let Some(content) = page.content.read(cx).clone() {
                                    let mods = content.iter().filter_map(|summary| {
                                        summary
                                            .update
                                            .can_update(page.instance_loader, page.instance_version.as_str())
                                            .then_some((summary.id, summary.filename_hash))
                                    });
                                    crate::root::update_mods(
                                        page.instance,
                                        mods,
                                        &page.updating,
                                        &page.backend_handle,
                                        window,
                                        cx,
                                    );
                                    page.content_list.update(cx, |_, cx| cx.notify());
                                }
                            })
                        }),
                )
            });

        let display_changed: Changed = {
            let page = cx.weak_entity();
            std::rc::Rc::new(move |cx| {
                _ = page.update(cx, |page, cx| {
                    page.content_list.update(cx, |_, cx| cx.notify());
                    cx.notify();
                });
            })
        };
        let filter_bar_controls = h_flex()
            .cursor_default()
            .block_mouse_except_scroll()
            .gap_3()
            .items_center()
            .child(self.content_type.label_toggles(display_changed.clone(), cx))
            .child(
                div().child(Select::new(&self.sort_dropdown).small().title_prefix(t::instance::content::sort_prefix())),
            )
            .child(div().child(self.content_type.view_menu(display_changed, cx)))
            .child(
                h_flex()
                    .gap_1()
                    .child(div().text_sm().child(t::instance::content::enabled_first()))
                    .child(Switch::new("enabled_first").checked(sort_enabled_first).on_click(cx.listener(
                        |this, checked, _, cx| {
                            let config = InterfaceConfig::get_mut(cx);
                            let enabled_first = *checked;

                            if this.content_type.sort_enabled_first(config) == enabled_first {
                                return;
                            }

                            let sort_key = this.content_type.sort_key(config);
                            this.content_type.set_sort_enabled_first(config, enabled_first);

                            let content = combined_content_of(&this.content, this.mods_content.as_ref(), cx);
                            let content_list = this.content_list.clone();
                            cx.update_entity(&content_list, |list, cx| {
                                list.delegate_mut().set_sort_options(sort_key, enabled_first);
                                list.delegate_mut().set_content(&content, cx);
                                cx.notify();
                            });
                            cx.notify();
                        },
                    ))),
            )
            .absolute()
            .top(px(4.0))
            .right(px(12.0));

        if !cx.has_active_drag() {
            self.file_drag_over = false;
            self.file_drag_replace = None;
        }
        let theme = cx.theme();
        // Datapacks don't do anything until they're in a world, which isn't obvious
        let datapack_hint = matches!(self.content_type, ContentType::Datapacks).then(|| {
            if self.is_server {
                t::instance::content::datapacks::server_hint()
            } else {
                t::instance::content::datapacks::hint()
            }
        });
        let datapack_hint = datapack_hint
            .and_then(|hint| crate::explained(hint, cx))
            .map(|hint| div().ml_1().mb_2().text_sm().text_color(theme.muted_foreground).child(hint));
        v_flex().p_4().size_full().child(header).children(datapack_hint).child(
            div()
                .id("content-list-area")
                .relative()
                .on_drag_move(cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, window, cx| {
                    let over = event.bounds.contains(&event.event.position);
                    crate::component::file_drop::set_over_content(over, window, cx);
                    let replace = if over {
                        let paths = event.drag(cx).paths();
                        (paths.len() == 1)
                            .then(|| {
                                crate::modals::drop_install::find_matching_installed_file(
                                    this.instance,
                                    Some(this.content_type.content_folder()),
                                    &paths[0],
                                    &this.data,
                                    cx,
                                )
                                .map(|matched| matched.filename)
                            })
                            .flatten()
                    } else {
                        None
                    };
                    if this.file_drag_over != over || this.file_drag_replace != replace {
                        this.file_drag_over = over;
                        this.file_drag_replace = replace;
                        cx.notify();
                    }
                }))
                // Straight into this instance or server: one file asks which project it is (unless
                // replacing a file with the same filename), several just go in. A file whose type
                // can't be told goes into this tab's folder.
                .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    this.file_drag_over = false;
                    this.file_drag_replace = None;
                    crate::component::file_drop::set_over_content(false, window, cx);
                    cx.notify();
                    let request = crate::modals::drop_install::DropRequest {
                        files: paths.paths().to_vec(),
                        target: Some(this.instance),
                        fallback_folder: Some(this.content_type.content_folder()),
                    };
                    crate::modals::drop_install::handle_drop(request, &this.data, window, cx);
                }))
                .size_full()
                .border_1()
                .rounded(theme.radius)
                .border_color(theme.border)
                .bg(theme.group_box.opacity(bg_opacity * 0.4))
                .child(List::new(&self.content_list).search_placeholder(t::common::search()))
                .child(filter_bar_controls)
                .when(self.file_drag_over && cx.has_active_drag(), |this| {
                    let title = self
                        .data
                        .instances
                        .read(cx)
                        .entries
                        .get(&self.instance)
                        .map(|entry| entry.read(cx).title())
                        .unwrap_or_else(|| self.instance_title.clone());
                    let hint: SharedString = match &self.file_drag_replace {
                        Some(file) => t::instance::content::drop::replace(file, &title).into(),
                        None => t::instance::content::drop::into(&title).into(),
                    };
                    this.child(crate::component::file_drop::drop_overlay("file-drop-here", hint, cx))
                })
                .on_click({
                    let content_list = self.content_list.clone();
                    move |_, _, cx| {
                        cx.update_entity(&content_list, |list, cx| {
                            list.delegate_mut().clear_selection();
                            cx.notify();
                        })
                    }
                })
                .key_context("Input")
                .on_action({
                    let content_list = self.content_list.clone();
                    move |_: &SelectAll, _, cx| {
                        cx.update_entity(&content_list, |list, cx| {
                            list.delegate_mut().select_all();
                            cx.notify();
                        })
                    }
                }),
        )
    }
}

impl InstanceContentSubpage {
    /// Where the back button should lead after browsing for content: the server's page for a
    /// server, the instance's page otherwise.
    fn return_path(&self) -> [PageType; 2] {
        let name = self.instance_name.clone();
        if self.is_server {
            [PageType::Servers, PageType::ServerPage { name }]
        } else {
            [PageType::Instances, PageType::InstancePage { name }]
        }
    }

    fn add_from_modrinth(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<'_, InstanceContentSubpage>) {
        let config = InterfaceConfig::get_mut(cx);
        config.modrinth_page_project_type = self.content_type.modrinth_project_type();
        config.preferred_add_content_source = PreferredAddContentSource::Modrinth;

        let path = &self.return_path();
        let page = crate::ui::PageType::Modrinth {
            installing_for: Some(self.instance_name.clone()),
        };
        root::switch_page(page, path, window, cx);
    }

    fn add_from_curseforge(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<'_, InstanceContentSubpage>,
    ) {
        let config = InterfaceConfig::get_mut(cx);
        config.curseforge_page_class_id = self.content_type.curseforge_class_id();
        config.preferred_add_content_source = PreferredAddContentSource::CurseForge;

        let path = &self.return_path();
        let page = crate::ui::PageType::Curseforge {
            installing_for: Some(self.instance_name.clone()),
        };
        root::switch_page(page, path, window, cx);
    }

    fn add_from_file(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<'_, InstanceContentSubpage>) {
        let config = InterfaceConfig::get_mut(cx);
        config.preferred_add_content_source = PreferredAddContentSource::File;

        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(self.content_type.install_select().into()),
        });

        let entity = cx.entity();
        let add_from_file_task = window.spawn(cx, async move |cx| {
            let Ok(result) = receiver.await else {
                return;
            };
            _ = cx.update_window_entity(&entity, move |this, window, cx| match result {
                Ok(Some(paths)) => {
                    this.install_paths(&paths, window, cx);
                },
                Ok(None) => {},
                Err(error) => {
                    let error = format!("{}", error);
                    let notification =
                        Notification::new().autohide(false).with_type(NotificationType::Error).title(error);
                    window.push_notification(notification, cx);
                },
            });
        });
        self._add_from_file_task = Some(add_from_file_task);
    }
}
