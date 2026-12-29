use std::time::Instant;

use bridge::account::Account;
use gpui::{prelude::*, *};
use gpui_component::{
    Selectable, Sizable, ThemeStyled,
    button::Button,
    h_flex,
    popover::Popover,
    slider::{Slider, SliderEvent, SliderState},
    v_flex,
};
use schema::{minecraft_profile::SkinVariant, unique_bytes::UniqueBytes};

use crate::{
    cape,
    component::{
        layer_toggles::LayerToggles,
        player_model::{self, PlayerModel, PlayerModelState, scroll_zoom, zoom_from_percent},
    },
    entity::account::AccountExt,
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
};

/// How much smaller the player is drawn with a nameplate on, for both to fit.
const NAMEPLATE_ZOOM: f64 = 0.88;

/// Where a player is shown, which has its own zoom.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PlayerPage {
    Skins,
    Capes,
}

impl PlayerPage {
    fn zoom_percent(self, cx: &App) -> i32 {
        let config = InterfaceConfig::get(cx);
        match self {
            Self::Skins => config.player_model_zoom,
            Self::Capes => config.cape_model_zoom,
        }
    }

    fn set_zoom_percent(self, percent: i32, cx: &mut App) {
        let config = InterfaceConfig::get_mut(cx);
        match self {
            Self::Skins => config.player_model_zoom = percent,
            Self::Capes => config.cape_model_zoom = percent,
        }
    }

    fn layer_toggles(self, model: &Entity<PlayerModelState>, cx: &App) -> LayerToggles {
        let toggles = LayerToggles::new(InterfaceConfig::get(cx).disabled_layers.clone(), |hidden, _, cx| {
            InterfaceConfig::get_mut(cx).disabled_layers = hidden;
            cx.refresh_windows();
        });
        match self {
            Self::Skins => {
                let from_pandora = model.read(cx).cape.as_ref().is_some_and(|cape| cape::is_from_pandora(cape));
                toggles.cape(from_pandora)
            },
            Self::Capes => toggles,
        }
    }
}

pub struct PlayerModelWidget {
    page: PlayerPage,
    player_model_state: Entity<PlayerModelState>,
    yaw_slider_state: Entity<SliderState>,
    pitch_slider_state: Entity<SliderState>,
    animation_slider_state: Entity<SliderState>,
    /// The yaw, pitch and animation that the sliders are at.
    sliders_at: (f64, f64, f64),
    animating_yaw: bool,
    animating_pitch_positive: bool,
    animating_pitch: bool,
    animating_animation: bool,
    variant: SkinVariant,
    last_drag: Option<Point<Pixels>>,
    last_render: Instant,
    /// Where the model was right-clicked, while the menu that opens is up.
    layers_menu: Option<Point<Pixels>>,
    pub loading_skin: bool,
}

/// Asks for the shown skin to be opened in the skin editor.
pub struct OpenSkinEditor;

impl EventEmitter<OpenSkinEditor> for PlayerModelWidget {}

impl PlayerModelWidget {
    pub fn new(page: PlayerPage, cx: &mut Context<Self>, skin: UniqueBytes) -> Self {
        let yaw_slider_state =
            cx.new(|_| SliderState::new().min(-180.0).max(180.0).default_value(player_model::DEFAULT_YAW as f32));
        let pitch_slider_state =
            cx.new(|_| SliderState::new().min(-90.0).max(90.0).default_value(player_model::DEFAULT_PITCH as f32));
        let animation_slider_state = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(1.0)
                .step(1.0 / 800.0)
                .default_value(player_model::DEFAULT_ANIMATION as f32)
        });

        let variant = crate::skin_renderer::determine_skin_variant(&skin).unwrap_or(SkinVariant::Classic);

        cx.subscribe(&yaw_slider_state, Self::on_yaw_changed).detach();
        cx.subscribe(&pitch_slider_state, Self::on_pitch_changed).detach();
        cx.subscribe(&animation_slider_state, Self::on_animation_changed).detach();

        Self {
            page,
            player_model_state: PlayerModelState::new(cx, skin, variant),
            yaw_slider_state,
            pitch_slider_state,
            animation_slider_state,
            sliders_at: (player_model::DEFAULT_YAW, player_model::DEFAULT_PITCH, player_model::DEFAULT_ANIMATION),
            animating_yaw: false,
            animating_pitch_positive: true,
            animating_pitch: false,
            animating_animation: InterfaceConfig::get(cx).player_model_animate,
            variant,
            last_drag: None,
            last_render: Instant::now(),
            layers_menu: None,
            loading_skin: false,
        }
    }

    pub fn model(&self) -> &Entity<PlayerModelState> {
        &self.player_model_state
    }

    /// Puts the name of the account over the player, unless that's turned off.
    pub fn show_name_of(&mut self, account: Option<&Account>, cx: &mut App) {
        let config = InterfaceConfig::get(cx);
        let nameplate = account
            .filter(|_| config.skins_show_nameplate)
            .map(|account| SharedString::from(account.username(config.hide_usernames)));
        if self.player_model_state.read(cx).nameplate != nameplate {
            self.player_model_state.as_mut(cx).nameplate = nameplate;
        }
    }

    pub fn set_skin(&mut self, cx: &mut App, skin: UniqueBytes, variant: SkinVariant) {
        self.variant = variant;
        let mut state = self.player_model_state.as_mut(cx);
        state.skin = skin;
        state.variant = variant;
    }

    pub fn set_cape(&mut self, cx: &mut App, cape: Option<UniqueBytes>) {
        self.player_model_state.as_mut(cx).cape = cape;
    }

    pub fn set_variant(&mut self, cx: &mut App, variant: SkinVariant) {
        self.variant = variant;
        self.player_model_state.as_mut(cx).variant = variant;
    }

    pub fn get_variant(&self) -> SkinVariant {
        self.variant
    }

    fn on_yaw_changed(&mut self, _: Entity<SliderState>, event: &SliderEvent, cx: &mut Context<Self>) {
        let SliderEvent::Change(change) = event else {
            return;
        };
        self.animating_yaw = false;
        self.player_model_state.update(cx, |state, cx| {
            state.yaw = change.start() as f64;
            cx.notify();
        })
    }

    fn on_pitch_changed(&mut self, _: Entity<SliderState>, event: &SliderEvent, cx: &mut Context<Self>) {
        let SliderEvent::Change(change) = event else {
            return;
        };
        self.animating_pitch = false;
        self.player_model_state.update(cx, |state, cx| {
            state.pitch = change.start() as f64;
            cx.notify();
        })
    }

    fn on_animation_changed(&mut self, _: Entity<SliderState>, event: &SliderEvent, cx: &mut Context<Self>) {
        let SliderEvent::Change(change) = event else {
            return;
        };
        self.animating_animation = false;
        InterfaceConfig::get_mut(cx).player_model_animate = false;
        self.player_model_state.update(cx, |state, cx| {
            state.animation = change.start() as f64;
            cx.notify();
        })
    }

    fn update_animations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.animating_yaw && !self.animating_pitch && !self.animating_animation {
            return;
        }

        let now = Instant::now();
        let delta = now - self.last_render;
        self.player_model_state.update(cx, |state, _| {
            if self.animating_yaw {
                state.yaw = turned(state.yaw + delta.as_secs_f64() * 360.0 / 8.0);
            }
            if self.animating_pitch {
                if self.animating_pitch_positive {
                    state.pitch += delta.as_secs_f64() * 180.0 / 8.0;
                } else {
                    state.pitch -= delta.as_secs_f64() * 180.0 / 8.0;
                }
                if state.pitch > 90.0 {
                    state.pitch = 90.0;
                    self.animating_pitch_positive = false;
                }
                if state.pitch < -90.0 {
                    state.pitch = -90.0;
                    self.animating_pitch_positive = true;
                }
            }
            if self.animating_animation {
                state.animation += delta.as_secs_f64() / 8.0;
                state.animation %= 1.0;
            }
        });

        self.last_render = now;
        window.request_animation_frame();
    }

    /// Has the sliders follow the player, whatever turned them.
    fn move_sliders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.player_model_state.read(cx);
        let at = (model.yaw, model.pitch, model.animation);
        if std::mem::replace(&mut self.sliders_at, at) == at {
            return;
        }
        for (slider, value) in [
            (&self.yaw_slider_state, at.0),
            (&self.pitch_slider_state, at.1),
            (&self.animation_slider_state, at.2),
        ] {
            slider.update(cx, |slider, cx| slider.set_value(value as f32, window, cx));
        }
    }
}

#[derive(Clone, Copy)]
struct RotatingModel;

impl Render for RotatingModel {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

impl PlayerModelWidget {
    /// The player, who's turned by dragging them, and brought closer with the wheel than `zoom`.
    pub fn render_player(&mut self, zoom: f64, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        self.update_animations(window, cx);
        self.move_sliders(window, cx);

        let has_nameplate = self.player_model_state.read(cx).nameplate.is_some();
        let zoom = zoom * zoom_from_percent(self.page.zoom_percent(cx));
        let zoom = if has_nameplate { zoom * NAMEPLATE_ZOOM } else { zoom };
        let player = PlayerModel::new(&self.player_model_state).zoom(zoom);
        let player = match self.page {
            PlayerPage::Skins => player,
            // It's all about those here
            PlayerPage::Capes => {
                let mut hidden = InterfaceConfig::get(cx).disabled_layers.clone();
                hidden.retain(|part| !part.is_cape());
                player.fill().hidden_parts(hidden)
            },
        };

        v_flex()
            .items_center()
            .id("player_model_widget")
            .when_else(
                self.loading_skin,
                |view| {
                    view.child(
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(gpui_component::spinner::Spinner::new()),
                    )
                },
                |view| view.child(player),
            )
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, cx.listener(|widget, _, _, _| widget.last_drag = None))
            .on_drag(RotatingModel, |_, _, _, cx| cx.new(|_| RotatingModel))
            .on_drag_move(cx.listener(Self::drag))
            .on_scroll_wheel(cx.listener(|widget, event, _, cx| {
                widget.page.set_zoom_percent(scroll_zoom(widget.page.zoom_percent(cx), event), cx);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|widget, event: &MouseDownEvent, _, cx| {
                    widget.layers_menu = Some(event.position);
                    cx.notify();
                }),
            )
            .when_some(self.layers_menu, |this, position| {
                this.child(
                    deferred(
                        anchored().position(position).snap_to_window_with_margin(px(8.0)).child(
                            div()
                                .occlude()
                                .popover_style(cx)
                                .p_1()
                                .cursor_default()
                                .child(self.page.layer_toggles(&self.player_model_state, cx))
                                .on_mouse_down_out(cx.listener(|widget, _: &MouseDownEvent, _, cx| {
                                    widget.layers_menu = None;
                                    cx.notify();
                                })),
                        ),
                    )
                    .with_priority(1),
                )
            })
    }

    fn drag(&mut self, event: &DragMoveEvent<RotatingModel>, window: &mut Window, cx: &mut Context<Self>) {
        if cx.active_drag_cursor_style() != Some(CursorStyle::ClosedHand) {
            cx.set_active_drag_cursor_style(CursorStyle::ClosedHand, window);
        }
        let position = event.event.position;
        if let Some(last) = self.last_drag.replace(position) {
            self.player_model_state.update(cx, |state, cx| {
                state.yaw = turned(state.yaw + (position.x - last.x).to_f64() * 0.5);
                state.pitch = (state.pitch + (position.y - last.y).to_f64() * 0.5).clamp(-90.0, 90.0);
                cx.notify();
            });
        }
    }

    /// The buttons for what's drawn of the player and for the name over them.
    pub fn render_toggles(&self, cx: &App) -> [AnyElement; 2] {
        let show_nameplate = InterfaceConfig::get(cx).skins_show_nameplate;
        let layers = Popover::new("layers")
            .anchor(Anchor::BottomCenter)
            .p_1()
            .trigger(
                Button::new("toggle-layers")
                    .icon(PandoraIcon::Layers)
                    .tooltip(t::skins::player_model::overlay::toggle()),
            )
            .content({
                let (page, model) = (self.page, self.player_model_state.clone());
                move |_, _, cx| page.layer_toggles(&model, cx)
            });
        let nameplate = Button::new("toggle-nameplate")
            .icon(PandoraIcon::Nameplate)
            .selected(show_nameplate)
            .tooltip(if show_nameplate {
                t::skins::player_model::hide_nameplate()
            } else {
                t::skins::player_model::show_nameplate()
            })
            .on_click(|_, _, cx| {
                InterfaceConfig::get_mut(cx).skins_show_nameplate ^= true;
                cx.refresh_windows();
            });
        [layers.into_any_element(), nameplate.into_any_element()]
    }

    /// The sliders for how the player's turned and for the step they're at, which can all go by
    /// themselves too.
    pub fn render_sliders(&self, cx: &mut Context<Self>) -> Div {
        let (yaw, pitch) = {
            let model = self.player_model_state.read(cx);
            (model.yaw, model.pitch)
        };
        let slider =
            |id: &'static str,
             label: SharedString,
             state: &Entity<SliderState>,
             is_playing: bool,
             toggle: fn(&mut Self, &mut Context<Self>)| {
                v_flex()
                    .child(h_flex().w_full().justify_between().text_sm().child(label).child(
                        Button::new(id).compact().small().icon(PandoraIcon::pause_play(is_playing)).on_click(
                            cx.listener(move |widget, _, _, cx| {
                                toggle(widget, cx);
                                widget.last_render = Instant::now();
                                cx.notify();
                            }),
                        ),
                    ))
                    .child(Slider::new(state))
            };
        v_flex()
            .w_full()
            .child(slider(
                "play-yaw",
                t::skins::player_model::yaw(yaw as i32).into(),
                &self.yaw_slider_state,
                self.animating_yaw,
                |widget, _| widget.animating_yaw ^= true,
            ))
            .child(slider(
                "play-pitch",
                t::skins::player_model::pitch(pitch as i32).into(),
                &self.pitch_slider_state,
                self.animating_pitch,
                |widget, _| widget.animating_pitch ^= true,
            ))
            .child(slider(
                "play-anim",
                t::skins::player_model::animation().into(),
                &self.animation_slider_state,
                self.animating_animation,
                |widget, cx| {
                    widget.animating_animation ^= true;
                    InterfaceConfig::get_mut(cx).player_model_animate = widget.animating_animation;
                },
            ))
    }

    fn render_variant(
        &self,
        id: &'static str,
        label: &'static str,
        variant: SkinVariant,
        cx: &Context<Self>,
    ) -> Button {
        Button::new(id)
            .label(label)
            .flex_1()
            .selected(self.variant == variant)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_variant(cx, variant);
                cx.notify();
            }))
    }
}

/// The same angle between -180 and 180 degrees.
fn turned(yaw: f64) -> f64 {
    (yaw + 180.0).rem_euclid(360.0) - 180.0
}

impl Render for PlayerModelWidget {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = || h_flex().w_full().gap_2().pb_2();
        v_flex().h_full().child(self.render_player(1.0, window, cx).size_full()).child(
            v_flex()
                .p_4()
                .w_full()
                .child(
                    row()
                        .child(
                            Button::new("open-skin-editor")
                                .label(t::skins::open_editor())
                                .icon(PandoraIcon::Brush)
                                .flex_1()
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenSkinEditor))),
                        )
                        .children(self.render_toggles(cx)),
                )
                .child(
                    row()
                        .child(self.render_variant(
                            "classic",
                            t::skins::player_model::classic(),
                            SkinVariant::Classic,
                            cx,
                        ))
                        .child(self.render_variant("slim", t::skins::player_model::slim(), SkinVariant::Slim, cx)),
                )
                .child(self.render_sliders(cx)),
        )
    }
}
