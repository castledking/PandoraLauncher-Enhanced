//! Maps game workspaces onto the existing launcher routes and configuration.
use schema::game::GameId;
use serde::{Deserialize, Serialize};

use crate::{icon::PandoraIcon, ui::PageType};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspacePage {
    Quickplay,
    #[default]
    Instances,
    Servers,
    Skins,
    Capes,
    Discover,
}

impl WorkspacePage {
    const ALL: [Self; 6] = [
        Self::Quickplay,
        Self::Instances,
        Self::Servers,
        Self::Skins,
        Self::Capes,
        Self::Discover,
    ];

    pub fn supported(self, game: GameId) -> bool {
        match game {
            GameId::Minecraft => true,
            GameId::Horizon | GameId::Hytale => !matches!(self, Self::Skins | Self::Capes),
            GameId::Unsupported => false,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Quickplay => t::quickplay::title(),
            Self::Instances => t::instance::title(),
            Self::Servers => t::server::title(),
            Self::Skins => t::skins::title(),
            Self::Capes => t::capes::title(),
            Self::Discover => t::workspace::discover(),
        }
    }

    pub fn icon(self) -> PandoraIcon {
        match self {
            Self::Quickplay => PandoraIcon::Rocket,
            Self::Instances => PandoraIcon::Box,
            Self::Servers => PandoraIcon::Server,
            Self::Skins => PandoraIcon::FaceSlightlySmiling,
            Self::Capes => PandoraIcon::Cape,
            Self::Discover => PandoraIcon::Compass,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoverProvider {
    #[default]
    Modrinth,
    CurseForge,
    Modtale,
    Horizon,
}

impl DiscoverProvider {
    pub fn for_game(game: GameId) -> &'static [Self] {
        match game {
            GameId::Minecraft => &[Self::Modrinth, Self::CurseForge],
            GameId::Hytale => &[Self::CurseForge, Self::Modtale],
            // The others are for Skyline, which runs Java mods
            GameId::Horizon => &[Self::Horizon, Self::Modrinth, Self::CurseForge],
            GameId::Unsupported => &[],
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Modrinth => t::modrinth::name(),
            Self::CurseForge => t::curseforge::name(),
            Self::Modtale => "Modtale",
            Self::Horizon => "Horizon",
        }
    }
}

/// Whose account a game is played as. Horizon is a client for Minecraft, so it has the same one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountProvider {
    Microsoft,
    HytaleConnect,
}

pub fn account_provider(game: GameId) -> Option<AccountProvider> {
    match game {
        GameId::Minecraft | GameId::Horizon => Some(AccountProvider::Microsoft),
        GameId::Hytale => Some(AccountProvider::HytaleConnect),
        GameId::Unsupported => None,
    }
}

/// The sidebar is either the icon rail or expanded with labels. Dragging snaps between the two
/// rather than stopping anywhere in the gap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SidebarLayout {
    Rail,
    Expanded,
}

impl SidebarLayout {
    pub const RAIL_WIDTH: f32 = 64.0;
    pub const EXPANDED_WIDTH: f32 = 150.0;
    pub const MAX_WIDTH: f32 = 225.0;

    pub fn from_width(width: f32) -> Self {
        if width < Self::EXPANDED_WIDTH {
            Self::Rail
        } else {
            Self::Expanded
        }
    }

    /// A saved width, moved to whichever layout it's nearest when it falls in the gap between them
    /// (older versions let the sidebar stop there).
    pub fn restored_width(width: f32) -> f32 {
        if !width.is_finite() || width <= 0.0 {
            (Self::EXPANDED_WIDTH + Self::MAX_WIDTH) / 2.0
        } else if width >= Self::EXPANDED_WIDTH {
            width.min(Self::MAX_WIDTH)
        } else if width - Self::RAIL_WIDTH < Self::EXPANDED_WIDTH - width {
            Self::RAIL_WIDTH
        } else {
            Self::EXPANDED_WIDTH
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default)]
struct GameNavigation {
    page: WorkspacePage,
    expanded: bool,
    discover_provider: DiscoverProvider,
}

impl Default for GameNavigation {
    fn default() -> Self {
        Self {
            page: WorkspacePage::default(),
            expanded: true,
            discover_provider: DiscoverProvider::default(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct WorkspaceNavigation {
    /// Whether the launcher looks like it did before 5.0: a sidebar with only Minecraft in it, and
    /// the settings in their old layout. Otherwise the sidebar is grouped by game, with tabs over a
    /// game's pages. The new look used to be two settings that were off by default, which are left
    /// unread so that everyone gets it.
    pub classic_look: bool,
    last_game: GameId,
    /// The game Quickplay was last showing. Quickplay has one sidebar button for every game.
    quickplay_game: GameId,
    minecraft: GameNavigation,
    hytale: GameNavigation,
    pub show_hytale: bool,
    horizon: GameNavigation,
    pub show_horizon: bool,
    pub horizon_launcher: Option<std::path::PathBuf>,
    pub horizon_target: Option<String>,
    pub horizon_play: std::collections::BTreeMap<std::path::PathBuf, bridge::horizon::PlayOptions>,
    pub horizon_servers: std::collections::BTreeMap<std::path::PathBuf, bridge::horizon::ServerOptions>,
    /// The loader and version whose mods are looked for when playing with Skyline.
    pub skyline_mods: bridge::horizon::SkylineMods,
    /// Whether the launcher that's found by itself turned out to be Skyline's.
    pub found_skyline: bool,
}

impl Default for WorkspaceNavigation {
    fn default() -> Self {
        Self {
            classic_look: false,
            last_game: GameId::Minecraft,
            quickplay_game: GameId::Minecraft,
            minecraft: GameNavigation::default(),
            hytale: GameNavigation {
                expanded: false,
                discover_provider: DiscoverProvider::CurseForge,
                ..Default::default()
            },
            show_hytale: true,
            horizon: GameNavigation {
                expanded: false,
                discover_provider: DiscoverProvider::Horizon,
                ..Default::default()
            },
            show_horizon: true,
            horizon_launcher: None,
            horizon_target: None,
            horizon_play: Default::default(),
            horizon_servers: Default::default(),
            skyline_mods: Default::default(),
            found_skyline: false,
        }
    }
}

impl WorkspaceNavigation {
    pub fn games(&self) -> impl Iterator<Item = GameId> + '_ {
        GameId::WORKSPACES.into_iter().filter(|&game| self.visible(game))
    }

    /// Every game is shown until it's turned off in the settings, but the classic look only has
    /// Minecraft.
    pub fn visible(&self, game: GameId) -> bool {
        match game {
            GameId::Minecraft => true,
            GameId::Hytale => !self.classic_look && self.show_hytale,
            GameId::Horizon => !self.classic_look && self.show_horizon,
            GameId::Unsupported => false,
        }
    }

    pub fn pages(&self, game: GameId, show_quickplay: bool, show_skins: bool) -> impl Iterator<Item = WorkspacePage> {
        let visible = self.visible(game);
        WorkspacePage::ALL.into_iter().filter(move |page| {
            visible
                && page.supported(game)
                && (*page != WorkspacePage::Quickplay || show_quickplay)
                && (!matches!(page, WorkspacePage::Skins | WorkspacePage::Capes) || show_skins)
        })
    }

    pub fn active_game(&self, route: &PageType) -> GameId {
        let game = route.workspace().map_or(self.last_game, |(game, _)| game);
        if self.visible(game) { game } else { GameId::Minecraft }
    }

    fn game(&self, game: GameId) -> &GameNavigation {
        match game {
            GameId::Hytale => &self.hytale,
            GameId::Horizon => &self.horizon,
            _ => &self.minecraft,
        }
    }

    fn game_mut(&mut self, game: GameId) -> &mut GameNavigation {
        match game {
            GameId::Hytale => &mut self.hytale,
            GameId::Horizon => &mut self.horizon,
            _ => &mut self.minecraft,
        }
    }

    pub fn expanded(&self, game: GameId) -> bool {
        self.game(game).expanded
    }

    pub fn set_expanded(&mut self, game: GameId, expanded: bool) {
        self.game_mut(game).expanded = expanded;
    }

    /// Whether Horizon is played through Skyline, the fork that also runs Java mods.
    pub fn skyline(&self) -> bool {
        self.found_skyline || self.horizon_launcher.as_ref().is_some_and(|launcher| launcher.ends_with("skyline"))
    }

    pub fn provider(&self, game: GameId) -> DiscoverProvider {
        if game == GameId::Horizon && !self.skyline() {
            return DiscoverProvider::Horizon;
        }
        let providers = DiscoverProvider::for_game(game);
        let selected = self.game(game).discover_provider;
        if providers.contains(&selected) {
            selected
        } else {
            providers.first().copied().unwrap_or_default()
        }
    }

    pub fn set_provider(&mut self, game: GameId, provider: DiscoverProvider) {
        if DiscoverProvider::for_game(game).contains(&provider) {
            self.game_mut(game).discover_provider = provider;
        }
    }

    pub fn target(
        &self,
        game: GameId,
        page: Option<WorkspacePage>,
        show_quickplay: bool,
        show_skins: bool,
    ) -> PageType {
        if !self.visible(game) {
            return PageType::Instances;
        }
        let supports = |page| self.pages(game, show_quickplay, show_skins).any(|p| p == page);
        // Quickplay has its own sidebar button, so a game's own button goes to its other pages.
        // Older versions saved Quickplay as the page to go back to.
        let page = page
            .filter(|&page| supports(page))
            .or_else(|| Some(self.game(game).page).filter(|&page| page != WorkspacePage::Quickplay && supports(page)))
            .unwrap_or_default();
        match (game, page) {
            (GameId::Horizon, page) => PageType::Horizon { page },
            (GameId::Hytale, page) => PageType::Hytale { page },
            (_, WorkspacePage::Quickplay) => PageType::Quickplay,
            (_, WorkspacePage::Instances) => PageType::Instances,
            (_, WorkspacePage::Servers) => PageType::Servers,
            (_, WorkspacePage::Skins) => PageType::Skins,
            (_, WorkspacePage::Capes) => PageType::Capes,
            (_, WorkspacePage::Discover) => self.provider(game).minecraft_route(),
        }
    }

    /// The same page of another game, or its Quickplay for a page that it doesn't have.
    pub fn counterpart(&self, game: GameId, page: WorkspacePage, show_quickplay: bool, show_skins: bool) -> PageType {
        let page = if page.supported(game) {
            page
        } else {
            WorkspacePage::Quickplay
        };
        self.target(game, Some(page), show_quickplay, show_skins)
    }

    /// Where the sidebar's Quickplay button goes: Quickplay for the game it last showed.
    pub fn quickplay_target(&self, show_skins: bool) -> PageType {
        let game = if self.visible(self.quickplay_game) && WorkspacePage::Quickplay.supported(self.quickplay_game) {
            self.quickplay_game
        } else {
            GameId::Minecraft
        };
        self.target(game, Some(WorkspacePage::Quickplay), true, show_skins)
    }

    pub fn record_route(&mut self, route: &PageType) {
        let Some((game, page)) = route.workspace() else {
            return;
        };
        if !self.visible(game) || !page.supported(game) {
            return;
        }
        self.last_game = game;
        if page == WorkspacePage::Quickplay {
            self.quickplay_game = game;
        } else {
            self.game_mut(game).page = page;
        }
        match route {
            PageType::Modrinth { installing_for: None } => self.set_provider(game, DiscoverProvider::Modrinth),
            PageType::Curseforge { installing_for: None } => self.set_provider(game, DiscoverProvider::CurseForge),
            _ => {},
        }
    }
}

impl DiscoverProvider {
    /// The existing catalog routes retain their project and installation workflows.
    pub fn minecraft_route(self) -> PageType {
        match self {
            Self::CurseForge => PageType::Curseforge { installing_for: None },
            _ => PageType::Modrinth { installing_for: None },
        }
    }
}

impl PageType {
    pub fn workspace(&self) -> Option<(GameId, WorkspacePage)> {
        let page = match self {
            Self::Quickplay => WorkspacePage::Quickplay,
            Self::Instances | Self::InstancePage { .. } => WorkspacePage::Instances,
            Self::Servers | Self::ServerPage { .. } => WorkspacePage::Servers,
            Self::Skins | Self::SkinEditor => WorkspacePage::Skins,
            Self::Capes | Self::CapeEditor | Self::EarsEditor => WorkspacePage::Capes,
            Self::Modrinth { .. }
            | Self::ModrinthProject { .. }
            | Self::Curseforge { .. }
            | Self::CurseforgeProject { .. } => WorkspacePage::Discover,
            Self::Horizon { page } => return Some((GameId::Horizon, *page)),
            Self::HorizonServer { .. } => return Some((GameId::Horizon, WorkspacePage::Servers)),
            Self::HorizonInstance { .. } => return Some((GameId::Horizon, WorkspacePage::Instances)),
            Self::Hytale { page } => return Some((GameId::Hytale, *page)),
            Self::HytaleServerPage { .. } | Self::HytaleBrowse { .. } => {
                return Some((GameId::Hytale, WorkspacePage::Servers));
            },
            Self::Import | Self::Syncing | Self::Changelog | Self::Settings => return None,
        };
        Some((GameId::Minecraft, page))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interface_config::InterfaceConfig;

    #[test]
    fn the_classic_look_only_has_minecraft() {
        // Saved while the new look was a preview that was still off
        let config: InterfaceConfig = serde_json::from_str(
            r#"{"preferred_add_content_source":"modrinth","main_page":{"hytale":{"page":"servers"}},"new_settings":false,
                "workspace":{"last_game":"hytale","quickplay_game":"hytale","multi_game":false,"show_hytale":true}}"#,
        )
        .unwrap();
        let mut nav = config.workspace.clone();
        assert!(!nav.classic_look, "the new look is for everyone");
        assert_eq!(nav.games().collect::<Vec<_>>(), GameId::WORKSPACES);
        assert_eq!(nav.active_game(&config.main_page), GameId::Hytale);

        nav.classic_look = true;
        assert!(!nav.visible(GameId::Hytale) && !nav.visible(GameId::Horizon));
        assert_eq!(nav.games().collect::<Vec<_>>(), vec![GameId::Minecraft]);
        assert_eq!(nav.active_game(&config.main_page), GameId::Minecraft);
        assert_eq!(nav.quickplay_target(true), PageType::Quickplay);
        assert_eq!(nav.target(GameId::Hytale, Some(WorkspacePage::Servers), true, true), PageType::Instances);
        let saved: InterfaceConfig = serde_json::from_value(serde_json::json!({
            "preferred_add_content_source": "modrinth",
            "workspace": serde_json::to_value(&nav).unwrap(),
        }))
        .unwrap();
        assert!(saved.workspace.classic_look, "the setting is saved");
        assert!(saved.workspace.show_hytale, "and so are the games to go back to");
    }

    #[test]
    fn workspace_config_round_trips_and_global_pages_keep_the_active_game() {
        let mut config = InterfaceConfig::default();
        config.sidebar_width = 104.0;
        config.workspace.set_expanded(GameId::Minecraft, false);
        config.workspace.set_expanded(GameId::Hytale, true);
        config.workspace.record_route(&PageType::Servers);
        config.workspace.set_provider(GameId::Hytale, DiscoverProvider::Modtale);
        config.workspace.record_route(&PageType::Hytale {
            page: WorkspacePage::Discover,
        });
        config.main_page = PageType::Import;

        let saved = serde_json::to_vec(&config).unwrap();
        let config: InterfaceConfig = serde_json::from_slice(&saved).unwrap();
        let nav = &config.workspace;
        assert_eq!(nav.active_game(&config.main_page), GameId::Hytale);
        assert_eq!(nav.target(GameId::Minecraft, None, true, true), PageType::Servers);
        assert_eq!(
            nav.target(GameId::Hytale, None, true, true),
            PageType::Hytale {
                page: WorkspacePage::Discover
            }
        );
        assert!(nav.expanded(GameId::Hytale));
        assert!(!nav.expanded(GameId::Minecraft));
        assert_eq!(nav.provider(GameId::Hytale), DiscoverProvider::Modtale);
        assert_eq!(nav.provider(GameId::Minecraft), DiscoverProvider::Modrinth);
        assert_eq!(SidebarLayout::from_width(config.sidebar_width), SidebarLayout::Rail);
    }

    #[test]
    fn legacy_ui_configuration_keeps_minecraft_as_the_active_game() {
        let config: InterfaceConfig = serde_json::from_str(
            r#"{"preferred_add_content_source":"modrinth","sidebar_width":64.0,"main_page":"servers"}"#,
        )
        .unwrap();
        assert_eq!(config.main_page, PageType::Servers);
        assert_eq!(config.workspace.active_game(&config.main_page), GameId::Minecraft);
        assert_eq!(SidebarLayout::from_width(config.sidebar_width), SidebarLayout::Rail);
    }

    #[test]
    fn transfers_servers_and_filters_unsupported_pages() {
        let mut nav = WorkspaceNavigation::default();
        assert_eq!(
            nav.target(GameId::Hytale, Some(WorkspacePage::Servers), true, true),
            PageType::Hytale {
                page: WorkspacePage::Servers
            }
        );
        assert_eq!(
            nav.target(GameId::Hytale, Some(WorkspacePage::Skins), true, true),
            PageType::Hytale {
                page: WorkspacePage::Instances
            }
        );
        for page in [WorkspacePage::Skins, WorkspacePage::Capes] {
            assert!(nav.pages(GameId::Minecraft, true, true).any(|shown| shown == page));
            assert!(!nav.pages(GameId::Minecraft, true, false).any(|shown| shown == page));
            assert!(!nav.pages(GameId::Hytale, true, true).any(|shown| shown == page));
        }
        assert!(!nav.pages(GameId::Minecraft, false, true).any(|page| page == WorkspacePage::Quickplay));
        nav.show_hytale = false;
        assert_eq!(nav.games().collect::<Vec<_>>(), vec![GameId::Minecraft, GameId::Horizon]);
        assert_eq!(
            nav.active_game(&PageType::Hytale {
                page: WorkspacePage::Servers
            }),
            GameId::Minecraft
        );
    }

    #[test]
    fn switching_games_keeps_the_page_or_goes_to_quickplay() {
        let nav = WorkspaceNavigation::default();
        let hytale = |page| PageType::Hytale { page };
        let switch = |page| nav.counterpart(GameId::Hytale, page, true, true);
        assert_eq!(switch(WorkspacePage::Servers), hytale(WorkspacePage::Servers));
        for page in [WorkspacePage::Skins, WorkspacePage::Capes] {
            assert_eq!(switch(page), hytale(WorkspacePage::Quickplay));
        }
        // Unless that's turned off
        assert_eq!(
            nav.counterpart(GameId::Hytale, WorkspacePage::Capes, false, true),
            hytale(WorkspacePage::Instances)
        );
        assert_eq!(
            nav.counterpart(GameId::Minecraft, WorkspacePage::Quickplay, true, true),
            PageType::Quickplay
        );
    }

    #[test]
    fn quickplay_is_one_page_for_every_game() {
        let mut nav = WorkspaceNavigation::default();
        assert_eq!(nav.quickplay_target(true), PageType::Quickplay);
        nav.record_route(&PageType::Servers);
        nav.record_route(&PageType::Hytale {
            page: WorkspacePage::Quickplay,
        });
        let hytale_quickplay = PageType::Hytale {
            page: WorkspacePage::Quickplay,
        };
        assert_eq!(nav.quickplay_target(true), hytale_quickplay);
        assert_eq!(nav.active_game(&hytale_quickplay), GameId::Hytale);
        // A game's own button doesn't go back to Quickplay
        assert_eq!(nav.target(GameId::Minecraft, None, true, true), PageType::Servers);
        assert_eq!(
            nav.target(GameId::Hytale, None, true, true),
            PageType::Hytale {
                page: WorkspacePage::Instances
            }
        );
        // Turning the Quickplay page off turns it off for every game
        assert!(!nav.pages(GameId::Hytale, false, true).any(|page| page == WorkspacePage::Quickplay));
        nav.show_hytale = false;
        assert_eq!(nav.quickplay_target(true), PageType::Quickplay);
    }

    #[test]
    fn quickplay_saved_by_older_versions_isnt_a_games_own_page() {
        let config: InterfaceConfig = serde_json::from_str(
            r#"{"preferred_add_content_source":"modrinth","workspace":{"minecraft":{"page":"quickplay"}}}"#,
        )
        .unwrap();
        assert_eq!(config.workspace.target(GameId::Minecraft, None, true, true), PageType::Instances);
        assert_eq!(config.workspace.quickplay_target(true), PageType::Quickplay);
    }

    #[test]
    fn saved_sidebar_widths_snap_to_the_rail_or_the_expanded_range() {
        assert_eq!(SidebarLayout::from_width(64.0), SidebarLayout::Rail);
        assert_eq!(SidebarLayout::from_width(150.0), SidebarLayout::Expanded);
        assert_eq!(SidebarLayout::from_width(225.0), SidebarLayout::Expanded);

        for saved in [48.0, 65.0, 106.0] {
            assert_eq!(SidebarLayout::restored_width(saved), 64.0, "saved width {saved}");
        }
        for saved in [108.0, 149.0] {
            assert_eq!(SidebarLayout::restored_width(saved), 150.0, "saved width {saved}");
        }
        assert_eq!(SidebarLayout::restored_width(180.0), 180.0);
        assert_eq!(SidebarLayout::restored_width(999.0), 225.0);
        assert_eq!(SidebarLayout::restored_width(0.0), 187.5);
        assert_eq!(SidebarLayout::restored_width(f32::NAN), 187.5);
    }

    #[test]
    fn providers_are_game_scoped_and_contextual_installs_preserve_discover_selection() {
        let mut nav = WorkspaceNavigation::default();
        assert_eq!(
            DiscoverProvider::for_game(GameId::Hytale),
            &[DiscoverProvider::CurseForge, DiscoverProvider::Modtale]
        );
        nav.set_provider(GameId::Minecraft, DiscoverProvider::Modtale);
        nav.set_provider(GameId::Hytale, DiscoverProvider::Modrinth);
        assert_eq!(nav.provider(GameId::Minecraft), DiscoverProvider::Modrinth);
        assert_eq!(nav.provider(GameId::Hytale), DiscoverProvider::CurseForge);
        nav.record_route(&PageType::Curseforge {
            installing_for: Some("Minecraft modpack".into()),
        });
        assert_eq!(nav.provider(GameId::Minecraft), DiscoverProvider::Modrinth);
        nav.record_route(&PageType::Curseforge { installing_for: None });
        assert_eq!(
            nav.target(GameId::Minecraft, Some(WorkspacePage::Discover), true, true),
            PageType::Curseforge { installing_for: None }
        );
    }

    #[test]
    fn horizon_has_its_own_routes_and_shares_the_microsoft_account() {
        let mut nav = WorkspaceNavigation::default();
        assert!(nav.visible(GameId::Horizon));
        let pages = nav.pages(GameId::Horizon, true, true).collect::<Vec<_>>();
        assert_eq!(
            pages,
            [
                WorkspacePage::Quickplay,
                WorkspacePage::Instances,
                WorkspacePage::Servers,
                WorkspacePage::Discover
            ]
        );
        for page in pages.into_iter().filter(|page| *page != WorkspacePage::Quickplay) {
            let target = nav.target(GameId::Horizon, Some(page), true, true);
            assert_eq!(target.workspace(), Some((GameId::Horizon, page)));
            nav.record_route(&target);
            assert_eq!(nav.target(GameId::Horizon, None, true, true), target);
        }
        assert_eq!(nav.provider(GameId::Horizon), DiscoverProvider::Horizon);
        assert_eq!(account_provider(GameId::Horizon), Some(AccountProvider::Microsoft));
        let quickplay = PageType::Horizon {
            page: WorkspacePage::Quickplay,
        };
        assert_eq!(nav.quickplay_target(true), PageType::Quickplay);
        nav.record_route(&quickplay);
        assert_eq!(nav.quickplay_target(true), quickplay);
        nav.show_horizon = false;
        assert_eq!(nav.quickplay_target(true), PageType::Quickplay);
        nav.show_horizon = true;
        nav.classic_look = true;
        assert!(!nav.visible(GameId::Horizon));
    }

    #[test]
    fn hytale_uses_its_own_account_entry_point() {
        assert_eq!(account_provider(GameId::Minecraft), Some(AccountProvider::Microsoft));
        assert_eq!(account_provider(GameId::Hytale), Some(AccountProvider::HytaleConnect));
        assert_eq!(account_provider(GameId::Unsupported), None);
    }
}
