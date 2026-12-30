use std::{
    cell::Cell,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    h_flex,
    notification::Notification,
    select::{Select, SelectEvent},
    slider::{Slider, SliderEvent, SliderState},
    switch::Switch,
    v_flex,
};
use strum::IntoEnumIterator;

use crate::{
    FrontendDirectories, backgrounds,
    component::{
        background_effect::{self, BackgroundEffect, EffectPalette, EffectQuality},
        named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem, SearchableNamedDropdown},
    },
    icon::PandoraIcon,
    interface_config::{InterfaceConfig, LEAST_LAUNCHER_OPACITY, LiveGameOutputDisplay},
    settings::{SettingGroup, SettingItem, SettingItemWidget, SettingPage, SettingsRoot},
    themes::LauncherThemes,
};

pub(super) fn create_page(window: &mut Window, cx: &mut App) -> SettingPage {
    SettingPage::new(
        t::settings::appearance,
        vec![
            SettingGroup::new(Some(t::settings::appearance::theme), theme_items(window, cx)),
            SettingGroup::new(Some(t::settings::appearance::transparency), transparency_items(cx)),
            SettingGroup::new(Some(t::settings::appearance::window), {
                let mut items = Vec::from(window_items(window, cx));
                items.splice(2..2, hyprland_popout_item());
                items
            }),
            SettingGroup::new(Some(t::settings::appearance::background), background_items(cx)),
            SettingGroup::new(Some(t::settings::appearance::sidebar), {
                // The settings only have icons in their sidebar in the new look
                let [recent_instances, sidebar_icons, _] = sidebar_items();
                [recent_instances, sidebar_icons]
            }),
        ],
    )
}

pub(super) fn theme_items(window: &mut Window, cx: &mut App) -> [SettingItem; 8] {
    [
        SettingItem {
            title: t::settings::appearance::theme::base_theme,
            description: t::settings::appearance::theme::base_theme_desc,
            widget: create_theme_dropdown(window, cx),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::theme::open_theme_folder,
            description: t::settings::appearance::theme::open_theme_folder_desc,
            widget: SettingItemWidget::Any(Rc::new({
                move |_, _| {
                    Button::new("open-theme-folder")
                        .info()
                        .icon(PandoraIcon::FolderOpen)
                        .label(t::settings::appearance::theme::open_theme_folder())
                        .on_click({
                            move |_, window, cx| {
                                let theme_folder = cx.global::<FrontendDirectories>().theme_folder.clone();
                                crate::open_folder(&theme_folder, window, cx);
                            }
                        })
                        .into_any_element()
                }
            })),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::background_image,
            description: t::settings::appearance::background_image_desc,
            widget: SettingItemWidget::Any(Rc::new(|_window, cx| {
                let has_background = InterfaceConfig::get(cx).background_image.is_some();
                let choose = Button::new("choose-background")
                    .icon(PandoraIcon::Image)
                    .label(if has_background {
                        t::settings::appearance::change_image()
                    } else {
                        t::settings::appearance::choose_image()
                    })
                    .on_click(|_, window, cx| {
                        let keep_in = cx.global::<FrontendDirectories>().background_folder.clone();
                        select_background(
                            t::settings::appearance::choose_background(),
                            |_| true,
                            Some(keep_in),
                            |path, cx| {
                                backgrounds::set(Some(&path), cx);
                            },
                            window,
                            cx,
                        );
                    });
                let controls = h_flex().gap_2();
                let controls = if has_background {
                    let clear =
                        Button::new("clear-background").label("×").danger().on_click(cx.listener(|_, _, _, cx| {
                            backgrounds::set(None, cx);
                        }));
                    controls.child(choose).child(clear)
                } else {
                    controls.child(choose)
                };
                controls.into_any_element()
            })),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::random_background,
            description: t::settings::appearance::random_background_desc,
            widget: SettingItemWidget::Any(Rc::new(|_, cx| {
                Switch::new("random-background")
                    .checked(InterfaceConfig::get(cx).random_background)
                    .on_click(|random, _, cx| backgrounds::set_random(*random, cx))
                    .into_any_element()
            })),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::backgrounds_folder,
            description: t::settings::appearance::backgrounds_folder_desc,
            widget: SettingItemWidget::Any(Rc::new(|_, _| {
                Button::new("open-backgrounds-folder")
                    .info()
                    .icon(PandoraIcon::FolderOpen)
                    .label(t::settings::appearance::open_backgrounds_folder())
                    .on_click(|_, window, cx| {
                        let folder = cx.global::<FrontendDirectories>().background_folder.clone();
                        crate::open_folder(&folder, window, cx);
                    })
                    .into_any_element()
            })),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::background_opacity,
            description: t::settings::appearance::background_opacity_desc,
            widget: create_percent_slider(
                0..=100,
                |cfg| cfg.background_opacity,
                |cfg, val| cfg.background_opacity = val,
                |config| config.background_image.is_some(),
                cx,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::theme::font,
            description: t::settings::appearance::theme::font_desc,
            widget: create_font_dropdown(window, cx),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::theme::font_size,
            description: t::settings::appearance::theme::font_size_desc,
            widget: SettingItemWidget::Integer {
                get: |cx| cx.theme().font_size.as_f32().round() as i32,
                set: |val, cx| {
                    InterfaceConfig::get_mut(cx).set_font_size(val);
                    InterfaceConfig::apply_theme(cx, true);
                },
                min: Some(8),
                max: Some(32),
            },
            ..Default::default()
        },
    ]
}

pub(super) fn transparency_items(cx: &mut App) -> [SettingItem; 5] {
    let always = |_: &InterfaceConfig| true;
    [
        SettingItem {
            title: t::settings::appearance::transparency::translucency,
            description: t::settings::appearance::transparency::translucency_desc,
            widget: create_percent_slider(
                0..=100,
                |cfg| cfg.launcher_translucency,
                |cfg, val| cfg.launcher_translucency = val,
                always,
                cx,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::transparency::blur,
            description: t::settings::appearance::transparency::blur_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.blur_behind_launcher,
                |cfg, val| cfg.blur_behind_launcher = val,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::transparency::opacity,
            description: t::settings::appearance::transparency::opacity_desc,
            widget: create_percent_slider(
                LEAST_LAUNCHER_OPACITY..=100,
                |cfg| cfg.launcher_opacity,
                |cfg, val| cfg.launcher_opacity = val,
                always,
                cx,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::transparency::panels,
            description: t::settings::appearance::transparency::panels_desc,
            widget: create_percent_slider(
                0..=100,
                |cfg| cfg.panel_transparency,
                |cfg, val| cfg.panel_transparency = val,
                |config| config.background_image.is_some(),
                cx,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::transparency::frosted,
            description: t::settings::appearance::transparency::frosted_desc,
            widget: SettingItemWidget::Switch(|cfg| cfg.frosted_panels, |cfg, val| cfg.frosted_panels = val),
            ..Default::default()
        },
    ]
}

/// There only is one on Hyprland, which tiles windows unless they belong to another one.
pub(super) fn hyprland_popout_item() -> Option<SettingItem> {
    crate::is_on_hyprland().then(|| SettingItem {
        title: t::settings::appearance::window::settings_hyprland_popout,
        description: t::settings::appearance::window::settings_hyprland_popout_desc,
        widget: SettingItemWidget::Switch(
            |cfg| cfg.settings_hyprland_popout,
            |cfg, val| cfg.settings_hyprland_popout = val,
        ),
        shown: Some(|_, cfg| cfg.settings_separate_window),
        ..Default::default()
    })
}

pub(super) fn window_items(window: &mut Window, cx: &mut App) -> [SettingItem; 10] {
    [
        SettingItem {
            title: t::settings::appearance::window::settings_descriptions,
            description: t::settings::appearance::window::settings_descriptions_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.show_settings_descriptions,
                |cfg, val| cfg.show_settings_descriptions = val,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::window::settings_separate_window,
            description: t::settings::appearance::window::settings_separate_window_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.settings_separate_window,
                |cfg, val| cfg.settings_separate_window = val,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::window::use_os_titlebar,
            description: t::settings::appearance::window::use_os_titlebar_desc,
            always_described: true,
            widget: SettingItemWidget::Switch(|cfg| cfg.use_os_titlebar, |cfg, val| cfg.use_os_titlebar = val),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::window::classic_look,
            description: t::settings::appearance::window::classic_look_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.workspace.classic_look,
                |cfg, val| cfg.workspace.classic_look = val,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::window::hide_main_window,
            description: t::settings::appearance::window::hide_main_window_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.hide_main_window_on_launch,
                |cfg, val| cfg.hide_main_window_on_launch = val,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::window::quit_when_main_window_closed,
            description: t::settings::appearance::window::quit_when_main_window_closed_desc,
            widget: SettingItemWidget::Switch(|cfg| cfg.quit_on_main_closed, |cfg, val| cfg.quit_on_main_closed = val),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::general::general::live_game_output_display,
            description: t::settings::general::general::live_game_output_display_desc,
            widget: create_live_game_output_dropdown(window, cx),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::general::general::reuse_game_output_window,
            description: t::settings::general::general::reuse_game_output_window_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.reuse_game_output_window,
                |cfg, val| cfg.reuse_game_output_window = val,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::general::general::show_quickplay_page,
            description: t::settings::general::general::show_quickplay_page_desc,
            widget: SettingItemWidget::Switch(|cfg| cfg.show_quickplay_page, |cfg, val| cfg.show_quickplay_page = val),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::general::general::show_instance_quickplay,
            description: t::settings::general::general::show_instance_quickplay_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.show_instance_quickplay,
                |cfg, val| cfg.show_instance_quickplay = val,
            ),
            ..Default::default()
        },
    ]
}

pub(super) fn background_items(cx: &mut App) -> [SettingItem; 9] {
    [
        SettingItem {
            title: t::settings::appearance::background::animated,
            description: t::settings::appearance::background::animated_desc,
            widget: SettingItemWidget::Switch(|cfg| cfg.background_animated, |cfg, val| cfg.background_animated = val),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::background::show_skin,
            description: t::settings::appearance::background::show_skin_desc,
            widget: SettingItemWidget::Switch(|cfg| cfg.show_quickplay_skin, |cfg, val| cfg.show_quickplay_skin = val),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::background::skin_animation,
            description: t::settings::appearance::background::skin_animation_desc,
            widget: SettingItemWidget::Switch(|cfg| cfg.skin_animation, |cfg, val| cfg.skin_animation = val),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::background::snow,
            description: t::settings::appearance::background::snow_desc,
            widget: SettingItemWidget::Switch(|cfg| cfg.snow_effect, |cfg, val| cfg.snow_effect = val),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::background::quality,
            description: t::settings::appearance::background::quality_desc,
            widget: create_quality_slider(cx),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::background::effect,
            description: t::settings::appearance::background::effect_desc,
            widget: SettingItemWidget::FullWidth(Rc::new(|_, cx| render_effect_picker(cx))),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::background::effect_color,
            description: t::settings::appearance::background::effect_color_desc,
            widget: SettingItemWidget::Any(Rc::new(render_effect_color)),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::background::custom,
            description: t::settings::appearance::background::custom_desc,
            widget: SettingItemWidget::Any(Rc::new(|_, cx| render_custom_background(cx))),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::background::match_launcher,
            description: t::settings::appearance::background::match_launcher_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.quickplay_matches_launcher,
                |cfg, val| cfg.quickplay_matches_launcher = val,
            ),
            ..Default::default()
        },
    ]
}

pub(super) fn sidebar_items() -> [SettingItem; 3] {
    [
        SettingItem {
            title: t::settings::appearance::sidebar::show_recent_instances,
            description: t::settings::appearance::sidebar::show_recent_instances_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.show_recent_instances,
                |cfg, val| cfg.show_recent_instances = val,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::sidebar::show_sidebar_icons,
            description: t::settings::appearance::sidebar::show_sidebar_icons_desc,
            widget: SettingItemWidget::Switch(|cfg| cfg.show_sidebar_icons, |cfg, val| cfg.show_sidebar_icons = val),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::sidebar::show_settings_sidebar_icons,
            description: t::settings::appearance::sidebar::show_settings_sidebar_icons_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.show_settings_sidebar_icons,
                |cfg, val| cfg.show_settings_sidebar_icons = val,
            ),
            ..Default::default()
        },
    ]
}

fn theme_options(cx: &App) -> Vec<NamedDropdownItem<SharedString>> {
    LauncherThemes::sorted_configs(cx)
        .into_iter()
        .map(|theme| NamedDropdownItem {
            name: DropdownName::Literal(theme.name.clone()),
            item: theme.name.clone(),
        })
        .collect()
}

fn create_theme_dropdown(window: &mut Window, cx: &mut App) -> SettingItemWidget {
    let initial = cx.theme().theme_name().clone();
    let dropdown = SearchableNamedDropdown::create_and_select(theme_options(cx), initial, window, cx);
    let revision = Cell::new(LauncherThemes::revision(cx));

    cx.subscribe(&dropdown, |_, event: &SelectEvent<_>, cx| {
        let SelectEvent::Confirm(Some(theme_name)) = event else {
            return;
        };
        InterfaceConfig::get_mut(cx).set_active_theme(theme_name.clone());
        InterfaceConfig::apply_theme(cx, true);
    })
    .detach();

    SettingItemWidget::Any(Rc::new(move |window, cx| {
        let current_revision = LauncherThemes::revision(cx);
        let selected = cx.theme().theme_name().clone();
        if revision.replace(current_revision) != current_revision {
            let options = SearchableNamedDropdown::new(theme_options(cx));
            dropdown.update(cx, |state, cx| {
                state.set_items(options, window, cx);
                state.set_selected_value(&selected, window, cx);
            });
        } else if dropdown.read(cx).selected_value() != Some(&selected) {
            dropdown.update(cx, |state, cx| state.set_selected_value(&selected, window, cx));
        }
        Select::new(&dropdown).menu_width(px(220.0)).into_any_element()
    }))
}

fn create_live_game_output_dropdown(window: &mut Window, cx: &mut App) -> SettingItemWidget {
    let options = vec![
        NamedDropdownItem {
            name: DropdownName::translated(
                t::settings::general::general::live_game_output_display::tab_on_instance_page,
            ),
            item: LiveGameOutputDisplay::TabOnInstancePage,
        },
        NamedDropdownItem {
            name: DropdownName::translated(t::settings::general::general::live_game_output_display::separate_window),
            item: LiveGameOutputDisplay::SeparateWindow,
        },
        NamedDropdownItem {
            name: DropdownName::translated(t::settings::general::general::live_game_output_display::hidden),
            item: LiveGameOutputDisplay::Hidden,
        },
    ];

    let initial = InterfaceConfig::get(cx).live_game_output_display;
    let dropdown = NamedDropdown::create_and_select(options, initial, window, cx);

    cx.subscribe(&dropdown, |_, event: &SelectEvent<_>, cx| {
        let SelectEvent::Confirm(Some(value)) = event else {
            return;
        };
        InterfaceConfig::get_mut(cx).live_game_output_display = *value;
        cx.refresh_windows();
    })
    .detach();

    SettingItemWidget::Any(Rc::new(move |_, _| Select::new(&dropdown).menu_width(px(200.0)).into_any_element()))
}

fn create_font_dropdown(window: &mut Window, cx: &mut App) -> SettingItemWidget {
    let fonts = cx
        .text_system()
        .all_font_names()
        .iter()
        .filter(|name| !name.starts_with('.'))
        .map(|font_name| {
            let font_name = SharedString::from(font_name);
            NamedDropdownItem {
                name: font_name.clone().into(),
                item: font_name,
            }
        })
        .collect();

    let initial = cx.theme().font_family.clone();
    let dropdown = SearchableNamedDropdown::create_and_select(fonts, initial, window, cx);

    cx.subscribe(&dropdown, |_, event: &SelectEvent<_>, cx| {
        let SelectEvent::Confirm(Some(font_family)) = event else {
            return;
        };

        InterfaceConfig::get_mut(cx).set_font_family(font_family.clone());
        InterfaceConfig::apply_theme(cx, true);
    })
    .detach();

    SettingItemWidget::Any(Rc::new(move |_, _| Select::new(&dropdown).menu_width(px(200.0)).into_any_element()))
}

/// A slider for one of the numbers in the config, in percent. It's greyed out unless it's `enabled`.
fn create_percent_slider(
    range: RangeInclusive<i32>,
    get: fn(&InterfaceConfig) -> i32,
    set: fn(&mut InterfaceConfig, i32),
    enabled: fn(&InterfaceConfig) -> bool,
    cx: &mut App,
) -> SettingItemWidget {
    let (min, max) = (*range.start(), *range.end());
    let start = get(InterfaceConfig::get(cx)).clamp(min, max);
    let state = cx.new(|_| SliderState::new().min(min as f32).max(max as f32).step(1.0).default_value(start as f32));

    cx.subscribe(&state, move |_, event: &SliderEvent, cx| {
        let SliderEvent::Change(changed) = event else {
            return;
        };
        let changed = changed.start().round() as i32;
        if get(InterfaceConfig::get(cx)) != changed {
            set(InterfaceConfig::get_mut(cx), changed);
            cx.refresh_windows();
        }
    })
    .detach();

    SettingItemWidget::Any(Rc::new(move |_, cx| {
        let enabled = enabled(InterfaceConfig::get(cx));
        let shown = state.read(cx).value().start().round();
        h_flex()
            .gap_2()
            .when(!enabled, |this| this.opacity(0.33))
            // The thumb is centred on the end of the bar, so it needs room beside it
            .child(div().w(px(144.0)).px_2().child(Slider::new(&state).disabled(!enabled)))
            .child(
                div()
                    .w_10()
                    .text_right()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{shown}%")),
            )
            .into_any_element()
    }))
}

fn create_quality_slider(cx: &mut App) -> SettingItemWidget {
    let quality = InterfaceConfig::get(cx).background_quality;
    let state = cx.new(|_| SliderState::new().min(0.0).max(2.0).step(1.0).default_value(quality.index() as f32));

    cx.subscribe(&state, |_, event: &SliderEvent, cx| {
        let SliderEvent::Change(value) = event else {
            return;
        };
        let quality = EffectQuality::from_index(value.start().round().max(0.0) as usize);
        if InterfaceConfig::get(cx).background_quality != quality {
            InterfaceConfig::get_mut(cx).background_quality = quality;
            cx.refresh_windows();
        }
    })
    .detach();

    SettingItemWidget::Any(Rc::new(move |_, cx| {
        h_flex()
            .gap_2()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(t::settings::appearance::background::quality_low())
            // The thumb is centred on the end of the bar, so it needs room beside it
            .child(div().w(px(126.0)).px_2().child(Slider::new(&state)))
            .child(t::settings::appearance::background::quality_high())
            .into_any_element()
    }))
}

fn render_effect_picker(cx: &mut Context<SettingsRoot>) -> AnyElement {
    let selected = InterfaceConfig::get(cx).background_effect;
    let radius = cx.theme().radius_lg;
    let (border, selected_border) = (cx.theme().border, cx.theme().blue);

    h_flex()
        .w_full()
        .flex_wrap()
        .gap_3()
        .children(BackgroundEffect::iter().map(|effect| {
            let is_selected = effect == selected;
            let palette = EffectPalette::for_effect(effect, cx);
            div()
                .id(effect.name())
                .relative()
                .w(px(148.0))
                .h(px(96.0))
                .overflow_hidden()
                .rounded(radius)
                .border_2()
                .border_color(if is_selected { selected_border } else { border })
                .cursor_pointer()
                .child(
                    background_effect::effect_canvas(effect, effect.preview_time(), EffectQuality::Low, palette, true)
                        .absolute()
                        .size_full(),
                )
                .child(div().absolute().size_full().bg(gpui::black().opacity(0.25)))
                .child(
                    v_flex()
                        .absolute()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap_1p5()
                        .text_color(gpui::white())
                        .child(Icon::default().path(effect.icon()).size_6())
                        .child(div().px_1().text_xs().text_center().child(effect.name().to_uppercase())),
                )
                .when(is_selected, |this| {
                    this.child(
                        div()
                            .absolute()
                            .top_1()
                            .right_1()
                            .p_0p5()
                            .rounded_full()
                            .bg(selected_border)
                            .text_color(gpui::white())
                            .child(Icon::new(PandoraIcon::Check).small()),
                    )
                })
                .on_click(move |_, _, cx| {
                    InterfaceConfig::get_mut(cx).background_effect = effect;
                    cx.refresh_windows();
                })
        }))
        .into_any_element()
}

fn render_effect_color(window: &mut Window, cx: &mut Context<SettingsRoot>) -> AnyElement {
    use t::settings::appearance::background;

    let config = InterfaceConfig::get(cx);
    let effect = config.background_effect;
    if !effect.moves() {
        return div()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(background::no_effect_color())
            .into_any_element();
    }

    let has_override = config.background_effect_colors.contains_key(&effect);
    let color = LauncherThemes::effect_color(effect, cx);
    let mut initialized = false;
    let state = window.use_keyed_state(("effect-color", effect as usize), cx, |window, cx| {
        initialized = true;
        ColorPickerState::new(window, cx).default_value(color)
    });

    if initialized {
        cx.subscribe(&state, move |_, _, event: &ColorPickerEvent, cx| {
            if let ColorPickerEvent::Change(Some(color)) = event {
                InterfaceConfig::get_mut(cx).background_effect_colors.insert(effect, *color);
                cx.refresh_windows();
            }
        })
        .detach();
    } else if !state.read(cx).is_open() && state.read(cx).value() != Some(color) {
        state.update(cx, |state, cx| state.set_value(color, window, cx));
    }

    h_flex()
        .gap_2()
        .child(ColorPicker::new(&state).small().anchor(Anchor::TopRight))
        .child(
            Button::new("reset-effect-color")
                .small()
                .label(background::use_theme_color())
                .disabled(!has_override)
                .on_click(move |_, _, cx| {
                    state.update(cx, |state, cx| state.set_open(false, cx));
                    InterfaceConfig::get_mut(cx).background_effect_colors.remove(&effect);
                    cx.refresh_windows();
                }),
        )
        .into_any_element()
}

fn render_custom_background(cx: &mut Context<SettingsRoot>) -> AnyElement {
    let config = InterfaceConfig::get(cx);
    let current = config.custom_background.clone();
    let overridden = config.quickplay_launcher_background().is_some();
    let file_name = current
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| SharedString::from(name.to_string_lossy().into_owned()));

    h_flex()
        .gap_2()
        .when_some(file_name, |this, name| {
            this.child(div().text_sm().max_w(px(140.0)).truncate().child(name)).child(
                Button::new("remove-background")
                    .label(t::settings::appearance::background::remove())
                    .disabled(overridden)
                    .on_click(|_, _, cx| {
                        InterfaceConfig::get_mut(cx).custom_background = None;
                        cx.refresh_windows();
                    }),
            )
        })
        .child(
            Button::new("select-background")
                .info()
                .icon(PandoraIcon::Image)
                .label(t::settings::appearance::background::select_file())
                .disabled(overridden)
                .on_click(|_, window, cx| {
                    select_background(
                        t::settings::appearance::background::select_prompt(),
                        is_supported_image,
                        None,
                        |path, cx| InterfaceConfig::get_mut(cx).custom_background = Some(path.into()),
                        window,
                        cx,
                    );
                }),
        )
        .into_any_element()
}

/// Asks for a file and has `apply` set it as a background, if it's a video that can be played or an
/// image `accepts_image` agrees to. With a folder to `keep_in`, it's the copy in there that's set.
fn select_background(
    prompt: &'static str,
    accepts_image: fn(&Path) -> bool,
    keep_in: Option<Arc<Path>>,
    apply: fn(PathBuf, &mut App),
    window: &mut Window,
    cx: &mut App,
) {
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(prompt.into()),
    });

    window
        .spawn(cx, async move |cx| {
            let path = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Err(error)) => {
                    _ = cx.update(|window, cx| {
                        window.push_notification(Notification::error(error.to_string()).autohide(false), cx);
                    });
                    None
                },
                _ => None,
            };
            let Some(path) = path else {
                return;
            };

            let mut is_shrunk = false;
            let problem: Option<SharedString> = if backgrounds::is_video(&path) {
                let path = path.clone();
                match cx.background_executor().spawn(async move { video::check(&path) }).await {
                    Ok(playable) => {
                        is_shrunk = playable.is_shrunk;
                        None
                    },
                    Err(error) => {
                        log::warn!("Can't use this video as a background: {error:#}");
                        Some(match error.downcast_ref::<video::OtherCodec>() {
                            Some(codec) => t::settings::appearance::background::unsupported_codec(codec.0).into(),
                            None => t::settings::appearance::background::unsupported_video().into(),
                        })
                    },
                }
            } else {
                (!accepts_image(&path)).then(|| t::settings::appearance::background::unsupported().into())
            };
            let path = match keep_in {
                Some(folder) if problem.is_none() => {
                    cx.background_executor().spawn(async move { backgrounds::keep(path, &folder) }).await
                },
                _ => path,
            };
            _ = cx.update(|window, cx| match problem {
                Some(problem) => window.push_notification(Notification::error(problem), cx),
                None => {
                    apply(path, cx);
                    cx.refresh_windows();
                    if is_shrunk {
                        let message = t::settings::appearance::background::large_video();
                        window.push_notification(Notification::warning(message).autohide(false), cx);
                    }
                },
            });
        })
        .detach();
}

/// Whether the background can be drawn from this file, going by its extension.
fn is_supported_image(path: &Path) -> bool {
    backgrounds::extension(path)
        .is_some_and(|extension| ["png", "jpg", "jpeg", "gif", "webp", "bmp"].contains(&extension.as_str()))
}

#[cfg(test)]
mod tests {
    // Not a glob: gpui exports its own `test` macro, which would shadow the standard one
    use std::path::Path;

    use super::is_supported_image;

    #[test]
    fn images_are_accepted_whatever_their_case() {
        assert!(is_supported_image(Path::new("/tmp/sunset.PNG")));
        assert!(is_supported_image(Path::new("/tmp/loop.gif")));
        assert!(is_supported_image(Path::new("/tmp/photo.jpeg")));
        assert!(is_supported_image(Path::new("/tmp/loop.gif.arcade")));
    }

    #[test]
    fn other_files_are_not_images() {
        assert!(!is_supported_image(Path::new("/tmp/clip.mp4")));
        assert!(!is_supported_image(Path::new("/tmp/notes.txt")));
        assert!(!is_supported_image(Path::new("/tmp/no_extension")));
    }
}
