use std::{collections::HashMap, fs, path::Path, rc::Rc, sync::Arc, time::Duration};

use gpui::{App, Global, Hsla, SharedString, Task};
use gpui_component::{ActiveTheme, Colorize, ThemeConfig, ThemeRegistry};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Deserialize;

use crate::{component::background_effect::BackgroundEffect, interface_config::InterfaceConfig};

const BUNDLED_THEMES: &str = include_str!("../../../assets/themes/backgrounds.json");

#[derive(Deserialize)]
struct ThemePack {
    themes: Vec<ThemeEntry>,
}

#[derive(Deserialize)]
struct ThemeEntry {
    #[serde(flatten)]
    config: Rc<ThemeConfig>,
    #[serde(default)]
    background_effects: EffectColors,
    launch_button: Option<Hsla>,
}

impl ThemeEntry {
    fn launch_button_color(&self) -> Option<Hsla> {
        self.launch_button.or(self.background_effects.default)
    }
}

#[derive(Default, Deserialize)]
struct EffectColors {
    default: Option<Hsla>,
    #[serde(flatten)]
    colors: HashMap<String, Hsla>,
}

impl EffectColors {
    fn color(&self, effect: BackgroundEffect) -> Option<Hsla> {
        self.colors.get(effect.as_ref()).copied().or(self.default)
    }
}

type ThemeEntries = HashMap<SharedString, ThemeEntry>;

pub(crate) struct LauncherThemes {
    entries: ThemeEntries,
    revision: usize,
    _watch_task: Option<Task<()>>,
}

impl Global for LauncherThemes {}

impl LauncherThemes {
    pub(crate) fn init(folder: Arc<Path>, cx: &mut App) {
        let revision = cx.try_global::<Self>().map_or(0, |themes| themes.revision + 1);
        let watch_task = Self::watch(folder.clone(), cx)
            .inspect_err(|err| log::warn!("Unable to watch theme folder {}: {err}", folder.display()))
            .ok();
        let entries = Self::load(&folder, cx);
        cx.set_global(Self {
            entries,
            revision,
            _watch_task: watch_task,
        });
    }

    fn load(folder: &Path, cx: &App) -> ThemeEntries {
        let mut entries = ThemeRegistry::global(cx)
            .default_themes()
            .values()
            .map(|config| {
                (
                    config.name.clone(),
                    ThemeEntry {
                        config: config.clone(),
                        background_effects: EffectColors::default(),
                        launch_button: None,
                    },
                )
            })
            .collect();
        Self::add_pack(&mut entries, BUNDLED_THEMES)
            .unwrap_or_else(|err| log::error!("Unable to load bundled themes: {err}"));
        Self::load_custom(&mut entries, folder);
        entries
    }

    fn load_custom(entries: &mut ThemeEntries, folder: &Path) {
        let paths = match fs::read_dir(folder) {
            Ok(paths) => paths,
            Err(err) => {
                log::warn!("Unable to read theme folder {}: {err}", folder.display());
                return;
            },
        };
        let mut paths: Vec<_> = paths
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| is_theme_file(path))
            .filter(|path| path.is_file())
            .collect();
        paths.sort();
        for path in paths {
            let result = fs::read_to_string(&path)
                .map_err(anyhow::Error::from)
                .and_then(|content| Self::add_pack(entries, &content).map_err(Into::into));
            if let Err(err) = result {
                log::warn!("Unable to load theme file {}: {err}", path.display());
            }
        }
    }

    fn add_pack(entries: &mut ThemeEntries, content: &str) -> serde_json::Result<()> {
        for entry in serde_json::from_str::<ThemePack>(content)?.themes {
            if !entry.config.name.trim().is_empty() {
                entries.entry(entry.config.name.clone()).or_insert(entry);
            }
        }
        Ok(())
    }

    fn watch(folder: Arc<Path>, cx: &mut App) -> anyhow::Result<Task<()>> {
        fs::create_dir_all(&folder)?;
        let (send, mut recv) = tokio::sync::mpsc::channel(1);
        let mut watcher = RecommendedWatcher::new(
            move |event: notify::Result<Event>| match event {
                Ok(event)
                    if !event.kind.is_access()
                        && (event.paths.is_empty() || event.paths.iter().any(|path| is_theme_file(path))) =>
                {
                    let _ = send.try_send(());
                },
                Err(err) => log::warn!("Unable to watch for theme file changes: {err}"),
                _ => {},
            },
            notify::Config::default(),
        )?;
        watcher.watch(&folder, RecursiveMode::NonRecursive)?;

        let executor = cx.background_executor().clone();
        Ok(cx.spawn(async move |cx| {
            let _watcher = watcher;
            while recv.recv().await.is_some() {
                // Let editors finish writing or replacing the file before reading it.
                executor.timer(Duration::from_millis(150)).await;
                let _ = recv.try_recv();
                let _ = cx.update(|cx| {
                    let entries = Self::load(&folder, cx);
                    let themes = cx.global_mut::<Self>();
                    themes.entries = entries;
                    themes.revision += 1;
                    InterfaceConfig::apply_theme(cx, false);
                });
            }
        }))
    }

    pub(crate) fn config(name: &SharedString, cx: &App) -> Option<Rc<ThemeConfig>> {
        cx.global::<Self>().entries.get(name).map(|entry| entry.config.clone())
    }

    /// The theme someone means by `name`, which can be a part of its name, such as "arcade".
    pub(crate) fn find(name: &str, cx: &App) -> Option<SharedString> {
        find_theme(name, Self::sorted_configs(cx).into_iter().map(|config| &config.name)).cloned()
    }

    pub(crate) fn sorted_configs(cx: &App) -> Vec<&ThemeConfig> {
        let mut configs: Vec<_> = cx.global::<Self>().entries.values().map(|entry| entry.config.as_ref()).collect();
        configs.sort_by_cached_key(|config| (!config.is_default, config.mode, config.name.to_lowercase()));
        configs
    }

    pub(crate) fn revision(cx: &App) -> usize {
        cx.global::<Self>().revision
    }

    pub(crate) fn effect_color(effect: BackgroundEffect, cx: &App) -> Hsla {
        let theme = cx.theme();
        let custom_color = InterfaceConfig::get(cx).background_effect_colors.get(&effect).copied();
        custom_color
            .or_else(|| {
                cx.global::<Self>()
                    .entries
                    .get(theme.theme_name())
                    .and_then(|entry| entry.background_effects.color(effect))
            })
            .unwrap_or(theme.blue)
    }

    pub(crate) fn launch_button_color(cx: &App) -> Hsla {
        let theme = cx.theme();
        cx.global::<Self>()
            .entries
            .get(theme.theme_name())
            .and_then(ThemeEntry::launch_button_color)
            .unwrap_or(theme.blue)
    }
}

/// The best match for `wanted`: all of a name, or else the start of one, or else any other part.
/// Only letters and digits count, so "solar-flare" is "Solar Flare".
fn find_theme<'a>(wanted: &str, names: impl Iterator<Item = &'a SharedString>) -> Option<&'a SharedString> {
    let simplify =
        |name: &str| -> String { name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() };
    let wanted = simplify(wanted);
    if wanted.is_empty() {
        return None;
    }
    names
        .filter_map(|name| {
            let simplified = simplify(name);
            let position = simplified.find(&wanted)?;
            Some(((simplified != wanted, position != 0), name))
        })
        // The first of those that match equally well
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, name)| name)
}

/// The launch button on the quickplay page, tinted by the theme or by what pressing it would do.
pub(crate) struct LaunchButtonColors {
    pub background: Hsla,
    pub hover: Hsla,
    pub border: Hsla,
}

impl LaunchButtonColors {
    pub fn new(tint: Hsla, theme_background: Hsla) -> Self {
        // Oklab keeps the hue while darkening; mixing in HSL drifts blue towards purple
        Self {
            background: tint.mix_oklab(theme_background, 0.4).opacity(0.92),
            hover: tint.mix_oklab(theme_background, 0.55).opacity(0.95),
            border: tint.opacity(0.8),
        }
    }
}

fn is_theme_file(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpui_packs_use_each_variant_name() {
        let mut entries = ThemeEntries::new();
        LauncherThemes::add_pack(
            &mut entries,
            r##"{
            "$schema": "https://example.com/theme-schema.json",
            "name": "Example pack",
            "themes": [
                { "name": "Example Light", "mode": "light", "colors": { "base.blue": "#0060de" } },
                { "name": "Example Dark", "mode": "dark", "shadow": false }
            ]
        }"##,
        )
        .unwrap();
        assert_eq!(entries.len(), 2);
        let light = &entries["Example Light"];
        assert_eq!(light.config.mode, gpui_component::ThemeMode::Light);
        assert_eq!(serde_json::to_value(&light.config.colors).unwrap()["base.blue"], "#0060de");
        assert_eq!(light.background_effects.color(BackgroundEffect::RetroGrid), None);
        assert_eq!(entries["Example Dark"].config.shadow, Some(false));
    }

    #[test]
    fn bundled_palettes_have_distinct_effect_colors_and_fallbacks() {
        let mut entries = ThemeEntries::new();
        LauncherThemes::add_pack(&mut entries, BUNDLED_THEMES).unwrap();
        assert_eq!(entries.len(), 3);
        for effect in [
            BackgroundEffect::RetroGrid,
            BackgroundEffect::NebulaVoxels,
            BackgroundEffect::NebulaGrid,
            BackgroundEffect::NebulaParticles,
            BackgroundEffect::NebulaWaves,
            BackgroundEffect::MatrixRain,
        ] {
            let mut colors: Vec<_> =
                entries.values().map(|entry| entry.background_effects.colors[effect.as_ref()]).collect();
            colors.sort();
            colors.dedup();
            assert_eq!(colors.len(), entries.len(), "{effect:?}");
        }
        let palette = &entries["Arcade Dusk"].background_effects;
        assert_eq!(palette.color(BackgroundEffect::RetroGrid), Some(gpui::rgb(0xff64c4).into()));
        assert_eq!(palette.color(BackgroundEffect::NebulaLightning), Some(gpui::rgb(0xbd90ff).into()));
    }

    fn contrast(one: Hsla, other: Hsla) -> f32 {
        let luminance = |color: Hsla| {
            let gpui::Rgba { r, g, b, .. } = color.into();
            let linear = |channel: f32| {
                if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
        };
        let (one, other) = (luminance(one), luminance(other));
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    #[test]
    fn launch_buttons_match_their_theme_and_stay_readable() {
        let mut entries = ThemeEntries::new();
        LauncherThemes::add_pack(&mut entries, BUNDLED_THEMES).unwrap();
        assert_eq!(entries["Arcade Dusk"].launch_button_color(), Some(gpui::rgb(0xff64c4).into()));

        for (name, entry) in &entries {
            let mut theme = gpui_component::Theme::default();
            theme.apply_config(&entry.config);
            let colors = LaunchButtonColors::new(entry.launch_button_color().unwrap(), theme.background);
            for (state, background) in [("normal", colors.background), ("hovered", colors.hover)] {
                let contrast = contrast(gpui::white(), theme.background.blend(background));
                assert!(contrast >= 4.5, "{name} {state} launch button contrast is {contrast:.2}:1");
            }
        }

        LauncherThemes::add_pack(
            &mut entries,
            r##"{ "themes": [
                { "name": "Effects only", "background_effects": { "default": "#ad8bff" } },
                { "name": "Neither" }
            ] }"##,
        )
        .unwrap();
        assert_eq!(entries["Effects only"].launch_button_color(), Some(gpui::rgb(0xad8bff).into()));
        assert_eq!(entries["Neither"].launch_button_color(), None);
    }

    #[test]
    fn bundled_themes_keep_primary_button_labels_readable() {
        let mut entries = ThemeEntries::new();
        LauncherThemes::add_pack(&mut entries, BUNDLED_THEMES).unwrap();

        for (name, entry) in entries {
            let mut theme = gpui_component::Theme::default();
            theme.apply_config(&entry.config);
            for (state, background) in [
                ("normal", theme.button_primary),
                ("hovered", theme.button_primary_hover),
                ("pressed", theme.button_primary_active),
            ] {
                let contrast = contrast(theme.button_primary_foreground, theme.background.blend(background));
                assert!(contrast >= 4.5, "{name} {state} primary button contrast is {contrast:.2}:1");
            }
        }
    }

    #[test]
    fn themes_are_found_by_part_of_their_name() {
        let names = [
            "Default Dark",
            "Default Light",
            "Arcade Dusk",
            "Dark",
            "Phosphor Green",
            "Solar Flare",
        ]
        .map(SharedString::new_static);
        let find = |wanted: &str| find_theme(wanted, names.iter()).map(|name| name.as_ref());
        assert_eq!(find("arcade"), Some("Arcade Dusk"));
        assert_eq!(find("Arcade Dusk"), Some("Arcade Dusk"));
        assert_eq!(find("solar-flare"), Some("Solar Flare"));
        assert_eq!(find("PHOSPHOR"), Some("Phosphor Green"));
        assert_eq!(find("green"), Some("Phosphor Green"));
        assert_eq!(find("dark"), Some("Dark"));
        assert_eq!(find("default"), Some("Default Dark"));
        assert_eq!(find("part"), None);
        assert_eq!(find(" "), None);
    }

    #[test]
    fn effect_overrides_round_trip_with_alpha_and_default_to_empty() {
        let mut config = InterfaceConfig::default();
        let legacy = serde_json::to_value(&config).unwrap();
        assert!(legacy.get("background_effect_colors").is_none());
        assert!(
            serde_json::from_value::<InterfaceConfig>(legacy)
                .unwrap()
                .background_effect_colors
                .is_empty()
        );

        let color = gpui::rgba(0x57dbabcc).into();
        config.background_effect_colors.insert(BackgroundEffect::RetroGrid, color);
        let saved = serde_json::to_value(&config).unwrap();
        assert_eq!(saved["background_effect_colors"]["retro_grid"], "#57dbabcc");
        let loaded = serde_json::from_value::<InterfaceConfig>(saved).unwrap();
        assert_eq!(loaded.background_effect_colors, config.background_effect_colors);
    }
}
