use std::{collections::HashMap, fs, path::Path, rc::Rc, sync::Arc, time::Duration};

use gpui::{App, Global, Hsla, SharedString, Task};
use gpui_component::{ActiveTheme, ThemeConfig, ThemeRegistry};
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

    #[test]
    fn bundled_themes_keep_primary_button_labels_readable() {
        let mut entries = ThemeEntries::new();
        LauncherThemes::add_pack(&mut entries, BUNDLED_THEMES).unwrap();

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

        for (name, entry) in entries {
            let mut theme = gpui_component::Theme::default();
            theme.apply_config(&entry.config);
            let foreground = luminance(theme.button_primary_foreground);
            for (state, background) in [
                ("normal", theme.button_primary),
                ("hovered", theme.button_primary_hover),
                ("pressed", theme.button_primary_active),
            ] {
                let background = luminance(theme.background.blend(background));
                let contrast = (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05);
                assert!(contrast >= 4.5, "{name} {state} primary button contrast is {contrast:.2}:1");
            }
        }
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
