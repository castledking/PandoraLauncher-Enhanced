use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, HashMap},
    io::Write,
    path::Path,
    sync::Arc,
    time::Duration,
};

use bridge::{
    handle::BackendHandle,
    instance::{ContentFolder, InstanceContentSummary, InstanceID},
    message::MessageToBackend,
};
use gpui::{App, BorrowAppContext, Hsla, SharedString, Task};
use gpui_component::{Theme, ThemeRegistry};
use rand::RngCore;
use rustc_hash::FxHashSet;
use schema::{
    content_label::{GlobalContentLabel, HexColor},
    curseforge::CurseforgeClassId,
    game::InstanceKind,
    modrinth::ModrinthProjectType,
    quickplay::QuickplayPreset,
};
use serde::{Deserialize, Serialize};

use crate::{
    component::{
        background_effect::{BackgroundEffect, EffectQuality},
        named_dropdown::DropdownName,
    },
    pages::instance::instance_page::InstanceSubpageType,
    skin_editor::SkinEditorPrefs,
    skin_renderer::BodyPartType,
    themes::LauncherThemes,
    ui::PageType,
    workspace::WorkspaceNavigation,
};

struct InterfaceConfigHolder {
    config: InterfaceConfig,
    write_task: Option<Task<()>>,
    path: Arc<Path>,
}

impl gpui::Global for InterfaceConfigHolder {}

#[derive(Debug, Serialize, Deserialize)]
pub struct InterfaceConfig {
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub language: t::Language,

    // Theme
    #[serde(
        default,
        skip_serializing_if = "schema::skip_if_none",
        deserialize_with = "schema::try_deserialize"
    )]
    pub active_theme: Option<SharedString>,
    #[serde(
        default,
        skip_serializing_if = "schema::skip_if_none",
        deserialize_with = "schema::try_deserialize"
    )]
    pub font_family: Option<SharedString>,
    #[serde(
        default,
        skip_serializing_if = "schema::skip_if_none",
        deserialize_with = "schema::try_deserialize"
    )]
    pub font_size: Option<i32>,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub show_settings_descriptions: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "schema::try_deserialize"
    )]
    pub background_image: Option<String>,
    #[serde(default = "default_background_opacity", deserialize_with = "schema::try_deserialize")]
    pub background_opacity: i32,

    // Transparency, all in percent
    /// How much of what's behind the window is seen through the launcher's backgrounds.
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub launcher_translucency: i32,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub blur_behind_launcher: bool,
    /// Of the window as a whole.
    #[serde(default = "default_launcher_opacity", deserialize_with = "schema::try_deserialize")]
    pub launcher_opacity: i32,
    /// From solid to about as clear as the window, for all that's on glass.
    #[serde(default = "default_panel_transparency", deserialize_with = "schema::try_deserialize")]
    pub panel_transparency: i32,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub frosted_panels: bool,

    // Window state
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub main_window_bounds: WindowBounds,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub settings_separate_window: bool,
    /// On Hyprland, whether that window floats over the others rather than being tiled.
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub settings_hyprland_popout: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub game_output_window_bounds: WindowBounds,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub main_page: PageType,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub page_path: Arc<[PageType]>,

    // Sidebar options
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub workspace: WorkspaceNavigation,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub sidebar_width: f32,
    /// How wide the settings' own sidebar was made. Without it, it's as wide as its layout has it.
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub settings_sidebar_width: Option<f32>,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub show_sidebar_icons: bool,
    /// Whether the pages in the settings' own sidebar have icons.
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub show_settings_sidebar_icons: bool,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub show_recent_instances: bool,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub show_quickplay_page: bool,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub show_instance_quickplay: bool,

    // Instance management
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub quick_delete_mods: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub quick_delete_instance: bool,
    /// A button to delete an instance or server beside its menu, which has that too.
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub show_delete_button: bool,
    /// Whether the lists have handles to drag their rows by.
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub edit_lists: bool,
    /// Horizon's instances by ID and its servers by folder, in the order they were dragged to.
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub horizon_instance_order: Vec<SharedString>,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub horizon_server_order: Vec<SharedString>,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub quick_delete_skins: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub preferred_add_content_source: PreferredAddContentSource,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_mods_sort_key: InstanceContentSortKey,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_mods_sort_enabled_first: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_plugins_sort_key: InstanceContentSortKey,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_plugins_sort_enabled_first: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_resourcepacks_sort_key: InstanceContentSortKey,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_resourcepacks_sort_enabled_first: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_shaders_sort_key: InstanceContentSortKey,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_shaders_sort_enabled_first: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_datapacks_sort_key: InstanceContentSortKey,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_datapacks_sort_enabled_first: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_mods_display: ContentListDisplay,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_plugins_display: ContentListDisplay,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_resourcepacks_display: ContentListDisplay,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_shaders_display: ContentListDisplay,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_datapacks_display: ContentListDisplay,
    /// The categories offered when labelling content, shared by every instance and server.
    /// Local assignments live in auxiliary files; shared defaults live in global_content_labels.
    #[serde(
        default = "default_content_categories",
        deserialize_with = "deserialize_content_categories"
    )]
    pub content_categories: Vec<ContentCategory>,
    #[serde(default, deserialize_with = "deserialize_global_content_labels")]
    pub global_content_labels: Vec<GlobalContentLabel>,
    /// Whether content from Modrinth or CurseForge is put in a category by the site's tags for it,
    /// when neither a global nor a local label says otherwise.
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub automatic_content_labels: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub show_snapshots_in_create_instance: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instances_view_mode: ViewMode,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub servers_view_mode: ViewMode,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub hytale_servers_view_mode: ViewMode,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub horizon_instances_view_mode: ViewMode,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub horizon_servers_view_mode: ViewMode,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    horizon_instance_groups: HorizonGroups,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    horizon_server_groups: HorizonGroups,
    /// The icons of Horizon's instances and servers, scoped to their installation.
    #[serde(
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty",
        deserialize_with = "schema::try_deserialize"
    )]
    pub horizon_icons: std::collections::BTreeMap<String, crate::pages::horizon::icon::HorizonIcon>,
    /// What a Hytale server's Add button adds from: whichever was used last.
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub hytale_add_source: HytaleAddSource,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_group_order: Vec<Arc<str>>,
    /// Explicitly created groups survive without members. Ordering alone can
    /// contain stale names of groups that used to be populated.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "schema::try_deserialize"
    )]
    saved_instance_groups: Vec<Arc<str>>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "schema::try_deserialize"
    )]
    saved_server_groups: Vec<Arc<str>>,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_groups_closed: FxHashSet<SharedString>,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub server_group_order: Vec<Arc<str>>,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub server_groups_closed: FxHashSet<SharedString>,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_card_order: Vec<SharedString>,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub server_card_order: Vec<SharedString>,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub hytale_server_order: Vec<SharedString>,
    /// Widths the user dragged resizable list columns to, by list and then column key.
    /// Lists and columns absent here keep their built-in widths.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "schema::try_deserialize"
    )]
    pub column_widths: BTreeMap<String, BTreeMap<String, f32>>,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_subpage: InstanceSubpageType,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub screenshot_list: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub screenshot_sort: ScreenshotSort,

    // Content
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub content_install_latest: bool,
    /// Whether browsing content for an instance starts out narrowed to the instance's own Minecraft
    /// version. Replaces `content_filter_version`, which was off by default.
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub content_filter_instance_version: bool,
    #[serde(
        default = "default_modrinth_project_type",
        deserialize_with = "schema::try_deserialize"
    )]
    pub modrinth_page_project_type: ModrinthProjectType,
    /// Modrinth tag IDs by search tab, so e.g. hiding Folia plugins leaves mod searches alone.
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub modrinth_exclusions: HashMap<String, BTreeSet<String>>,
    #[serde(
        default = "default_curseforge_class_id",
        deserialize_with = "schema::try_deserialize"
    )]
    pub curseforge_page_class_id: CurseforgeClassId,

    // Window options
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub hide_main_window_on_launch: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub live_game_output_display: LiveGameOutputDisplay,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub reuse_game_output_window: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub quit_on_main_closed: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub use_os_titlebar: bool,

    // Privacy options
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub hide_usernames: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub hide_skins: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub hide_server_addresses: bool,

    // Skins page
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub collapse_capes_in_skins_page: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub collapse_capes_in_capes_page: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub collapse_ears_in_capes_page: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub skin_list_sort_desc: bool,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub skin_list_show_3d: bool,
    #[serde(default = "default_zoom", deserialize_with = "schema::try_deserialize")]
    pub player_model_zoom: i32,
    /// The same for the player on the capes page.
    #[serde(default = "default_zoom", deserialize_with = "schema::try_deserialize")]
    pub cape_model_zoom: i32,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub player_model_animate: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub disabled_layers: Vec<BodyPartType>,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub skins_show_nameplate: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub skin_editor: SkinEditorPrefs,

    // Quickplay
    /// The preset the old quickplay page last had picked. Only read to tell which preset the old
    /// hidden quickplay instance holds when it is carried over into the preset instances.
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub quickplay_preset: QuickplayPreset,
    /// Whether the Vanilla, Performance and Expanded instances have been set up. They are only
    /// ever set up once, so deleting them sticks.
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub created_preset_instances: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub background_effect: BackgroundEffect,
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        deserialize_with = "schema::try_deserialize"
    )]
    pub background_effect_colors: HashMap<BackgroundEffect, Hsla>,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub background_animated: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub background_quality: EffectQuality,
    /// An image or video shown behind the quickplay page in place of the effect's own backdrop.
    #[serde(
        default,
        skip_serializing_if = "schema::skip_if_none",
        deserialize_with = "schema::try_deserialize"
    )]
    pub custom_background: Option<Arc<Path>>,
    /// The theme `background_image` brings along, used in place of `active_theme` until another is
    /// picked.
    #[serde(skip)]
    pub background_theme: Option<SharedString>,
    /// Whether `background_image` becomes another one of those in the backgrounds folder on startup.
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub random_background: bool,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "schema::try_deserialize"
    )]
    pub added_default_backgrounds: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "schema::try_deserialize"
    )]
    pub added_default_capes: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "schema::try_deserialize"
    )]
    pub added_default_ears: Vec<String>,
    /// Whether the quickplay page shows `background_image` in place of `custom_background`, when there is one.
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub quickplay_matches_launcher: bool,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub show_quickplay_skin: bool,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub skin_animation: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub snow_effect: bool,

    // Groups as they were stored before upstream moved group membership onto the instance itself.
    // Kept only so `migrate_instance_groups` can carry them over, and cleared once it has.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "schema::try_deserialize"
    )]
    pub instance_groups: Vec<LegacyInstanceGroup>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "schema::try_deserialize"
    )]
    pub instance_group_assignments: Vec<(InstanceID, u64)>,
    #[serde(
        default,
        skip_serializing_if = "std::ops::Not::not",
        deserialize_with = "schema::try_deserialize"
    )]
    pub migrated_instance_group_order: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LegacyInstanceGroup {
    pub id: u64,
    pub name: String,
    pub collapsed: bool,
}

pub const DEFAULT_THEME: &'static str = "Default Dark";

#[cfg(windows)]
pub const DEFAULT_FONT: &'static str = "Inter 24pt 24pt";
#[cfg(not(windows))]
pub const DEFAULT_FONT: &'static str = "Inter 24pt";

pub const DEFAULT_FONT_SIZE: i32 = 16;

impl InterfaceConfig {
    pub fn content_list_display(&self, folder: ContentFolder) -> ContentListDisplay {
        match folder {
            ContentFolder::Mods => self.instance_mods_display,
            ContentFolder::ResourcePacks => self.instance_resourcepacks_display,
            ContentFolder::Shaders => self.instance_shaders_display,
            ContentFolder::Plugins => self.instance_plugins_display,
            ContentFolder::Datapacks => self.instance_datapacks_display,
        }
    }

    pub fn content_list_display_mut(&mut self, folder: ContentFolder) -> &mut ContentListDisplay {
        match folder {
            ContentFolder::Mods => &mut self.instance_mods_display,
            ContentFolder::ResourcePacks => &mut self.instance_resourcepacks_display,
            ContentFolder::Shaders => &mut self.instance_shaders_display,
            ContentFolder::Plugins => &mut self.instance_plugins_display,
            ContentFolder::Datapacks => &mut self.instance_datapacks_display,
        }
    }

    pub fn set_active_theme(&mut self, theme: SharedString) {
        self.background_theme = None;
        if theme == DEFAULT_THEME {
            self.active_theme = None;
        } else {
            self.active_theme = Some(theme);
        }
    }

    pub fn set_font_family(&mut self, font_family: SharedString) {
        if font_family == DEFAULT_FONT {
            self.font_family = None;
        } else {
            self.font_family = Some(font_family);
        }
    }

    pub fn set_font_size(&mut self, font_size: i32) {
        if font_size == DEFAULT_FONT_SIZE {
            self.font_size = None;
        } else {
            self.font_size = Some(font_size);
        }
    }

    pub fn apply_theme(cx: &mut App, log: bool) {
        cx.update_global::<InterfaceConfigHolder, _>(|holder, cx| {
            let registry = ThemeRegistry::global(cx);
            let default_light = registry.default_light_theme().clone();
            let default_dark = registry.default_dark_theme().clone();
            let brought_theme =
                holder.config.background_theme.as_ref().and_then(|name| LauncherThemes::config(name, cx));
            let active_theme = holder.config.active_theme.as_ref().filter(|_| brought_theme.is_none());
            let theme_config = brought_theme
                .or_else(|| {
                    let name = active_theme?;
                    let config = LauncherThemes::config(name, cx);
                    if log && config.is_none() {
                        log::warn!("Unable to find theme with name {name}, using default theme");
                    }
                    config
                })
                .unwrap_or_else(|| default_dark.clone());

            // Start with fresh theme defaults so optional fields such as radius and shadow
            // cannot carry over from the previously selected theme.
            let previous = Theme::global(cx);
            let mut theme = Theme {
                light_theme: default_light,
                dark_theme: default_dark,
                sheet: previous.sheet.clone(),
                notification: previous.notification.clone(),
                ..Theme::default()
            };
            theme.apply_config(&theme_config);
            // What a table is on shows through it, which is glass for the lists
            theme.tokens.table = theme.transparent.into();
            theme.tokens.table_head = theme.transparent.into();
            // So does what's next to a scrollbar, instead of a strip that's darker than anything else
            theme.scrollbar = theme.transparent;

            theme.font_family = holder.config.font_family.clone().unwrap_or(SharedString::new_static(DEFAULT_FONT));
            theme.font_size = gpui::px(holder.config.font_size.unwrap_or(DEFAULT_FONT_SIZE).clamp(8, 32) as f32);
            theme.scrollbar_mode = gpui_component::scroll::ScrollbarMode::Always;
            cx.set_global(theme);
            Theme::sync_base(cx);
        });
        cx.refresh_windows();
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, strum::EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum LiveGameOutputDisplay {
    #[default]
    TabOnInstancePage,
    SeparateWindow,
    Hidden,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, strum::EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum InstanceContentSortKey {
    #[default]
    Name,
    ModId,
    Filename,
    ModifiedTime,
    FileSize,
    /// Grouped by the category the user filed each item under.
    Category,
}

impl InstanceContentSortKey {
    pub fn name(self) -> DropdownName {
        match self {
            InstanceContentSortKey::Name => DropdownName::translated(t::instance::content::sort_key::name),
            InstanceContentSortKey::ModId => DropdownName::translated(t::instance::content::sort_key::mod_id),
            InstanceContentSortKey::Filename => DropdownName::translated(t::instance::content::sort_key::filename),
            InstanceContentSortKey::ModifiedTime => {
                DropdownName::translated(t::instance::content::sort_key::modified_time)
            },
            InstanceContentSortKey::FileSize => DropdownName::translated(t::instance::content::sort_key::filesize),
            InstanceContentSortKey::Category => DropdownName::translated(t::instance::content::sort_key::category),
        }
    }

    pub fn compare(self, a: &InstanceContentSummary, b: &InstanceContentSummary) -> Ordering {
        match self {
            InstanceContentSortKey::Name => {
                let name_a = a
                    .content_summary
                    .name
                    .as_deref()
                    .or(a.content_summary.id.as_deref())
                    .unwrap_or(&*a.filename);
                let name_b = b
                    .content_summary
                    .name
                    .as_deref()
                    .or(b.content_summary.id.as_deref())
                    .unwrap_or(&*b.filename);
                lexical_sort::natural_lexical_cmp(name_a, name_b)
            },
            InstanceContentSortKey::ModId => {
                let name_a = a
                    .content_summary
                    .id
                    .as_deref()
                    .or(a.content_summary.name.as_deref())
                    .unwrap_or(&*a.filename);
                let name_b = b
                    .content_summary
                    .id
                    .as_deref()
                    .or(b.content_summary.name.as_deref())
                    .unwrap_or(&*b.filename);
                lexical_sort::natural_lexical_cmp(name_a, name_b)
            },
            InstanceContentSortKey::Filename => {
                let name_a = &*a.filename;
                let name_b = &*b.filename;
                lexical_sort::natural_lexical_cmp(name_a, name_b)
            },
            InstanceContentSortKey::ModifiedTime => a.modified_unix_ms.cmp(&b.modified_unix_ms).reverse(),
            InstanceContentSortKey::FileSize => a
                .content_summary
                .filesize
                .unwrap_or(0)
                .cmp(&b.content_summary.filesize.unwrap_or(0))
                .reverse(),
            InstanceContentSortKey::Category => crate::component::content_label::compare_categories(
                a.label.category.as_deref(),
                b.label.category.as_deref(),
            ),
        }
    }
}

/// How rows are laid out in a mod, resource pack, shader or plugin list.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, strum::EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum ContentListViewMode {
    /// Icon, name, version, authors and filename.
    #[default]
    Standard,
    /// One line per item: the toggle, the filename and the item's buttons.
    Compact,
}

impl ContentListViewMode {
    pub fn name(self) -> &'static str {
        match self {
            ContentListViewMode::Standard => t::instance::content::view::standard(),
            ContentListViewMode::Compact => t::instance::content::view::compact(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct ContentListDisplay {
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub view_mode: ContentListViewMode,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub show_icons: bool,
    /// Whether rows are tinted with their label's highlight colour.
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub show_label_colors: bool,
    /// Whether rows show their category's name.
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub show_label_names: bool,
}

impl Default for ContentListDisplay {
    fn default() -> Self {
        Self {
            view_mode: ContentListViewMode::Standard,
            show_icons: true,
            show_label_colors: true,
            show_label_names: true,
        }
    }
}

impl ContentListDisplay {
    pub fn is_compact(self) -> bool {
        self.view_mode == ContentListViewMode::Compact
    }

    /// Compact rows never have icons, whatever `show_icons` says.
    pub fn icons_visible(self) -> bool {
        !self.is_compact() && self.show_icons
    }
}

/// A category content can be put in.
///
/// The built-in ones are Modrinth categories, so they take their translated name and icon from
/// there; any other id is a name the user made up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContentCategory {
    pub id: Arc<str>,
    #[serde(
        default,
        skip_serializing_if = "schema::skip_if_none",
        deserialize_with = "schema::try_deserialize"
    )]
    pub color: Option<HexColor>,
    /// The Modrinth tags (such as `library`) that put content in this category automatically.
    /// `None` until the user changes them: a built-in category's own, and none for the user's.
    #[serde(
        default,
        skip_serializing_if = "schema::skip_if_none",
        deserialize_with = "schema::try_deserialize"
    )]
    pub tags: Option<Arc<[Arc<str>]>>,
}

impl ContentCategory {
    pub fn is_builtin(&self) -> bool {
        is_builtin_category(&self.id)
    }

    /// Whether content with `tag` goes in this category automatically.
    pub fn has_tag(&self, tag: &str) -> bool {
        match &self.tags {
            Some(tags) => tags.iter().any(|own| &**own == tag),
            None => builtin_category_tags(&self.id).contains(&tag),
        }
    }

    pub fn tag_list(&self) -> Vec<Arc<str>> {
        match &self.tags {
            Some(tags) => tags.to_vec(),
            None => builtin_category_tags(&self.id).iter().map(|tag| Arc::from(*tag)).collect(),
        }
    }
}

/// Not a Modrinth category, but given a translated name all the same.
pub const OTHER_CONTENT_CATEGORY: &str = "other";

/// The categories every list has, in their first order, with their colour and the tags that file
/// content under them: one for each of Modrinth's common mod and plugin categories. They can be
/// recoloured, reordered and given other tags, but not deleted.
///
/// When content has tags for more than one category, the one higher in the list wins. Libraries
/// come first, as they're often tagged with what they help with too. The broad categories, Utility
/// and Game Mechanics, come last, so content tagged with them and with something more specific
/// goes under the specific one.
const BUILTIN_CATEGORIES: &[(&str, Option<u32>, &[&str])] = &[
    ("library", Some(0x64748b), &["library"]),
    ("management", Some(0x0ea5e9), &["management"]),
    ("worldgen", Some(0x22c55e), &["worldgen"]),
    ("combat", Some(0xef4444), &["combat"]),
    ("optimization", Some(0xeab308), &["optimization"]),
    ("economy", Some(0x84cc16), &["economy"]),
    ("social", Some(0xec4899), &["social"]),
    ("minigame", Some(0xf97316), &["minigame"]),
    ("technology", Some(0x06b6d4), &["technology"]),
    ("magic", Some(0xd946ef), &["magic"]),
    ("adventure", Some(0x14b8a6), &["adventure"]),
    ("storage", Some(0xa16207), &["storage"]),
    ("transportation", Some(0x6366f1), &["transportation"]),
    ("mobs", Some(0xf43f5e), &["mobs"]),
    ("food", Some(0xfb923c), &["food"]),
    ("decoration", Some(0xf472b6), &["decoration"]),
    ("equipment", Some(0x7c3aed), &["equipment"]),
    ("utility", Some(0x3b82f6), &["utility"]),
    ("game-mechanics", Some(0xa855f7), &["game-mechanics"]),
    (OTHER_CONTENT_CATEGORY, None, &[]),
];

pub fn is_builtin_category(id: &str) -> bool {
    BUILTIN_CATEGORIES.iter().any(|(builtin, _, _)| *builtin == id)
}

fn builtin_category_tags(id: &str) -> &'static [&'static str] {
    BUILTIN_CATEGORIES
        .iter()
        .find(|(builtin, _, _)| *builtin == id)
        .map_or(&[], |(_, _, tags)| tags)
}

pub fn default_content_categories() -> Vec<ContentCategory> {
    BUILTIN_CATEGORIES
        .iter()
        .map(|(id, color, _)| ContentCategory {
            id: (*id).into(),
            color: color.map(HexColor::new),
            tags: None,
        })
        .collect()
}

/// Drops entries that don't parse instead of every category, keeps the first of any repeated id,
/// and puts back any built-in category that's missing.
fn deserialize_content_categories<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<ContentCategory>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let Some(entries) = value.as_array() else {
        return Ok(default_content_categories());
    };
    let mut categories: Vec<ContentCategory> = Vec::new();
    for category in entries.iter().filter_map(|entry| ContentCategory::deserialize(entry).ok()) {
        if !categories.iter().any(|existing| existing.id == category.id) {
            categories.push(category);
        }
    }
    add_missing_builtin_categories(&mut categories);
    Ok(categories)
}

/// Adds the built-in categories `categories` lacks, such as ones added in a later version. Each goes
/// before the first category that follows it in the built-in order, so a new, more specific
/// category still comes before the broad ones and can win over them. A category the user made
/// with the same name, in any case, stands in for the built-in one.
fn add_missing_builtin_categories(categories: &mut Vec<ContentCategory>) {
    let defaults = default_content_categories();
    for (index, builtin) in defaults.iter().enumerate() {
        if categories.iter().any(|category| category.id.eq_ignore_ascii_case(&builtin.id)) {
            continue;
        }
        let position = defaults[index + 1..]
            .iter()
            .find_map(|later| categories.iter().position(|category| category.id.eq_ignore_ascii_case(&later.id)))
            .unwrap_or(categories.len());
        categories.insert(position, builtin.clone());
    }
}

fn deserialize_global_content_labels<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<GlobalContentLabel>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| GlobalContentLabel::deserialize(entry).ok())
        .filter(|rule| !rule.keys.is_empty() && rule.keys.iter().all(|key| !key.trim().is_empty()))
        .collect())
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum PreferredAddContentSource {
    #[default]
    Modrinth,
    CurseForge,
    File,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum HytaleAddSource {
    #[default]
    File,
    Curseforge,
    Modtale,
}

fn default_zoom() -> i32 {
    100
}

fn default_modrinth_project_type() -> ModrinthProjectType {
    ModrinthProjectType::Mod
}

fn default_curseforge_class_id() -> CurseforgeClassId {
    CurseforgeClassId::Mod
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotSort {
    #[default]
    Newest,
    Oldest,
    Name,
    NameDescending,
}

impl Default for InterfaceConfig {
    fn default() -> Self {
        Self {
            language: Default::default(),
            active_theme: Default::default(),
            font_family: None,
            font_size: None,
            show_settings_descriptions: true,
            background_image: None,
            background_opacity: default_background_opacity(),
            launcher_translucency: 0,
            blur_behind_launcher: true,
            launcher_opacity: default_launcher_opacity(),
            panel_transparency: default_panel_transparency(),
            frosted_panels: true,
            main_window_bounds: Default::default(),
            settings_separate_window: true,
            settings_hyprland_popout: false,
            game_output_window_bounds: Default::default(),
            main_page: Default::default(),
            page_path: Default::default(),
            sidebar_width: Default::default(),
            settings_sidebar_width: None,
            workspace: Default::default(),
            show_sidebar_icons: true,
            show_settings_sidebar_icons: true,
            show_recent_instances: true,
            show_quickplay_page: true,
            show_instance_quickplay: true,
            quick_delete_mods: Default::default(),
            quick_delete_instance: Default::default(),
            show_delete_button: false,
            edit_lists: true,
            horizon_instance_order: Vec::new(),
            horizon_server_order: Vec::new(),
            quick_delete_skins: Default::default(),
            preferred_add_content_source: Default::default(),
            instance_mods_sort_key: Default::default(),
            instance_mods_sort_enabled_first: Default::default(),
            instance_plugins_sort_key: Default::default(),
            instance_plugins_sort_enabled_first: Default::default(),
            instance_resourcepacks_sort_key: Default::default(),
            instance_resourcepacks_sort_enabled_first: Default::default(),
            instance_shaders_sort_key: Default::default(),
            instance_shaders_sort_enabled_first: Default::default(),
            instance_datapacks_sort_key: Default::default(),
            instance_datapacks_sort_enabled_first: Default::default(),
            instance_mods_display: Default::default(),
            instance_plugins_display: Default::default(),
            instance_resourcepacks_display: Default::default(),
            instance_shaders_display: Default::default(),
            instance_datapacks_display: Default::default(),
            content_categories: default_content_categories(),
            global_content_labels: Vec::new(),
            automatic_content_labels: true,
            content_install_latest: true,
            content_filter_instance_version: true,
            modrinth_page_project_type: default_modrinth_project_type(),
            modrinth_exclusions: Default::default(),
            curseforge_page_class_id: default_curseforge_class_id(),
            hide_main_window_on_launch: false,
            live_game_output_display: LiveGameOutputDisplay::default(),
            reuse_game_output_window: false,
            quit_on_main_closed: false,
            use_os_titlebar: false,
            hide_server_addresses: false,
            hide_usernames: false,
            hide_skins: false,
            show_snapshots_in_create_instance: Default::default(),
            instances_view_mode: Default::default(),
            servers_view_mode: Default::default(),
            hytale_servers_view_mode: Default::default(),
            horizon_instances_view_mode: Default::default(),
            horizon_servers_view_mode: Default::default(),
            horizon_instance_groups: Default::default(),
            horizon_server_groups: Default::default(),
            horizon_icons: Default::default(),
            hytale_add_source: Default::default(),
            instance_group_order: Vec::new(),
            saved_instance_groups: Vec::new(),
            saved_server_groups: Vec::new(),
            instance_groups_closed: Default::default(),
            server_group_order: Vec::new(),
            server_groups_closed: Default::default(),
            instance_card_order: Vec::new(),
            server_card_order: Vec::new(),
            hytale_server_order: Vec::new(),
            column_widths: Default::default(),
            instance_subpage: Default::default(),
            screenshot_list: false,
            screenshot_sort: ScreenshotSort::Newest,
            collapse_capes_in_skins_page: false,
            collapse_capes_in_capes_page: false,
            collapse_ears_in_capes_page: false,
            skin_list_sort_desc: false,
            skin_list_show_3d: true,
            instance_groups: Default::default(),
            migrated_instance_group_order: false,
            instance_group_assignments: Default::default(),
            player_model_zoom: default_zoom(),
            cape_model_zoom: default_zoom(),
            player_model_animate: true,
            disabled_layers: vec![],
            skins_show_nameplate: true,
            skin_editor: SkinEditorPrefs::default(),
            quickplay_preset: QuickplayPreset::Vanilla,
            created_preset_instances: false,
            background_effect: BackgroundEffect::default(),
            background_effect_colors: Default::default(),
            background_animated: true,
            background_quality: EffectQuality::default(),
            custom_background: None,
            background_theme: None,
            random_background: false,
            added_default_backgrounds: Vec::new(),
            added_default_capes: Vec::new(),
            added_default_ears: Vec::new(),
            quickplay_matches_launcher: false,
            show_quickplay_skin: true,
            skin_animation: true,
            snow_effect: false,
        }
    }
}

fn default_background_opacity() -> i32 {
    15
}

fn default_launcher_opacity() -> i32 {
    100
}

fn default_panel_transparency() -> i32 {
    50
}

/// Any less, and the setting for it couldn't be found again.
pub const LEAST_LAUNCHER_OPACITY: i32 = 30;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum WindowBounds {
    #[default]
    Inherit,
    Windowed {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    Maximized {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    Fullscreen {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, strum::EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    #[default]
    Cards,
    List,
    Compact,
}

impl ViewMode {
    pub fn name(self) -> DropdownName {
        match self {
            ViewMode::Cards => DropdownName::translated(t::common::layout::cards),
            ViewMode::List | ViewMode::Compact => {
                let density = if self == ViewMode::Compact {
                    ContentListViewMode::Compact
                } else {
                    ContentListViewMode::Standard
                };
                DropdownName::new(format!("{} · {}", t::common::layout::list(), density.name()))
            },
        }
    }

    pub fn row_height(self, cx: &App) -> gpui::Pixels {
        let font_size = Theme::global(cx).font_size;
        if self == Self::Compact {
            (font_size * 1.5 + gpui::px(2.)).max(gpui::px(26.))
        } else {
            (font_size * 1.5 + gpui::px(10.)).max(gpui::px(34.))
        }
    }
}

/// Which groups are meant. Those of instances and servers are apart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupsOf {
    Minecraft(InstanceKind),
    Horizon(InstanceKind),
}

/// Groups of Horizon's instances or servers, with what's in them. Minecraft's instances say so
/// themselves.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct HorizonGroups {
    /// By instance ID and home, or a server folder.
    pub members: std::collections::BTreeMap<String, Arc<str>>,
    saved: Vec<Arc<str>>,
    order: Vec<Arc<str>>,
    closed: FxHashSet<SharedString>,
}

impl From<InstanceKind> for GroupsOf {
    fn from(kind: InstanceKind) -> Self {
        Self::Minecraft(kind)
    }
}

impl InterfaceConfig {
    pub fn horizon_groups(&self, kind: InstanceKind) -> &HorizonGroups {
        match kind {
            InstanceKind::Client => &self.horizon_instance_groups,
            InstanceKind::DedicatedServer => &self.horizon_server_groups,
        }
    }

    pub fn horizon_groups_mut(&mut self, kind: InstanceKind) -> &mut HorizonGroups {
        match kind {
            InstanceKind::Client => &mut self.horizon_instance_groups,
            InstanceKind::DedicatedServer => &mut self.horizon_server_groups,
        }
    }

    /// The groups someone made, the order they're in, and those that are closed.
    fn groups(&self, of: GroupsOf) -> (&Vec<Arc<str>>, &Vec<Arc<str>>, &FxHashSet<SharedString>) {
        match of {
            GroupsOf::Minecraft(InstanceKind::Client) => {
                (&self.saved_instance_groups, &self.instance_group_order, &self.instance_groups_closed)
            },
            GroupsOf::Minecraft(InstanceKind::DedicatedServer) => {
                (&self.saved_server_groups, &self.server_group_order, &self.server_groups_closed)
            },
            GroupsOf::Horizon(kind) => {
                let groups = self.horizon_groups(kind);
                (&groups.saved, &groups.order, &groups.closed)
            },
        }
    }

    fn groups_mut(&mut self, of: GroupsOf) -> (&mut Vec<Arc<str>>, &mut Vec<Arc<str>>, &mut FxHashSet<SharedString>) {
        match of {
            GroupsOf::Minecraft(InstanceKind::Client) => (
                &mut self.saved_instance_groups,
                &mut self.instance_group_order,
                &mut self.instance_groups_closed,
            ),
            GroupsOf::Minecraft(InstanceKind::DedicatedServer) => (
                &mut self.saved_server_groups,
                &mut self.server_group_order,
                &mut self.server_groups_closed,
            ),
            GroupsOf::Horizon(kind) => {
                let groups = self.horizon_groups_mut(kind);
                (&mut groups.saved, &mut groups.order, &mut groups.closed)
            },
        }
    }

    pub fn saved_groups(&self, of: impl Into<GroupsOf>) -> &[Arc<str>] {
        self.groups(of.into()).0
    }

    pub fn save_group(&mut self, of: impl Into<GroupsOf>, name: SharedString) {
        let of = of.into();
        self.forget_group(of, &name);
        let (groups, order, _) = self.groups_mut(of);
        let name: Arc<str> = name.into();
        groups.push(name.clone());
        order.push(name);
    }

    pub fn forget_group(&mut self, of: impl Into<GroupsOf>, name: &SharedString) {
        let (groups, order, closed) = self.groups_mut(of.into());
        groups.retain(|group| **group != **name);
        order.retain(|group| **group != **name);
        closed.remove(name);
    }

    /// Gives a group another name, in the same place among the others.
    pub fn rename_group(&mut self, of: impl Into<GroupsOf>, name: &SharedString, new: SharedString) {
        let (groups, order, closed) = self.groups_mut(of.into());
        let new_name: Arc<str> = new.clone().into();
        // The new name may be that of a group there once was
        for names in [groups, order] {
            names.retain(|group| **group != *new_name);
            if let Some(group) = names.iter_mut().find(|group| ***group == **name) {
                *group = new_name.clone();
            }
        }
        if closed.remove(name) {
            closed.insert(new);
        } else {
            closed.remove(&new);
        }
    }

    pub fn group_order(&self, of: impl Into<GroupsOf>) -> &[Arc<str>] {
        self.groups(of.into()).1
    }

    pub fn group_order_mut(&mut self, of: impl Into<GroupsOf>) -> &mut Vec<Arc<str>> {
        self.groups_mut(of.into()).1
    }

    pub fn groups_closed(&self, of: impl Into<GroupsOf>) -> &FxHashSet<SharedString> {
        self.groups(of.into()).2
    }

    pub fn groups_closed_mut(&mut self, of: impl Into<GroupsOf>) -> &mut FxHashSet<SharedString> {
        self.groups_mut(of.into()).2
    }

    pub fn manual_order(&self, kind: InstanceKind) -> &[SharedString] {
        match kind {
            InstanceKind::Client => &self.instance_card_order,
            InstanceKind::DedicatedServer => &self.server_card_order,
        }
    }

    pub fn manual_order_mut(&mut self, kind: InstanceKind) -> &mut Vec<SharedString> {
        match kind {
            InstanceKind::Client => &mut self.instance_card_order,
            InstanceKind::DedicatedServer => &mut self.server_card_order,
        }
    }

    pub fn init(cx: &mut App, path: Arc<Path>) {
        cx.set_global(InterfaceConfigHolder {
            config: try_read_json(&path),
            write_task: None,
            path,
        });
    }

    pub fn get(cx: &App) -> &Self {
        &cx.global::<InterfaceConfigHolder>().config
    }

    pub fn force_save(cx: &mut App) {
        cx.global_mut::<InterfaceConfigHolder>().write_to_disk();
    }

    pub fn get_mut(cx: &mut App) -> &mut Self {
        if cx.global::<InterfaceConfigHolder>().write_task.is_none() {
            let task = cx.spawn(async |app| {
                app.background_executor().timer(Duration::from_secs(5)).await;
                _ = app.update_global::<InterfaceConfigHolder, _>(|holder, _| {
                    holder.write_to_disk();
                });
            });

            let holder = cx.global_mut::<InterfaceConfigHolder>();
            holder.write_task = Some(task);
            &mut holder.config
        } else {
            &mut cx.global_mut::<InterfaceConfigHolder>().config
        }
    }

    /// The launcher's background, if the quickplay page is to show it as well.
    pub fn quickplay_launcher_background(&self) -> Option<&Path> {
        self.background_image
            .as_deref()
            .filter(|_| self.quickplay_matches_launcher)
            .map(Path::new)
    }

    /// How much the launcher's backgrounds cover of what's behind the window.
    pub fn background_solidity(&self) -> f32 {
        1.0 - self.launcher_translucency.clamp(0, 100) as f32 / 100.0
    }

    /// The opacity of the window as a whole.
    pub fn window_opacity(&self) -> f32 {
        self.launcher_opacity.clamp(LEAST_LAUNCHER_OPACITY, 100) as f32 / 100.0
    }

    pub fn panel_transparency(&self) -> f32 {
        self.panel_transparency.clamp(0, 100) as f32 / 100.0
    }

    pub fn bg_opacity(&self) -> f32 {
        if self.background_image.is_none() {
            1.0
        } else {
            ((1.0 - self.background_opacity as f32 / 100.0).powi(4) + 0.4) / 1.4
        }
    }
}

impl InterfaceConfigHolder {
    fn write_to_disk(&mut self) {
        self.write_task = None;
        let Ok(bytes) = serde_json::to_vec(&self.config) else {
            return;
        };
        _ = write_safe(&self.path, &bytes);
    }
}

pub(crate) fn try_read_json<T: std::fmt::Debug + Default + for<'de> Deserialize<'de>>(path: &Path) -> T {
    let Ok(data) = std::fs::read(path) else {
        return T::default();
    };
    serde_json::from_slice(&data).unwrap_or_default()
}

pub(crate) fn write_safe(path: &Path, content: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let mut temp = path.to_path_buf();
    temp.add_extension(format!("{}", rand::thread_rng().next_u32()));
    temp.add_extension("new");

    let mut temp_file = std::fs::File::create(&temp)?;

    temp_file.write_all(content)?;
    temp_file.flush()?;
    temp_file.sync_all()?;

    drop(temp_file);

    if let Err(err) = std::fs::rename(&temp, path) {
        _ = std::fs::remove_file(&temp);
        return Err(err);
    }

    Ok(())
}

/// Carries groups created before upstream moved group membership onto the instance itself.
///
/// The old layout kept the group list in `interface.json` plus a list of `(InstanceID, group id)`
/// assignments. Ordering and collapsed state still live in the interface config, so they move
/// across immediately; group membership now lives on the instance and has to go through the
/// backend.
///
/// `InstanceID` is a runtime slab index, so an assignment can only be applied once that instance
/// has actually loaded, and instances arrive one at a time. Each assignment is therefore applied
/// and dropped as its instance shows up, and the legacy group list is only cleared once every
/// assignment has been consumed — clearing it up front would strip the groups off every instance
/// that had not loaded yet.
pub fn migrate_instance_group(instance_id: InstanceID, backend_handle: &BackendHandle, cx: &mut App) {
    if InterfaceConfig::get(cx).instance_groups.is_empty() {
        return;
    }

    let config = InterfaceConfig::get_mut(cx);

    // Ordering and collapsed state don't depend on any instance, so they only need doing once
    if !config.migrated_instance_group_order {
        let legacy_groups = config.instance_groups.clone();
        for group in &legacy_groups {
            let name = Arc::<str>::from(group.name.as_str());
            if !config.instance_group_order.iter().any(|existing| *existing == name) {
                config.instance_group_order.push(name);
            }
            if group.collapsed {
                config.instance_groups_closed.insert(SharedString::from(group.name.clone()));
            }
        }
        config.migrated_instance_group_order = true;
        log::info!("Migrated {} legacy instance groups", legacy_groups.len());
    }

    let Some(position) = config.instance_group_assignments.iter().position(|(id, _)| *id == instance_id) else {
        return;
    };
    let (_, group_id) = config.instance_group_assignments.remove(position);
    let group = config
        .instance_groups
        .iter()
        .find(|group| group.id == group_id)
        .map(|group| group.name.clone());

    if config.instance_group_assignments.is_empty() {
        config.instance_groups.clear();
    }

    InterfaceConfig::force_save(cx);

    if let Some(group) = group {
        backend_handle.send(MessageToBackend::MoveInstanceToGroup {
            instance_id,
            group: group.as_str().into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_groups_survive_restart_and_are_scoped_to_their_page() {
        use InstanceKind::*;
        let mut config: InterfaceConfig = serde_json::from_str(r#"{"instance_group_order":["stale"]}"#).unwrap();
        assert!(config.saved_groups(Client).is_empty());
        config.save_group(Client, "Friends".into());
        config.save_group(DedicatedServer, "Friends".into());
        config.instance_groups_closed.insert("Friends".into());
        let mut restored: InterfaceConfig = serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        assert_eq!(restored.saved_groups(Client), &[Arc::<str>::from("Friends")]);
        restored.forget_group(Client, &"Friends".into());
        assert!(restored.saved_groups(Client).is_empty());
        assert!(restored.instance_groups_closed.is_empty());
        assert_eq!(restored.saved_groups(DedicatedServer), &[Arc::<str>::from("Friends")]);
        assert_eq!(restored.server_group_order, restored.saved_groups(DedicatedServer));
    }

    #[test]
    fn horizon_groups_and_icons_survive_restart_without_mixing_lists() {
        use crate::{entity::horizon::customization_key, pages::horizon::icon::HorizonIcon};
        use InstanceKind::*;
        let mut config: InterfaceConfig = serde_json::from_str("{}").unwrap();
        let home = Path::new("Games/World");
        let client = customization_key(Client, "world", home);
        let server = customization_key(DedicatedServer, "", home);
        for (kind, key, name, icon) in [
            (Client, client.clone(), "Personal", HorizonIcon::Embedded("box.svg".into())),
            (
                DedicatedServer,
                server.clone(),
                "Public",
                HorizonIcon::Picture("0123456789abcdef.png".into()),
            ),
        ] {
            config.save_group(GroupsOf::Horizon(kind), name.into());
            config.horizon_groups_mut(kind).members.insert(key.clone(), name.into());
            config.horizon_icons.insert(key, icon);
        }
        let restored: InterfaceConfig = serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        assert_eq!(restored.horizon_icons.len(), 2);
        assert_eq!(restored.horizon_icons, config.horizon_icons);
        assert_eq!(restored.horizon_groups(Client).members[&client].as_ref(), "Personal");
        assert_eq!(restored.horizon_groups(DedicatedServer).members[&server].as_ref(), "Public");
        assert!(restored.saved_groups(Client).is_empty());
        assert!(restored.saved_groups(DedicatedServer).is_empty());
    }

    #[test]
    fn a_renamed_group_stays_where_it_is() {
        use InstanceKind::*;
        let mut config: InterfaceConfig =
            serde_json::from_str(r#"{"instance_group_order":["Friends","SMP","Old"]}"#).unwrap();
        config.save_group(DedicatedServer, "SMP".into());
        config.instance_groups_closed.insert("SMP".into());
        config.instance_groups_closed.insert("Friends".into());
        config.rename_group(Client, &"SMP".into(), "Old".into());
        assert_eq!(config.group_order(Client), &["Friends".into(), "Old".into()]);
        assert!(config.saved_groups(Client).is_empty(), "it wasn't made on its own");
        assert_eq!(config.groups_closed(Client).len(), 2);
        assert!(config.groups_closed(Client).contains("Old"));
        assert_eq!(config.group_order(DedicatedServer), &["SMP".into()]);

        config.rename_group(DedicatedServer, &"SMP".into(), "Family".into());
        assert_eq!(config.saved_groups(DedicatedServer), &["Family".into()]);
        assert_eq!(config.group_order(DedicatedServer), &["Family".into()]);
    }

    #[test]
    fn old_configs_keep_handles_and_hide_delete_until_enabled() {
        let mut config: InterfaceConfig = serde_json::from_str("{}").unwrap();
        assert!(config.edit_lists);
        assert!(!config.show_delete_button);
        config.edit_lists = false;
        config.show_delete_button = true;
        config.horizon_instance_order = vec!["second".into(), "first".into()];
        config.horizon_server_order = vec!["world".into()];

        let saved: InterfaceConfig = serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        assert!(!saved.edit_lists);
        assert!(saved.show_delete_button);
        assert!(!saved.quick_delete_instance);
        assert_eq!(saved.horizon_instance_order, ["second", "first"]);
        assert_eq!(saved.horizon_server_order, ["world"]);
    }

    #[test]
    fn list_densities_and_manual_orders_are_independent_and_survive_restart() {
        let mut config: InterfaceConfig = serde_json::from_str(
            r#"{
            "preferred_add_content_source":"modrinth",
            "instances_view_mode":"list",
            "instance_card_order":["Mine","Craft"],
            "server_card_order":["Friends","Mine"]
        }"#,
        )
        .unwrap();
        assert_eq!(config.instances_view_mode, ViewMode::List);
        assert_eq!(config.servers_view_mode, ViewMode::Cards);
        assert!(config.hytale_server_order.is_empty());
        config.servers_view_mode = ViewMode::Compact;
        config.hytale_servers_view_mode = ViewMode::Compact;
        config.hytale_server_order.push("Mine".into());
        config.manual_order_mut(InstanceKind::Client).reverse();

        let restored: InterfaceConfig = serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        assert_eq!(restored.instances_view_mode, ViewMode::List);
        assert_eq!(restored.servers_view_mode, ViewMode::Compact);
        assert_eq!(restored.hytale_servers_view_mode, ViewMode::Compact);
        assert_eq!(restored.manual_order(InstanceKind::Client), ["Craft", "Mine"]);
        assert_eq!(restored.manual_order(InstanceKind::DedicatedServer), ["Friends", "Mine"]);
        assert_eq!(restored.hytale_server_order, ["Mine"]);
    }

    #[test]
    fn column_widths_survive_restart_and_stay_per_list() {
        let mut config: InterfaceConfig =
            serde_json::from_str(r#"{"preferred_add_content_source":"modrinth"}"#).unwrap();
        assert!(config.column_widths.is_empty(), "configs from before column widths get none");

        config.column_widths.insert(
            "instances".into(),
            BTreeMap::from([
                ("name".into(), 300.0),
                ("platform".into(), 150.5),
                ("version".into(), 90.0),
            ]),
        );
        config.column_widths.insert("servers".into(), BTreeMap::from([("name".into(), 200.0)]));

        let restored: InterfaceConfig = serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        assert_eq!(restored.column_widths["instances"]["name"], 300.0);
        assert_eq!(restored.column_widths["instances"]["version"], 90.0);
        assert_eq!(restored.column_widths["instances"]["platform"], 150.5);
        assert_eq!(restored.column_widths["servers"]["name"], 200.0);
        assert!(!restored.column_widths["servers"].contains_key("platform"));
    }

    #[test]
    fn corrupt_column_widths_do_not_discard_other_settings() {
        let config: InterfaceConfig = serde_json::from_str(
            r#"{"preferred_add_content_source":"modrinth","settings_separate_window":false,"column_widths":"wide"}"#,
        )
        .unwrap();
        assert!(!config.settings_separate_window);
        assert!(config.column_widths.is_empty());
    }

    #[test]
    fn nothing_has_to_be_in_the_config() {
        let config: InterfaceConfig =
            serde_json::from_str(r#"{"random_background":true,"preferred_add_content_source":"a newer one"}"#).unwrap();
        assert!(config.random_background);
    }

    #[test]
    fn config_from_before_content_labels_gets_the_defaults() {
        let config: InterfaceConfig =
            serde_json::from_str(r#"{"preferred_add_content_source":"modrinth","instance_mods_sort_key":"filename"}"#)
                .unwrap();

        for folder in [
            ContentFolder::Mods,
            ContentFolder::ResourcePacks,
            ContentFolder::Shaders,
            ContentFolder::Plugins,
        ] {
            let display = config.content_list_display(folder);
            assert_eq!(display.view_mode, ContentListViewMode::Standard);
            assert!(display.show_icons);
            assert!(display.icons_visible());
        }
        assert_eq!(config.content_categories, default_content_categories());
        assert!(config.global_content_labels.is_empty());
    }

    #[test]
    fn global_content_labels_round_trip_without_changing_local_preferences() {
        let config: InterfaceConfig = serde_json::from_str(
            r##"{
            "preferred_add_content_source":"modrinth",
            "instance_mods_display":{"view_mode":"compact","show_icons":false},
            "global_content_labels":[
                {"keys":["mods:id:sodium"],"name":"Sodium","label":{"category":"optimization","color":"#123abc"}}
            ]
        }"##,
        )
        .unwrap();
        assert_eq!(config.global_content_labels[0].label.category.as_deref(), Some("optimization"));
        let restored: InterfaceConfig = serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        assert_eq!(restored.global_content_labels, config.global_content_labels);
        assert_eq!(restored.instance_mods_display, config.instance_mods_display);
    }

    #[test]
    fn corrupt_global_rules_do_not_discard_other_rules_or_settings() {
        let config: InterfaceConfig = serde_json::from_str(
            r#"{
            "preferred_add_content_source":"modrinth",
            "settings_separate_window":false,
            "global_content_labels":[42, {"keys":[],"name":"Invalid","label":{}},
                {"keys":["plugins:id:allium"],"name":"Allium","label":{"category":"utility"}}]
        }"#,
        )
        .unwrap();
        assert!(!config.settings_separate_window);
        assert_eq!(config.global_content_labels.len(), 1);
        assert_eq!(&*config.global_content_labels[0].name, "Allium");
    }

    #[test]
    fn browsing_starts_on_the_instance_version_even_if_the_old_toggle_was_off() {
        let config: InterfaceConfig =
            serde_json::from_str(r#"{"preferred_add_content_source":"modrinth","content_filter_version":false}"#)
                .unwrap();
        assert!(config.content_filter_instance_version);

        let config: InterfaceConfig = serde_json::from_str(
            r#"{"preferred_add_content_source":"modrinth","content_filter_instance_version":false}"#,
        )
        .unwrap();
        assert!(!config.content_filter_instance_version);
    }

    #[test]
    fn display_is_kept_per_list() {
        let mut config: InterfaceConfig = serde_json::from_str(r#"{"preferred_add_content_source":"file"}"#).unwrap();
        config.content_list_display_mut(ContentFolder::Plugins).view_mode = ContentListViewMode::Compact;
        config.content_list_display_mut(ContentFolder::ResourcePacks).show_icons = false;

        let config: InterfaceConfig = serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        assert!(config.content_list_display(ContentFolder::Plugins).is_compact());
        assert!(!config.content_list_display(ContentFolder::Mods).is_compact());
        assert!(!config.content_list_display(ContentFolder::ResourcePacks).icons_visible());
        assert!(config.content_list_display(ContentFolder::Mods).icons_visible());
    }

    #[test]
    fn compact_rows_never_show_icons() {
        let display = ContentListDisplay {
            view_mode: ContentListViewMode::Compact,
            show_icons: true,
            ..Default::default()
        };
        assert!(!display.icons_visible());
    }

    #[test]
    fn bad_category_entries_are_dropped_alone() {
        let config: InterfaceConfig = serde_json::from_str(
            r##"{"preferred_add_content_source":"modrinth","content_categories":[
                {"id":"library","color":"#64748b"},{"color":"#ffffff"},{"id":"QoL","color":"nonsense"},7]}"##,
        )
        .unwrap();
        assert_eq!(
            config.content_categories[..2],
            [
                ContentCategory {
                    id: "library".into(),
                    color: Some(HexColor::new(0x64748b)),
                    tags: None,
                },
                ContentCategory {
                    id: "QoL".into(),
                    color: None,
                    tags: None,
                },
            ]
        );
    }

    #[test]
    fn built_in_categories_always_come_back() {
        let ids =
            |config: &InterfaceConfig| config.content_categories.iter().map(|c| c.id.to_string()).collect::<Vec<_>>();
        let default_ids = || default_content_categories().iter().map(|c| c.id.to_string()).collect::<Vec<_>>();

        // Deleted by an older version: put back in their places around the user's own. The user's
        // "Magic" stands in for the built-in one.
        let config: InterfaceConfig = serde_json::from_str(
            r##"{"preferred_add_content_source":"modrinth","content_categories":[
                {"id":"Magic","color":"#a855f7","tags":["magic"]},{"id":"utility"},{"id":"Magic"}]}"##,
        )
        .unwrap();
        let mut expected = default_ids();
        let magic = expected.iter().position(|id| id == "magic").unwrap();
        expected[magic] = "Magic".into();
        assert_eq!(ids(&config), expected);
        let magic = config.content_categories.iter().position(|c| &*c.id == "Magic").unwrap();
        let utility = config.content_categories.iter().position(|c| &*c.id == "utility").unwrap();
        assert!(config.content_categories[magic].has_tag("magic"));
        assert_eq!(config.content_categories[utility].color, None, "a built-in keeps the colour it was given");

        let config: InterfaceConfig =
            serde_json::from_str(r#"{"preferred_add_content_source":"modrinth","content_categories":[]}"#).unwrap();
        assert_eq!(config.content_categories, default_content_categories());

        let config: InterfaceConfig =
            serde_json::from_str(r#"{"preferred_add_content_source":"modrinth","content_categories":"what"}"#).unwrap();
        assert_eq!(config.content_categories, default_content_categories());
    }

    #[test]
    fn new_built_in_categories_go_before_the_broad_ones() {
        let ids =
            |config: &InterfaceConfig| config.content_categories.iter().map(|c| c.id.to_string()).collect::<Vec<_>>();

        // The list as saved before there were more: it becomes the new list, keeping its changes
        let config: InterfaceConfig = serde_json::from_str(
            r##"{"preferred_add_content_source":"modrinth","content_categories":[
                {"id":"library","color":"#64748b"},{"id":"worldgen","color":"#22c55e"},
                {"id":"combat","color":"#ef4444"},{"id":"optimization","color":"#eab308"},
                {"id":"utility","color":"#000000"},{"id":"game-mechanics","color":"#a855f7"},{"id":"other"},
                {"id":"QoL"}]}"##,
        )
        .unwrap();
        let mut expected: Vec<_> = default_content_categories().iter().map(|c| c.id.to_string()).collect();
        expected.push("QoL".into());
        assert_eq!(ids(&config), expected);
        let utility = config.content_categories.iter().find(|c| &*c.id == "utility").unwrap();
        assert_eq!(utility.color, Some(HexColor::new(0)));

        // Moved to the top, a broad category still has the specific ones before it
        let config: InterfaceConfig = serde_json::from_str(
            r##"{"preferred_add_content_source":"modrinth","content_categories":[
                {"id":"utility"},{"id":"library"},{"id":"worldgen"},{"id":"combat"},{"id":"optimization"},
                {"id":"game-mechanics"},{"id":"other"}]}"##,
        )
        .unwrap();
        let position = |id: &str| config.content_categories.iter().position(|c| &*c.id == id).unwrap();
        assert!(position("management") < position("worldgen"));
        assert!(position("decoration") < position("utility") && position("equipment") < position("utility"));
        assert_eq!(config.content_categories.len(), default_content_categories().len());
    }

    #[test]
    fn category_tags_default_until_changed() {
        let mut library = default_content_categories().remove(0);
        assert!(library.has_tag("library"));
        assert!(!library.has_tag("utility"));
        library.tags = Some(Arc::from([Arc::from("utility")]));
        assert!(library.has_tag("utility") && !library.has_tag("library"));
        library.tags = Some(Arc::from([]));
        assert!(library.tag_list().is_empty());

        let own = ContentCategory {
            id: "Quality of life".into(),
            color: None,
            tags: None,
        };
        assert!(own.tag_list().is_empty() && !own.is_builtin());

        let config: InterfaceConfig = serde_json::from_str(r#"{"preferred_add_content_source":"modrinth"}"#).unwrap();
        assert!(config.automatic_content_labels);
        let display = config.content_list_display(ContentFolder::Plugins);
        assert!(display.show_label_colors && display.show_label_names);
    }
}
