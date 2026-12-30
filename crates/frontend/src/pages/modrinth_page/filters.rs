//! Modrinth filters describe individual versions. Exclusions apply to the whole project.
use std::collections::BTreeSet;

use enumset::EnumSet;
use gpui::{Anchor, Context, IntoElement, ScrollStrategy, SharedString, Window, div, prelude::*, px};
use gpui_component::{
    ActiveTheme, Disableable, Selectable, Sizable, button::Button, checkbox::Checkbox, input::Input, popover::Popover,
    scroll::ScrollableElement, v_flex,
};
use schema::loader::Loader;
use schema::modrinth::{
    ModrinthEnvironment, ModrinthHit, ModrinthLoader, ModrinthProjectType, ModrinthSearchResult,
    ModrinthSideRequirement,
};
use ustr::Ustr;

use super::{ModrinthSearchPage, categories_for, loaders_offered_for};
use crate::interface_config::InterfaceConfig;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Exclusion {
    Loader(&'static str),
    Category(&'static str),
    Environment(ModrinthEnvironment),
}

impl Exclusion {
    fn id(self) -> &'static str {
        match self {
            Self::Loader(id) | Self::Category(id) => id,
            Self::Environment(env) => env.as_str(),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Environment(env) => t::modrinth::environment::get(env.as_str()).unwrap_or(env.as_str()),
            _ => t::modrinth::category::get(self.id(), false).unwrap_or(self.id()),
        }
    }

    fn facet(self, kind: ModrinthProjectType) -> String {
        let field = match self {
            Self::Loader(_) if !kind.loader_facet_uses_categories() => "loaders",
            Self::Environment(_) => "environment",
            _ => "categories",
        };
        format!("{field}!={}", self.id())
    }

    fn matches(self, hit: &ModrinthHit) -> bool {
        match self {
            Self::Loader(id) | Self::Category(id) => [hit.categories.as_deref(), hit.display_categories.as_deref()]
                .into_iter()
                .flatten()
                .flatten()
                .any(|tag| tag.as_str() == id),
            Self::Environment(env) => {
                let environments = hit.environment.as_deref().unwrap_or_default();
                if environments.iter().any(|&e| e != ModrinthEnvironment::Unknown) {
                    return environments.contains(&env);
                }
                // Older projects only expose the two side requirements.
                use ModrinthSideRequirement::{Required, Unsupported};
                matches!(
                    (env, hit.client_side, hit.server_side),
                    (ModrinthEnvironment::ClientOnly, Some(Required), Some(Unsupported))
                        | (ModrinthEnvironment::ServerOnly, Some(Unsupported), Some(Required))
                        | (ModrinthEnvironment::ClientAndServer, Some(Required), Some(Required))
                )
            },
        }
    }
}

// The same allowlist drives the menu and the request. Never put arbitrary saved values
// into a facet, or silently carry options from one search tab into another.
fn groups(kind: ModrinthProjectType) -> [(&'static str, Vec<Exclusion>); 3] {
    use ModrinthProjectType::*;
    let loaders: &[&str] = match kind {
        Plugin => &[
            "folia",
            "bukkit",
            "paper",
            "purpur",
            "spigot",
            "sponge",
            "bungeecord",
            "geyser",
            "velocity",
            "waterfall",
            "datapack",
            "fabric",
            "forge",
            "neoforge",
            "quilt",
        ],
        Mod => &[
            "fabric", "forge", "neoforge", "quilt", "datapack", "folia", "paper", "spigot", "bukkit", "purpur",
        ],
        Modpack => &["fabric", "forge", "neoforge", "quilt"],
        Datapack => &[
            "fabric", "forge", "neoforge", "quilt", "folia", "paper", "spigot", "bukkit", "purpur",
        ],
        Shader => &["iris", "optifine", "canvas", "vanilla"],
        _ => &[],
    };
    let environments: &[ModrinthEnvironment] = match kind {
        Mod | Modpack => &[
            ModrinthEnvironment::ClientOnly,
            ModrinthEnvironment::ServerOnly,
            ModrinthEnvironment::ClientAndServer,
            ModrinthEnvironment::SingleplayerOnly,
            ModrinthEnvironment::DedicatedServerOnly,
        ],
        _ => &[],
    };
    let extra_categories: &[&str] = match kind {
        Mod => &["game-mechanics"],
        Plugin | Datapack => super::FILTER_MOD_CATEGORIES,
        Resourcepack => &[
            "audio",
            "blocks",
            "core-shaders",
            "entities",
            "environment",
            "equipment",
            "fonts",
            "gui",
            "items",
            "locale",
            "models",
            "8x-",
            "16x",
            "32x",
            "48x",
            "64x",
            "128x",
            "256x",
            "512x+",
        ],
        Shader => &[
            "atmosphere",
            "bloom",
            "colored-lighting",
            "foliage",
            "path-tracing",
            "pbr",
            "reflections",
            "shadows",
            "potato",
            "low",
            "medium",
            "high",
            "screenshot",
        ],
        _ => &[],
    };
    let categories = categories_for(kind);
    [
        (t::instance::loader(), loaders.iter().map(|id| Exclusion::Loader(id)).collect()),
        (
            t::modrinth::category::environment(),
            environments.iter().copied().map(Exclusion::Environment).collect(),
        ),
        (
            t::instance::content::categories(),
            categories
                .iter()
                .chain(extra_categories.iter().filter(|id| !categories.contains(id)))
                .map(|id| Exclusion::Category(id))
                .collect(),
        ),
    ]
}

/// A negative facet can still match a mixed-loader project via another version
/// (modrinth/code#8729). Guard every page locally, including cached pages. Advance
/// by the raw page even when *all* its results are hidden.
pub(super) fn append_page(
    hits: &mut Vec<ModrinthHit>,
    result: &ModrinthSearchResult,
    exclusions: &[Exclusion],
) -> Option<usize> {
    hits.extend(
        result
            .hits
            .iter()
            .filter(|hit| !exclusions.iter().any(|e| e.matches(hit)))
            .cloned()
            .map(|mut hit| {
                if let Some(description) = hit.description {
                    hit.description = Some(description.replace('\n', " ").into());
                }
                hit
            }),
    );
    let next = result.offset + result.hits.len();
    (!result.hits.is_empty() && next < result.total_hits).then_some(next)
}

pub(super) struct SearchFilters<'a> {
    kind: ModrinthProjectType,
    version: Option<Ustr>,
    loaders: EnumSet<ModrinthLoader>,
    categories: &'a BTreeSet<&'static str>,
    saved: Option<&'a BTreeSet<String>>,
}

impl SearchFilters<'_> {
    // A loader required by the current instance takes priority over a saved exclusion.
    // Changing tabs or opening a different instance shouldn't destroy that preference.
    fn included(&self, option: Exclusion) -> bool {
        match option {
            Exclusion::Loader(id) => self.loaders.iter().any(|loader| loader.id() == id),
            Exclusion::Category(id) => self.categories.contains(id),
            Exclusion::Environment(_) => false,
        }
    }

    pub(super) fn exclusions(&self) -> Vec<Exclusion> {
        let Some(saved) = self.saved else { return Vec::new() };
        groups(self.kind)
            .into_iter()
            .flat_map(|(_, options)| options)
            .filter(|option| saved.contains(option.id()) && !self.included(*option))
            .collect()
    }

    pub(super) fn facets(&self, exclusions: &[Exclusion]) -> String {
        let project_type = match self.kind {
            ModrinthProjectType::Other => "mod",
            kind => kind.as_str(),
        };
        let mut facets = vec![vec![format!("project_type={project_type}")]];
        if self.kind.has_loader_and_version()
            && let Some(version) = self.version
        {
            facets.push(vec![format!("versions={version}")]);
        }
        if !self.loaders.is_empty() {
            // Paper is one inclusion in the UI, but accepts several plugin platforms.
            // Each alternative (e.g. Spigot) can still be excluded independently.
            let mut loaders = Vec::new();
            for loader in self.loaders {
                match loader {
                    ModrinthLoader::Paper | ModrinthLoader::Babric => {
                        loaders.extend(
                            loader
                                .as_pandora()
                                .unwrap()
                                .modrinth_candidates(self.version.as_deref().unwrap_or_default()),
                        );
                    },
                    _ => loaders.push(loader),
                }
            }
            let field = match self.kind {
                ModrinthProjectType::Mod | ModrinthProjectType::Plugin => "loaders",
                _ => "categories",
            };
            facets.push(loaders.iter().map(|loader| format!("{field}:{}", loader.id())).collect());
        }
        if !self.categories.is_empty() {
            facets.push(self.categories.iter().map(|tag| format!("categories:{tag}")).collect());
        }
        // Separate groups are ANDed. ORing the negatives lets nearly every project through.
        facets.extend(exclusions.iter().map(|option| vec![option.facet(self.kind)]));
        serde_json::to_string(&facets).expect("facets contain only strings")
    }
}

impl ModrinthSearchPage {
    pub(super) fn filters<'a>(&'a self, config: &'a InterfaceConfig) -> SearchFilters<'a> {
        let kind = config.modrinth_page_project_type;
        let loaders = match kind {
            ModrinthProjectType::Datapack => EnumSet::only(self.datapack_loader),
            ModrinthProjectType::Shader => self.shader_loaders,
            _ => (self.filter_loaders & loaders_offered_for(kind))
                .iter()
                .map(Loader::as_modrinth_loader)
                .collect(),
        };
        SearchFilters {
            kind,
            version: self.filter_version,
            loaders,
            categories: &self.filter_categories,
            saved: config.modrinth_exclusions.get(kind.as_str()),
        }
    }

    fn edit_exclusions(&mut self, change: Option<(Exclusion, bool)>, cx: &mut Context<Self>) {
        let config = InterfaceConfig::get_mut(cx);
        let kind = config.modrinth_page_project_type.as_str();
        if let Some((option, checked)) = change {
            let saved = config.modrinth_exclusions.entry(kind.to_owned()).or_default();
            if checked {
                saved.insert(option.id().to_owned());
            } else {
                saved.remove(option.id());
                if saved.is_empty() {
                    config.modrinth_exclusions.remove(kind);
                }
            }
        } else {
            config.modrinth_exclusions.remove(kind);
        }
        self.hits.clear();
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        self.reload(cx);
        cx.notify();
    }

    pub(super) fn exclusion_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let config = InterfaceConfig::get(cx);
        let active = self.filters(config).exclusions();
        let title = t::modrinth::exclude();
        let label = if active.is_empty() {
            title.to_string()
        } else {
            format!("{title} ({})", active.len())
        };
        let page = cx.entity();
        Popover::new("modrinth-exclusions")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("exclude")
                    .outline()
                    .dropdown_caret(true)
                    .label(label)
                    .selected(!active.is_empty())
                    .when(!active.is_empty(), |b| {
                        b.tooltip(active.iter().map(|item| item.label()).collect::<Vec<_>>().join(", "))
                    }),
            )
            .on_open_change(cx.listener(|page, open, window, cx| {
                if *open {
                    page.exclusion_search.update(cx, |state, cx| {
                        state.set_value("", window, cx);
                        state.focus(window, cx);
                    });
                }
            }))
            .content(move |_, window, cx| page.update(cx, |page, cx| page.exclusion_choices(window, cx)))
    }

    fn exclusion_choices(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let config = InterfaceConfig::get(cx);
        let filters = self.filters(config);
        let active = filters.exclusions();
        let search = self.exclusion_search.read(cx).text().to_string().trim().to_lowercase();
        let mut choices = v_flex().gap_1().overflow_y_scrollbar();
        let mut rows = 0;
        for (section, mut options) in groups(filters.kind) {
            options.retain(|option| option.label().to_lowercase().contains(&search) || option.id().contains(&search));
            if options.is_empty() {
                continue;
            }
            rows += 1 + options.len();
            choices = choices.child(div().text_sm().text_color(cx.theme().muted_foreground).py_1().child(section));
            for option in options {
                let included = filters.included(option);
                choices = choices.child(
                    Checkbox::new(SharedString::from(format!("exclude-{}", option.id())))
                        .w_full()
                        .py_1()
                        .label(option.label())
                        .checked(active.contains(&option))
                        .disabled(included)
                        .when(included, |c| c.tooltip(t::modrinth::included_filter()))
                        .on_click(
                            cx.listener(move |page, checked, _, cx| page.edit_exclusions(Some((option, *checked)), cx)),
                        ),
                );
            }
        }
        let max_height = (window.viewport_size().height * 0.45).min(px(350.));
        let height = max_height.min(window.rem_size() * (rows.max(1) as f32 * 2.25));
        v_flex()
            .w(px(280.))
            .gap_2()
            .children(crate::explained(
                div().text_sm().text_color(cx.theme().muted_foreground).child(t::modrinth::exclude_hint()),
                cx,
            ))
            .child(Input::new(&self.exclusion_search).cleanable(true).small())
            .child(div().h(height).when_else(
                rows == 0,
                |this| this.text_color(cx.theme().muted_foreground).child(t::common::no_results()),
                |this| this.child(choices),
            ))
            .child(
                Button::new("clear-exclusions")
                    .small()
                    .outline()
                    .label(t::modrinth::clear_exclusions())
                    .disabled(filters.saved.is_none_or(|s| s.is_empty()))
                    .on_click(cx.listener(|page, _, _, cx| page.edit_exclusions(None, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use enumset::EnumSet;
    use schema::modrinth::{
        ModrinthEnvironment, ModrinthHit, ModrinthLoader, ModrinthProjectType, ModrinthSearchResult,
    };
    use serde_json::{Value, json};
    use ustr::Ustr;

    use super::{Exclusion, SearchFilters, append_page, groups};
    use crate::interface_config::InterfaceConfig;

    fn hit(id: &str, tags: &[&str]) -> ModrinthHit {
        serde_json::from_value(json!({
            "project_id":id, "project_type":"mod", "author":"author", "downloads":1,
            "categories":tags, "display_categories":["paper"]
        }))
        .unwrap()
    }

    #[test]
    fn beta_search_keeps_beta_and_bukkit_distinct_from_release_and_paper() {
        for (kind, loader, expected) in [
            (ModrinthProjectType::Plugin, ModrinthLoader::Paper, json!(["loaders:bukkit"])),
            (
                ModrinthProjectType::Mod,
                ModrinthLoader::Babric,
                json!(["loaders:babric", "loaders:fabric"]),
            ),
            (ModrinthProjectType::Mod, ModrinthLoader::Ornithe, json!(["loaders:ornithe"])),
        ] {
            let filters = SearchFilters {
                kind,
                version: Some(Ustr::from("b1.7.3")),
                loaders: EnumSet::only(loader),
                categories: &BTreeSet::new(),
                saved: None,
            };
            let facets: Value = serde_json::from_str(&filters.facets(&[])).unwrap();
            assert_eq!(facets[1], json!(["versions=b1.7.3"]));
            assert_eq!(facets[2], expected);
        }
    }

    #[test]
    fn paper_search_combines_compatible_platforms_with_independent_exclusions() {
        let saved = ["folia", "library", "paper", "utility", "anything-else"].map(String::from).into();
        let filters = SearchFilters {
            kind: ModrinthProjectType::Plugin,
            version: Some(Ustr::from("1.21.4")),
            loaders: EnumSet::only(ModrinthLoader::Paper),
            categories: &BTreeSet::from(["utility"]),
            saved: Some(&saved),
        };
        // Includes take priority. Unrecognised settings never become query fragments.
        let exclusions = filters.exclusions();
        assert_eq!(exclusions, [Exclusion::Loader("folia"), Exclusion::Category("library")]);
        let facets: Value = serde_json::from_str(&filters.facets(&exclusions)).unwrap();
        assert_eq!(
            facets,
            json!([
                ["project_type=plugin"],
                ["versions=1.21.4"],
                ["loaders:paper", "loaders:spigot", "loaders:bukkit", "loaders:purpur"],
                ["categories:utility"],
                ["loaders!=folia"],
                ["categories!=library"]
            ])
        );
    }

    #[test]
    fn mixed_loader_and_hidden_tags_are_filtered_without_skipping_the_next_page() {
        let mut results = Vec::new();
        let exclusions = [Exclusion::Loader("folia"), Exclusion::Category("library")];
        let mut page = ModrinthSearchResult {
            offset: 0,
            total_hits: 4,
            limit: 2,
            hits: [
                hit("veinminer", &["bukkit", "fabric", "folia", "paper"]),
                hit("lib", &["paper", "library"]),
            ]
            .into(),
        };
        assert_eq!(append_page(&mut results, &page, &exclusions), Some(2));
        assert!(results.is_empty());
        page.offset = 2;
        let mut badges_only = hit("legacy", &[]);
        badges_only.categories = None;
        badges_only.display_categories = Some([Ustr::from("folia")].into());
        page.hits = [badges_only, hit("paper-only", &["paper", "foliage"])].into();
        assert_eq!(append_page(&mut results, &page, &exclusions), None);
        assert_eq!(results.len(), 1);
        assert_eq!(&*results[0].project_id, "paper-only");
        // A cached response must also be reusable after clearing the exclusions.
        let mut unfiltered = Vec::new();
        assert_eq!(append_page(&mut unfiltered, &page, &[]), None);
        assert_eq!(unfiltered.len(), 2);
        page.hits = [].into();
        assert_eq!(append_page(&mut results, &page, &exclusions), None);
    }

    #[test]
    fn modpacks_use_category_facets_and_environment_matches_any_version() {
        let saved = ["fabric", "client_only"].map(String::from).into();
        let filters = SearchFilters {
            kind: ModrinthProjectType::Modpack,
            version: None,
            loaders: EnumSet::only(ModrinthLoader::Forge),
            categories: &BTreeSet::new(),
            saved: Some(&saved),
        };
        let facets: Value = serde_json::from_str(&filters.facets(&filters.exclusions())).unwrap();
        assert_eq!(
            facets,
            json!([
                ["project_type=modpack"],
                ["categories:forge"],
                ["categories!=fabric"],
                ["environment!=client_only"]
            ])
        );
        let mut pack = hit("pack", &["forge"]);
        pack.environment = Some([ModrinthEnvironment::ServerOnly, ModrinthEnvironment::ClientOnly].into());
        assert!(Exclusion::Environment(ModrinthEnvironment::ClientOnly).matches(&pack));
        assert!(!Exclusion::Environment(ModrinthEnvironment::ClientAndServer).matches(&pack));
    }

    #[test]
    fn legacy_environment_is_used_only_when_modrinth_omits_known_environments() {
        use schema::modrinth::ModrinthSideRequirement::{Required, Unsupported};
        let mut project = hit("legacy", &["fabric"]);
        project.client_side = Some(Required);
        project.server_side = Some(Unsupported);
        let client_only = Exclusion::Environment(ModrinthEnvironment::ClientOnly);
        assert!(client_only.matches(&project));
        project.environment = Some([ModrinthEnvironment::Unknown].into());
        assert!(client_only.matches(&project));
        project.environment = Some([ModrinthEnvironment::ClientOnlyServerOptional].into());
        assert!(!client_only.matches(&project));
    }

    #[test]
    fn each_tab_offers_distinct_exclusions() {
        use ModrinthProjectType::*;
        for (kind, example) in [
            (Mod, "client_only"),
            (Plugin, "folia"),
            (Modpack, "fabric"),
            (Datapack, "game-mechanics"),
            (Shader, "iris"),
            (Resourcepack, "128x"),
        ] {
            let mut ids = BTreeSet::new();
            for (_, options) in groups(kind) {
                for option in options {
                    assert!(ids.insert(option.id()), "duplicate {option:?} in {kind:?}");
                    assert!(!option.label().is_empty());
                }
            }
            assert!(ids.contains(example));
        }
    }

    #[test]
    fn old_preferences_start_empty_and_exclusions_round_trip_per_tab() {
        let mut config: InterfaceConfig =
            serde_json::from_str(r#"{"preferred_add_content_source":"modrinth"}"#).unwrap();
        assert!(config.modrinth_exclusions.is_empty());
        config.modrinth_exclusions.insert("plugin".into(), ["folia".to_owned()].into());
        let restored: InterfaceConfig = serde_json::from_value(serde_json::to_value(config).unwrap()).unwrap();
        assert!(restored.modrinth_exclusions["plugin"].contains("folia"));
        assert!(!restored.modrinth_exclusions.contains_key("mod"));
    }
}
