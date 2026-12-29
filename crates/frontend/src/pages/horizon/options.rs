//! Per-instance launch options shared by Instances and Quickplay.
use bridge::horizon::{Instance, LaunchSettings, PlayOptions, Request, Response};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, WindowExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    v_flex,
};

use crate::{
    entity::{DataEntities, horizon},
    interface_config::InterfaceConfig,
};

pub(super) fn open(data: &DataEntities, instance: &Instance, window: &mut Window, cx: &mut App) {
    let request = Request::LaunchSettings {
        id: instance.id.clone(),
        home: instance.home.clone(),
    };
    let instance = instance.clone();
    let items = data.clone();
    horizon::change(data, request, t::horizon::change_error(), false, window, cx, move |answer, window, cx| {
        if let Response::LaunchSettings(previous) = answer {
            dialog(items, instance, previous, window, cx);
        }
    });
}

struct Options {
    data: DataEntities,
    instance: Instance,
    previous: LaunchSettings,
    args: Entity<InputState>,
    env: Entity<TextareaState>,
    sandbox: bool,
}

fn dialog(data: DataEntities, instance: Instance, previous: LaunchSettings, window: &mut Window, cx: &mut App) {
    let saved = InterfaceConfig::get(cx)
        .workspace
        .horizon_play
        .get(&instance.home)
        .cloned()
        .unwrap_or_default();
    let page = cx.new(|cx| Options {
        data,
        instance,
        args: cx.new(|cx| InputState::new(window, cx).placeholder("--server-thread").default_value(saved.arguments)),
        env: cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 6)
                .placeholder("HORIZON_ACQUIRE_FENCE=0")
                .default_value(previous.environment.clone())
        }),
        sandbox: previous.sandbox || saved.sandbox,
        previous,
    });
    window.open_dialog(cx, move |dialog, _, _| dialog.title(t::horizon::launch_options()).child(page.clone()));
}

impl Options {
    fn save(&self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PlayOptions {
            arguments: self.args.read(cx).value().trim().to_owned(),
            sandbox: self.sandbox,
        };
        let home = self.instance.home.clone();
        let request = Request::SaveLaunchSettings {
            id: self.instance.id.clone(),
            home: home.clone(),
            previous: self.previous.clone(),
            environment: self.env.read(cx).value().to_string(),
            options: options.clone(),
        };
        let page = cx.weak_entity();
        horizon::change(
            &self.data,
            request,
            t::horizon::change_error(),
            false,
            window,
            cx,
            move |_, window, cx| {
                let saved = &mut InterfaceConfig::get_mut(cx).workspace.horizon_play;
                if options == PlayOptions::default() {
                    saved.remove(&home);
                } else {
                    saved.insert(home, options);
                }
                if page.upgrade().is_some() {
                    window.close_dialog(cx);
                }
            },
        );
    }
}

impl Render for Options {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let hint = |text: &'static str| div().text_sm().text_color(muted).child(text);
        v_flex()
            .gap_3()
            .text_sm()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(self.instance.name.clone()))
            .child(
                v_flex()
                    .gap_1()
                    .child(t::horizon::play_args())
                    .child(Input::new(&self.args))
                    .child(hint(t::horizon::play_args_hint())),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(t::horizon::play_env())
                    .child(Textarea::new(&self.env))
                    .child(hint(t::horizon::play_env_hint())),
            )
            .when(cfg!(target_os = "linux"), |form| {
                let shared = self.instance.id == "horizon" || self.instance.kind == "default";
                let available = command::linux_sandbox_available();
                form.child(
                    v_flex()
                        .gap_1()
                        .child(
                            Checkbox::new("sandbox-game")
                                .label(t::horizon::play_sandbox())
                                .checked(self.sandbox)
                                .disabled(!self.sandbox && (shared || !available))
                                .on_click(cx.listener(|this, checked, _, cx| {
                                    this.sandbox = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(hint(if shared {
                            t::horizon::play_shared()
                        } else if !available {
                            t::horizon::play_unavailable()
                        } else {
                            t::horizon::play_sandbox_hint()
                        })),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        Button::new("cancel")
                            .flex_1()
                            .label(t::common::cancel())
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("save")
                            .flex_1()
                            .success()
                            .label(t::common::save())
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}
