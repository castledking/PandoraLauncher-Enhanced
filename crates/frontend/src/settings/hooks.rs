//! The commands run around every instance that has none of its own.

use std::{rc::Rc, sync::Arc};

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, StyledExt, WindowExt, h_flex,
    input::{Input, InputEvent, InputState},
    notification::Notification,
    v_flex,
};
use schema::backend_config::LaunchHooks;

use crate::settings::{SettingGroup, SettingItem, SettingItemWidget};

/// What a command can use, with what each stands for.
const VARIABLES: [(&str, fn() -> &'static str); 6] = [
    ("$INST_NAME", t::settings::hooks::variable_name),
    ("$INST_ID", t::settings::hooks::variable_id),
    ("$INST_DIR", t::settings::hooks::variable_dir),
    ("$INST_MC_DIR", t::settings::hooks::variable_mc_dir),
    ("$INST_JAVA", t::settings::hooks::variable_java),
    ("$INST_JAVA_ARGS", t::settings::hooks::variable_java_args),
];

pub(super) fn groups() -> Vec<SettingGroup> {
    vec![
        SettingGroup::new(
            None,
            [
                SettingItem {
                    title: t::settings::hooks::pre_launch,
                    description: t::settings::hooks::pre_launch_desc,
                    widget: command_input("pre-launch-hook", |hooks| &hooks.pre_launch, |hooks| &mut hooks.pre_launch),
                    ..Default::default()
                },
                SettingItem {
                    title: t::settings::hooks::wrapper,
                    description: t::settings::hooks::wrapper_desc,
                    widget: command_input("wrapper-hook", |hooks| &hooks.wrapper, |hooks| &mut hooks.wrapper),
                    ..Default::default()
                },
                SettingItem {
                    title: t::settings::hooks::post_exit,
                    description: t::settings::hooks::post_exit_desc,
                    widget: command_input("post-exit-hook", |hooks| &hooks.post_exit, |hooks| &mut hooks.post_exit),
                    ..Default::default()
                },
            ],
        ),
        SettingGroup::new(
            None,
            [SettingItem {
                title: t::settings::hooks::variables,
                description: t::settings::hooks::variables_desc,
                widget: SettingItemWidget::FullWidth(Rc::new(|_, cx| render_variables(cx))),
                ..Default::default()
            }],
        ),
    ]
}

fn command_input(
    id: &'static str,
    get: fn(&LaunchHooks) -> &Arc<str>,
    get_mut: fn(&mut LaunchHooks) -> &mut Arc<str>,
) -> SettingItemWidget {
    SettingItemWidget::BackendFullWidth(Rc::new(move |backend, window, cx| {
        let saved = get(&backend.launch_hooks).clone();
        let mut created = false;
        let state = window.use_keyed_state(id, cx, |window, cx| {
            created = true;
            InputState::new(window, cx)
                .placeholder(t::settings::hooks::placeholder())
                .default_value(saved.to_string())
        });

        if created {
            // Saved as it's typed, so closing the settings can't lose it
            cx.subscribe(&state, move |root, state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let command = state.read(cx).value();
                    root.update_launch_hooks(cx, |hooks| *get_mut(hooks) = command.into());
                }
            })
            .detach();
        } else if *state.read(cx).value() != *saved && !state.focus_handle(cx).is_focused(window) {
            state.update(cx, |state, cx| state.set_value(saved.to_string(), window, cx));
        }

        Input::new(&state)
            .w_full()
            .font_family(cx.theme().mono_font_family.clone())
            .into_any_element()
    }))
}

fn render_variables(cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .w_full()
        .gap_1p5()
        .children(VARIABLES.map(|(variable, meaning)| {
            h_flex()
                .gap_3()
                .text_sm()
                .child(
                    h_flex().w(px(150.0)).flex_shrink_0().child(
                        h_flex()
                            .id(variable)
                            .px_1p5()
                            .py_0p5()
                            .rounded(cx.theme().radius)
                            .bg(cx.theme().muted)
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .font_medium()
                            .cursor_pointer()
                            .hover(|this| this.bg(cx.theme().accent))
                            .child(variable)
                            .on_click(move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(variable.to_string()));
                                window
                                    .push_notification(Notification::success(t::settings::hooks::copied(variable)), cx);
                            }),
                    ),
                )
                .child(div().flex_1().min_w_0().text_color(muted).child(meaning()))
        }))
        .into_any_element()
}
