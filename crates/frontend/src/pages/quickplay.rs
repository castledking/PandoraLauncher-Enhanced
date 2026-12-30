mod running;

use std::{f64::consts::TAU, path::Path, sync::Arc, time::Duration};

use bridge::{
    instance::InstanceStatus,
    message::{AccountCapesResult, AccountSkinResult, MessageToBackend},
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, StyledExt, h_flex, switch::Switch, tooltip::Tooltip, v_flex,
};
use schema::{
    game::GameId,
    minecraft_profile::{SkinState, SkinVariant},
};
use uuid::Uuid;

use crate::{
    component::{
        background_effect::{self, AnimationClock, EffectPalette, FrameTicker},
        background_media::{BackgroundSlot, background_media, launcher_background_again},
        glass::{instead_of_background, layers},
        hytale_model::{HytaleModel, HytaleModelState},
        player_model::{PlayerModel, PlayerModelState},
    },
    data_asset_loader::DataAssetLoader,
    entity::{
        DataEntities,
        account::{AccountExt, redact_username},
        horizon::{self, Connection},
        instance::InstanceEntry,
    },
    hytale_renderer::HytalePose,
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    pages::{page::Page, skins_page::DEFAULT_SKIN},
    png_render_cache, root,
    skin_renderer::IdlePose,
    themes::{LaunchButtonColors, LauncherThemes},
    ui::PageType,
    workspace::WorkspacePage,
};

use running::RunningGames;

/// The skin's resting angles. Dragging turns it, but only around its vertical axis.
const DEFAULT_YAW: f64 = 18.0;
const PITCH: f64 = 6.0;

/// Where a still background is frozen, picked so every effect has something on screen.
const STILL_BACKGROUND_TIME: f64 = 12.0;

/// How long to wait on an account's skin and cape before standing the default skin in for it.
const SKIN_TIMEOUT: Duration = Duration::from_secs(10);

/// Where the official launcher comes from, for when it can't be opened directly.
const HYTALE_DOWNLOAD_HELP: &str =
    "https://support.hytale.com/hc/en-us/articles/45305997507739-How-to-Download-and-Play-Hytale";
/// The official launcher's Flathub app.
const HYTALE_FLATPAK: &str = "com.hypixel.HytaleLauncher";

/// The home screen: the player's skin standing over the launcher's background, with the game
/// one click away. One page for every game, switched between below the launch button.
pub struct QuickplayPage {
    game: GameId,
    data: DataEntities,
    model: Entity<PlayerModelState>,
    /// Which account the shown skin belongs to; `None` before the first render has looked.
    skin_account: Option<Option<Uuid>>,
    /// Whether the model holds the skin it should show: the account's own, or the default skin
    /// when there's none to get. Until then nothing is drawn, so the default doesn't flash up
    /// before the real skin.
    skin_ready: bool,
    skin_request: Option<Task<()>>,
    skin_timeout: Option<Task<()>>,
    /// The active cape, until its image has loaded and been put on the model.
    pending_cape: Option<Arc<str>>,
    hytale_model: Entity<HytaleModelState>,
    /// Which Hytale player the model was last asked for; `None` before it's been asked.
    hytale_wanted: Option<HytaleWanted>,
    /// Whether a Hytale player could be put together, once the first answer is in. Without any
    /// Hytale assets on this computer there's nothing to draw one from, and the emblem stands in.
    hytale_found: Option<bool>,
    hytale_request: Option<Task<()>>,
    background_clock: AnimationClock,
    skin_clock: AnimationClock,
    ticker: FrameTicker,
    last_drag_x: Option<Pixels>,
    running: Entity<RunningGames>,
    _activation_subscription: Subscription,
    _hytale_account_subscription: Subscription,
    _horizon_subscription: Subscription,
}

/// What decides which Hytale player Quickplay shows: who's signed in, how many times their skin
/// has changed, and whether skins are hidden.
#[derive(Clone, Copy, PartialEq, Eq)]
struct HytaleWanted {
    profile: Option<Uuid>,
    skin_revision: u64,
    hide_skins: bool,
}

impl QuickplayPage {
    pub fn new(game: GameId, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = PlayerModelState::new(cx, DEFAULT_SKIN.clone(), SkinVariant::Classic);
        model.update(cx, |model, _| {
            model.yaw = DEFAULT_YAW;
            model.pitch = PITCH;
            model.animation = 0.0;
        });

        let hytale_model = HytaleModelState::new(cx, DEFAULT_YAW, PITCH);

        // The animations stop while the launcher is in the background, so they need a nudge to
        // start again once it's back in front
        let _activation_subscription = cx.observe_window_activation(window, |page: &mut Self, window, cx| {
            if page.game == GameId::Horizon && window.is_window_active() {
                page.data.horizon.update(cx, |state, cx| state.refresh(cx));
            }
            cx.notify();
        });
        // Signing in or out of Hytale changes the player and the name over it
        let _hytale_account_subscription = cx.observe(&data.hytale_account, |_, _, cx| cx.notify());
        let _horizon_subscription = cx.observe(&data.horizon, |_, _, cx| cx.notify());
        if game == GameId::Horizon {
            data.horizon.update(cx, |state, cx| state.refresh(cx));
        }

        Self {
            game,
            data: data.clone(),
            model,
            skin_account: None,
            skin_ready: false,
            skin_request: None,
            skin_timeout: None,
            pending_cape: None,
            hytale_model,
            hytale_wanted: None,
            hytale_found: None,
            hytale_request: None,
            background_clock: AnimationClock::starting_at(STILL_BACKGROUND_TIME),
            skin_clock: AnimationClock::default(),
            ticker: FrameTicker::default(),
            last_drag_x: None,
            running: cx.new(|cx| RunningGames::new(data, cx)),
            _activation_subscription,
            _hytale_account_subscription,
            _horizon_subscription,
        }
    }

    /// Shows another game, keeping the background and the Minecraft skin as they are.
    pub fn set_game(&mut self, game: GameId, cx: &mut Context<Self>) {
        if self.game != game {
            self.game = game;
            self.last_drag_x = None;
            if game == GameId::Hytale {
                self.hytale_wanted = None;
                self.hytale_found = None;
            }
            if game == GameId::Horizon {
                self.data.horizon.update(cx, |state, cx| state.refresh(cx));
            }
            cx.notify();
        }
    }

    /// Offline skins come directly from the account. Never look up a namesake online.
    fn sync_skin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hide_skins = InterfaceConfig::get(cx).hide_skins;
        let account = self.data.accounts.read(cx).selected_account.clone();
        let visible = account.filter(|_| !hide_skins);
        if let Some(account) = visible.as_ref().filter(|a| a.offline) {
            self.skin_account = None;
            self.skin_request = None;
            self.skin_timeout = None;
            self.pending_cape = None;
            self.skin_ready = true;
            let (skin, variant) = account
                .offline_skin
                .as_ref()
                .map(|s| (&s.png, s.variant))
                .unwrap_or((&DEFAULT_SKIN, SkinVariant::Classic));
            let model = self.model.read(cx);
            if model.skin != *skin || model.variant != variant || model.cape.is_some() {
                self.model.update(cx, |model, cx| {
                    model.skin = skin.clone();
                    model.variant = variant;
                    model.cape = None;
                    cx.notify();
                });
            }
            return;
        }
        let wanted = visible.map(|account| account.uuid);

        if self.skin_account != Some(wanted) {
            self.skin_account = Some(wanted);
            self.pending_cape = None;
            match wanted {
                Some(uuid) => {
                    self.skin_ready = false;
                    self.request_skin(uuid, cx);
                },
                None => {
                    self.skin_request = None;
                    self.skin_timeout = None;
                    self.show_default_skin(cx);
                },
            }
        }

        if let Some(url) = self.pending_cape.clone() {
            let uri: SharedUri = SharedString::new(url).into();
            // Nothing yet means it's still downloading; an empty result means it couldn't be
            // fetched, and the skin goes without
            if let Some(cape) = window.use_asset::<DataAssetLoader>(&Resource::Uri(uri), cx) {
                self.pending_cape = None;
                if let Some(cape) = cape {
                    self.model.update(cx, |model, cx| {
                        model.cape = Some(cape);
                        cx.notify();
                    });
                }
            }
        }
    }

    fn show_default_skin(&mut self, cx: &mut Context<Self>) {
        self.skin_ready = true;
        self.model.update(cx, |model, cx| {
            model.skin = DEFAULT_SKIN.clone();
            model.variant = SkinVariant::Classic;
            model.cape = None;
            cx.notify();
        });
    }

    /// Asks for the Hytale player to show whenever who that is changes: the signed-in player's,
    /// or the default player when nobody is signed in or skins are hidden. The player shown
    /// stays only for a refresh of the same player with the same privacy settings.
    fn sync_hytale_character(&mut self, cx: &mut Context<Self>) {
        let state = &self.data.hytale_account.read(cx).state;
        let wanted = HytaleWanted {
            profile: state.profile.as_ref().map(|profile| profile.uuid),
            skin_revision: state.skin_revision,
            hide_skins: InterfaceConfig::get(cx).hide_skins,
        };
        if self.hytale_wanted == Some(wanted) {
            return;
        }
        if self
            .hytale_wanted
            .is_some_and(|old| old.profile != wanted.profile || old.hide_skins != wanted.hide_skins)
        {
            self.hytale_found = None;
            self.hytale_model.update(cx, |model, _| model.character = None);
        }
        self.hytale_wanted = Some(wanted);

        let (send, recv) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetHytaleCharacter {
            default: wanted.profile.is_none() || wanted.hide_skins,
            channel: send,
        });
        self.hytale_request = Some(cx.spawn(async move |page, cx| {
            let character = recv.await.ok().flatten();
            _ = page.update(cx, |page, cx| {
                if page.hytale_wanted != Some(wanted) {
                    return;
                }
                page.hytale_found = Some(character.is_some());
                if let Some(character) = character {
                    page.hytale_model.update(cx, |model, cx| {
                        model.character = Some(character);
                        cx.notify();
                    });
                }
                page.hytale_request = None;
                cx.notify();
            });
        }));
    }

    /// The area the player stands in, which turns it when dragged sideways.
    fn skin_area(
        &self,
        id: &'static str,
        height: f32,
        model: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        v_flex()
            .id(id)
            .h(px(height))
            .items_center()
            .cursor_grab()
            .child(model)
            .on_drag(SkinDrag, |_, _, _, cx| cx.new(|_| SkinDrag))
            .on_drag_move(cx.listener(|page, event: &DragMoveEvent<SkinDrag>, window, cx| {
                if cx.active_drag_cursor_style() != Some(CursorStyle::ClosedHand) {
                    cx.set_active_drag_cursor_style(CursorStyle::ClosedHand, window);
                }
                let x = event.event.position.x;
                if let Some(last_x) = page.last_drag_x {
                    let delta = (x - last_x).as_f32() as f64 * 0.5;
                    match page.game {
                        GameId::Hytale => page.hytale_model.update(cx, |model, cx| {
                            model.yaw = wrap_degrees(model.yaw + delta);
                            cx.notify();
                        }),
                        _ => page.model.update(cx, |model, cx| {
                            model.yaw = wrap_degrees(model.yaw + delta);
                            cx.notify();
                        }),
                    }
                }
                page.last_drag_x = Some(x);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|page, _: &MouseUpEvent, _, _| page.last_drag_x = None))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|page, _: &MouseUpEvent, _, _| page.last_drag_x = None))
            .on_drop(cx.listener(|page, _: &SkinDrag, _, _| page.last_drag_x = None))
    }

    /// Whether the skin can be drawn: it's the one meant to be shown, its cape has arrived if it
    /// has one, and the model has finished rendering them.
    fn skin_visible(&self, cx: &App) -> bool {
        self.skin_ready && self.pending_cape.is_none() && self.model.read(cx).shows_current_skin()
    }

    fn request_skin(&mut self, uuid: Uuid, cx: &mut Context<Self>) {
        let (send_skin, recv_skin) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetAccountSkin {
            account: uuid,
            result: send_skin,
        });
        let (send_capes, recv_capes) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetAccountCapes {
            account: uuid,
            result: send_capes,
        });

        self.skin_request = Some(cx.spawn(async move |page, cx| {
            let skin = recv_skin.await;
            let capes = recv_capes.await;
            _ = page.update(cx, |page, cx| {
                // The account may have been switched while this was loading
                if page.skin_account != Some(Some(uuid)) {
                    return;
                }
                match skin {
                    Ok(AccountSkinResult::Success {
                        skin: Some(skin),
                        variant,
                    }) => {
                        page.skin_ready = true;
                        page.model.update(cx, |model, cx| {
                            model.skin = skin;
                            model.variant = variant;
                            model.cape = None;
                            cx.notify();
                        });
                    },
                    // No skin set on the account, or it couldn't be fetched
                    _ => page.show_default_skin(cx),
                }
                page.pending_cape = match capes {
                    Ok(AccountCapesResult::Success { capes }) => {
                        capes.iter().find(|cape| cape.state == SkinState::Active).map(|cape| cape.url.clone())
                    },
                    _ => None,
                };
                page.skin_request = None;
                cx.notify();
            });
        }));

        // A request that never answers would otherwise leave an empty space for good. If the real
        // skin does turn up later, it still replaces the stand-in
        self.skin_timeout = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(SKIN_TIMEOUT).await;
            _ = page.update(cx, |page, cx| {
                if page.skin_account != Some(Some(uuid)) {
                    return;
                }
                if !page.skin_ready {
                    page.show_default_skin(cx);
                }
                page.pending_cape = None;
                page.skin_timeout = None;
                cx.notify();
            });
        }));
    }

    /// The instance the launch button starts: whichever was played most recently.
    fn latest_instance(&self, cx: &App) -> Option<InstanceEntry> {
        let entries = self.data.instances.read(cx).entries.values().map(|entry| entry.read(cx));
        latest_of(entries.filter(|entry| entry.is_regular_instance())).cloned()
    }

    /// The official launcher's play button. Hytale's sign-in and client stay with the official
    /// launcher, so this opens it.
    fn render_hytale_button(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let LaunchButtonColors {
            background,
            hover,
            border,
        } = LaunchButtonColors::new(LauncherThemes::launch_button_color(cx), theme.background);

        let play = v_flex()
            .id("quickplay-hytale")
            .size_full()
            .items_center()
            .justify_center()
            .gap_0p5()
            .hover(move |style| style.bg(hover))
            .cursor_pointer()
            .child(div().text_2xl().font_bold().child(t::quickplay::launch().to_uppercase()))
            .child(
                div()
                    .text_sm()
                    .text_color(gpui::white().opacity(0.75))
                    .child(t::quickplay::official_launcher()),
            )
            .on_click(|_, _, cx| open_hytale_launcher(cx));

        h_flex()
            .w(px(400.0))
            .h(px(78.0))
            .overflow_hidden()
            .rounded(theme.radius_lg)
            .border_2()
            .border_color(border)
            .bg(background)
            .text_color(gpui::white())
            .shadow_lg()
            .child(play)
            .into_any_element()
    }

    /// Which game the page shows, under the launch button. Only there with more than one to show.
    fn render_game_switcher(&self, cx: &App) -> Option<AnyElement> {
        let config = InterfaceConfig::get(cx);
        let navigation = &config.workspace;
        let games = navigation.games().collect::<Vec<_>>();
        if games.len() < 2 {
            return None;
        }
        let show_skins = !config.hide_skins;
        let radius = cx.theme().radius_lg;
        let options = games.into_iter().map(|game| {
            let selected = game == self.game;
            let target = navigation.target(game, Some(WorkspacePage::Quickplay), true, show_skins);
            h_flex()
                .id(game.name())
                .gap_2()
                .px_4()
                .py_1p5()
                .rounded(radius)
                .text_sm()
                .when_else(
                    selected,
                    |this| this.bg(gpui::white().opacity(0.18)).text_color(gpui::white()),
                    |this| {
                        this.text_color(gpui::white().opacity(0.7))
                            .cursor_pointer()
                            .hover(|style| style.bg(gpui::white().opacity(0.08)).text_color(gpui::white()))
                    },
                )
                .child(crate::ui::game_icon_at(game, px(18.0)))
                .child(game.name())
                .when(!selected, |this| {
                    this.on_click(move |_, window, cx| root::switch_page(target.clone(), &[], window, cx))
                })
        });
        Some(
            h_flex()
                .id("quickplay-games")
                .gap_1()
                .p_1()
                .rounded(radius)
                .bg(gpui::black().opacity(0.35))
                .border_1()
                .border_color(gpui::white().opacity(0.12))
                .children(options)
                .into_any_element(),
        )
    }

    fn render_minecraft_button(&self, cx: &App) -> AnyElement {
        let instance = self.latest_instance(cx);
        let status = instance.as_ref().map(|instance| instance.status);
        let subtitle: SharedString = match &instance {
            Some(instance) => instance.title(),
            None => t::quickplay::no_instances().into(),
        };
        let data = self.data.clone();
        render_launch_button(status, subtitle, PageType::Instances, cx, move |window, cx| {
            let Some(instance) = &instance else {
                root::switch_page(PageType::Instances, &[], window, cx);
                return;
            };
            match instance.status {
                InstanceStatus::NotRunning => {
                    root::start_instance(instance.id, instance.name.clone(), None, &data, window, cx);
                },
                InstanceStatus::Running => {
                    data.backend_handle.send(MessageToBackend::KillInstance { id: instance.id });
                },
                InstanceStatus::Launching | InstanceStatus::Stopping => {},
            }
        })
    }

    /// The same button for Horizon's instances. Without its launcher it goes to where that's set up.
    fn render_horizon_button(&self, cx: &App) -> AnyElement {
        let instances = PageType::Horizon {
            page: WorkspacePage::Instances,
        };
        let state = self.data.horizon.read(cx);
        let instance = state.latest_instance().filter(|_| !matches!(state.connection, Connection::Missing(_)));
        let status = instance.map(|instance| state.status(&instance.id));
        let subtitle: SharedString = match (instance, &state.connection) {
            (Some(instance), _) => instance.name.clone().into(),
            (None, Connection::Checking) => t::horizon::checking().into(),
            (None, Connection::Missing(_)) => t::horizon::set_up().into(),
            (None, Connection::Ready) => t::quickplay::no_instances().into(),
        };
        let instance = instance.cloned();
        let data = self.data.clone();
        let button = instances.clone();
        render_launch_button(status, subtitle, instances, cx, move |window, cx| {
            let Some(instance) = &instance else {
                root::switch_page(button.clone(), &[], window, cx);
                return;
            };
            match data.horizon.read(cx).status(&instance.id) {
                InstanceStatus::NotRunning => horizon::play(&data, instance, window, cx),
                InstanceStatus::Running => data.horizon.update(cx, |state, cx| state.stop_game(&instance.id, cx)),
                InstanceStatus::Launching | InstanceStatus::Stopping => {},
            }
        })
    }
}

/// The big button, with the game's instances behind its arrow.
fn render_launch_button(
    status: Option<InstanceStatus>,
    subtitle: SharedString,
    instances: PageType,
    cx: &App,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let theme = cx.theme();
    let running = matches!(status, Some(InstanceStatus::Running));
    let busy = matches!(status, Some(InstanceStatus::Launching | InstanceStatus::Stopping));

    let tint = if running {
        theme.danger
    } else {
        LauncherThemes::launch_button_color(cx)
    };
    let LaunchButtonColors {
        background,
        hover,
        border,
    } = LaunchButtonColors::new(tint, theme.background);

    let label = match status {
        None | Some(InstanceStatus::NotRunning) => t::quickplay::launch(),
        Some(InstanceStatus::Launching) => t::quickplay::launching(),
        Some(InstanceStatus::Stopping) => t::quickplay::stopping(),
        Some(InstanceStatus::Running) => t::instance::kill(),
    };

    let launch = v_flex()
        .id("quickplay-launch")
        .flex_1()
        .h_full()
        .items_center()
        .justify_center()
        .gap_0p5()
        .when(!busy, |this| this.hover(move |style| style.bg(hover)).cursor_pointer())
        .child(div().text_2xl().font_bold().child(label.to_uppercase()))
        .child(
            div()
                .text_sm()
                .text_color(gpui::white().opacity(0.75))
                .max_w(px(300.0))
                .truncate()
                .child(subtitle),
        )
        .on_click(move |_, window, cx| on_click(window, cx));

    let open_instances = div()
        .id("quickplay-instances")
        .w(px(64.0))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(Icon::new(PandoraIcon::ChevronDown).size_6())
        .tooltip(|window, cx| Tooltip::new(t::quickplay::all_instances()).build(window, cx))
        .on_click(move |_, window, cx| root::switch_page(instances.clone(), &[], window, cx));

    h_flex()
        .w(px(400.0))
        .h(px(78.0))
        .overflow_hidden()
        .rounded(theme.radius_lg)
        .border_2()
        .border_color(border)
        .bg(background)
        .text_color(gpui::white())
        .shadow_lg()
        .child(launch)
        .child(div().w(px(2.0)).h_full().bg(border))
        .child(open_instances)
        .into_any_element()
}

impl Page for QuickplayPage {
    fn scrollable(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for QuickplayPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Horizon is played as the same Microsoft account
        if self.game != GameId::Hytale {
            self.sync_skin(window, cx);
        }

        let config = InterfaceConfig::get(cx);
        let effect = config.background_effect;
        let quality = config.background_quality;
        let show_skin = config.show_quickplay_skin;
        let skin_animation = config.skin_animation;
        let launcher_background = config
            .quickplay_launcher_background()
            // The same one may have been chosen for both, which is no reason to play it twice
            .or(config
                .custom_background
                .as_deref()
                .filter(|path| config.background_image.as_deref().map(Path::new) == Some(path)))
            .filter(|path| path.exists())
            .map(Path::to_path_buf);
        let custom_background = config
            .custom_background
            .clone()
            .filter(|path| launcher_background.is_none() && path.exists());
        let hide_usernames = config.hide_usernames;

        // Everything but the snow holds still while the launcher isn't the focused window
        let active = window.is_window_active();
        let animate_background = config.background_animated && effect.moves() && active;
        let animate_skin = show_skin && skin_animation && active;

        let background_time = self.background_clock.tick(animate_background);
        let skin_time = self.skin_clock.tick(animate_skin);
        let pose = if skin_animation {
            idle_pose(skin_time)
        } else {
            IdlePose::default()
        };
        self.model.update(cx, |model, _| model.pose = pose);
        // Hytale's player breathes with the game's own idle animation, and glances the same way
        let hytale_pose = if skin_animation {
            HytalePose {
                time: skin_time,
                head_pitch: pose.head_pitch,
                head_yaw: pose.head_yaw,
            }
        } else {
            HytalePose::default()
        };
        self.hytale_model.update(cx, |model, _| model.pose = hytale_pose);

        if animate_background || animate_skin {
            self.ticker.request(quality.fps(), cx);
        }

        let palette = EffectPalette::for_effect(effect, cx);
        let custom_background = background_media(BackgroundSlot::Quickplay, custom_background.as_deref(), cx)
            .or_else(|| launcher_background.map(|path| launcher_background_again(&path, cx)));
        let has_custom_background = custom_background.is_some();
        let solidity = InterfaceConfig::get(cx).background_solidity();
        let layer = || div().absolute().top_0().left_0().size_full();
        let background = layer()
            .child(instead_of_background())
            .when_some(custom_background, |this, media| {
                // Darkened so the nameplate and button stay readable on any picture
                let (picture, shade) = layers(0.7, solidity);
                this.child(layer().opacity(picture).child(media))
                    .child(layer().bg(gpui::black().opacity(shade)))
            })
            .child(
                layer().when(!has_custom_background, |this| this.opacity(solidity)).child(
                    background_effect::effect_canvas(effect, background_time, quality, palette, !has_custom_background)
                        .absolute()
                        .size_full(),
                ),
            );

        // The name floats over the head as part of the model, so it turns as the skin is dragged
        let nameplate = self
            .data
            .accounts
            .read(cx)
            .selected_account
            .as_ref()
            .map(|account| account.username(hide_usernames));
        self.model.update(cx, |model, _| {
            if model.nameplate != nameplate {
                model.nameplate = nameplate;
            }
        });

        let hytale_nameplate = self
            .data
            .hytale_account
            .read(cx)
            .state
            .profile
            .as_ref()
            .map(|profile| redact_username(&profile.username, hide_usernames));
        self.hytale_model.update(cx, |model, _| {
            if model.nameplate != hytale_nameplate {
                model.nameplate = hytale_nameplate;
            }
        });

        let model_height = (window.viewport_size().height.as_f32() * 0.58).clamp(240.0, 640.0);
        // Where the feet end up, given the model is lowered to make room for the nameplate. The
        // Hytale player's feet are framed to land in the same place, so the button doesn't move
        // when switching game
        let launch_overlap = model_height * 0.04 + 105.0;

        let (model, launch_button) = match self.game {
            GameId::Hytale => {
                self.sync_hytale_character(cx);
                let model = match self.hytale_found {
                    Some(true) => {
                        let visible = self.hytale_model.read(cx).shows_current_character();
                        let model = HytaleModel::new(&self.hytale_model).hidden(!visible);
                        self.skin_area("quickplay-hytale-player", model_height, model, cx).into_any_element()
                    },
                    // No Hytale assets on this computer to draw a player from
                    Some(false) => v_flex()
                        .h(px(model_height))
                        .items_center()
                        .justify_center()
                        .child(png_render_cache::embedded_image("images/hytale-icon.png").size(px(model_height * 0.42)))
                        .into_any_element(),
                    None => div().h(px(model_height)).into_any_element(),
                };
                (model, self.render_hytale_button(cx))
            },
            _ => {
                let skin_visible = self.skin_visible(cx);
                // Hiding part of the body is for looking at a skin, not for the player who's off to play
                let mut hidden_parts = InterfaceConfig::get(cx).disabled_layers.clone();
                hidden_parts.retain(|part| !part.is_base());
                let model = PlayerModel::new(&self.model).zoom(0.88).hidden_parts(hidden_parts).hidden(!skin_visible);
                let button = match self.game {
                    GameId::Horizon => self.render_horizon_button(cx),
                    _ => self.render_minecraft_button(cx),
                };
                (self.skin_area("quickplay-skin", model_height, model, cx).into_any_element(), button)
            },
        };
        // The space it stood in stays, so the button doesn't move when the skin is hidden
        let model = if show_skin {
            model
        } else {
            div().h(px(model_height)).into_any_element()
        };
        let game_switcher = self.render_game_switcher(cx);

        let toggle = |label: &'static str, switch: Switch| {
            h_flex()
                .justify_between()
                .gap_2()
                .px_2()
                .py_1()
                .rounded(cx.theme().radius)
                .bg(gpui::black().opacity(0.3))
                .text_sm()
                .text_color(gpui::white().opacity(0.9))
                .child(label)
                .child(switch)
        };
        let skin_toggles = v_flex()
            .ml_auto()
            .gap_1p5()
            .child(toggle(
                t::quickplay::skin_animation(),
                Switch::new("quickplay-skin-animation")
                    .checked(skin_animation)
                    .disabled(!show_skin)
                    .on_click(|value, _, cx| {
                        InterfaceConfig::get_mut(cx).skin_animation = *value;
                        cx.refresh_windows();
                    }),
            ))
            .child(toggle(
                t::quickplay::show_skin(),
                Switch::new("quickplay-show-skin").checked(show_skin).on_click(|value, _, cx| {
                    InterfaceConfig::get_mut(cx).show_quickplay_skin = *value;
                    cx.refresh_windows();
                }),
            ));

        div()
            .id("quickplay")
            .relative()
            .size_full()
            .overflow_hidden()
            .child(background)
            .child(
                v_flex()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .child(model)
                    // The button stands in front of the skin's legs, leaving the feet showing
                    .child(div().mt(px(-launch_overlap)).child(launch_button))
                    .when_some(game_switcher, |this, switcher| this.child(div().mt_4().child(switcher))),
            )
            // In opposite corners, or below each other where the page is too narrow for both
            .child(
                h_flex()
                    .absolute()
                    .top_3()
                    .left_3()
                    .right_3()
                    .flex_wrap()
                    .items_start()
                    .gap_2()
                    .child(self.running.clone())
                    .child(skin_toggles),
            )
    }
}

/// Opens the official Hytale launcher where Pandora knows how: the Flathub app, from outside a
/// sandbox. Anywhere else, the official page on getting it.
pub fn open_hytale_launcher(cx: &mut App) {
    if let Some(mut command) = hytale_launcher_command() {
        match command.spawn() {
            Ok(mut child) => {
                // Reaped once it exits, so it doesn't linger as a zombie
                std::thread::spawn(move || _ = child.wait());
                return;
            },
            Err(error) => log::warn!("Couldn't open the official Hytale launcher: {error}"),
        }
    }
    cx.open_url(HYTALE_DOWNLOAD_HELP);
}

pub fn hytale_launcher_installed() -> bool {
    hytale_launcher_command().is_some()
}

fn hytale_launcher_command() -> Option<std::process::Command> {
    // Inside Pandora's own Flatpak there's no way out to the host's flatpak
    if !cfg!(target_os = "linux") || bridge::launcher::flatpak_id().is_some() {
        return None;
    }
    // User installs go under $XDG_DATA_HOME, system ones under /var/lib
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".local/share")));
    let installs = [
        data_home.map(|data| data.join("flatpak/app").join(HYTALE_FLATPAK)),
        Some(std::path::Path::new("/var/lib/flatpak/app").join(HYTALE_FLATPAK)),
    ];
    if !installs.into_iter().flatten().any(|path| path.is_dir()) {
        return None;
    }
    let mut command = std::process::Command::new("flatpak");
    command
        .args(["run", HYTALE_FLATPAK])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    Some(command)
}

/// The most recently played of `entries`, which come most recently launched or added first.
///
/// One that's running or starting wins, having just been launched. Otherwise it's the one played
/// last; entry order alone would favour instances that were only just created, such as the
/// presets set up on first start. Nothing played at all falls back to the first entry.
fn latest_of<'a>(entries: impl Iterator<Item = &'a InstanceEntry>) -> Option<&'a InstanceEntry> {
    most_recent(entries, |entry| {
        (entry.status != InstanceStatus::NotRunning, entry.playtime.last_played_unix_ms)
    })
}

/// The item with the greatest `(active, last played)`, ties going to the earliest.
fn most_recent<T>(items: impl Iterator<Item = T>, recency: impl Fn(&T) -> (bool, Option<i64>)) -> Option<T> {
    items
        .enumerate()
        .max_by_key(|(position, item)| (recency(item), std::cmp::Reverse(*position)))
        .map(|(_, item)| item)
}

/// What dragging the skin around carries; there is nothing to drop.
#[derive(Clone, Copy)]
struct SkinDrag;

impl Render for SkinDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

fn wrap_degrees(degrees: f64) -> f64 {
    (degrees + 180.0).rem_euclid(360.0) - 180.0
}

/// How long the head takes to settle on where it's looking next, out of each glance.
const GLANCE_SECONDS: f64 = 4.0;
const GLANCE_TURN_SECONDS: f64 = 0.9;

/// The skin's idle animation at `time` seconds: breathing, arms swaying the way they do in game,
/// and every few seconds a glance somewhere else, often up.
pub fn idle_pose(time: f64) -> IdlePose {
    let glance = (time / GLANCE_SECONDS).floor();
    let into_glance = time - glance * GLANCE_SECONDS;
    let turn = smoothstep((into_glance / GLANCE_TURN_SECONDS).min(1.0));
    let (from_pitch, from_yaw) = glance_target(glance as i64 - 1);
    let (to_pitch, to_yaw) = glance_target(glance as i64);

    IdlePose {
        head_pitch: from_pitch + (to_pitch - from_pitch) * turn,
        head_yaw: from_yaw + (to_yaw - from_yaw) * turn,
        arm_roll: 3.5 + 3.0 * (time * 1.8).cos(),
        arm_swing: 4.0 * (time * 1.34).sin(),
        breath: 0.35 * (0.5 - 0.5 * (time * TAU / 3.6).cos()),
    }
}

/// Where the head looks during a glance, as pitch and yaw in degrees.
fn glance_target(glance: i64) -> (f64, f64) {
    if glance < 0 {
        return (0.0, 0.0);
    }
    let seed = glance as u32;
    let kind = background_effect::hash(seed, 1) as f64;
    let a = background_effect::hash(seed, 2) as f64;
    let b = background_effect::hash(seed, 3) as f64;
    if kind < 0.3 {
        (0.0, 0.0)
    } else if kind < 0.65 {
        // Looking up at the sky
        (14.0 + a * 14.0, (b - 0.5) * 16.0)
    } else {
        // Looking around
        let side = if b < 0.5 { -1.0 } else { 1.0 };
        (-3.0 + a * 10.0, side * (14.0 + b * 18.0))
    }
}

fn smoothstep(x: f64) -> f64 {
    x * x * (3.0 - 2.0 * x)
}

#[cfg(test)]
mod tests {
    // Not a glob: gpui exports its own `test` macro, which would shadow the standard one
    use super::{glance_target, idle_pose, most_recent, wrap_degrees};

    /// `(name, running, last played)`
    fn latest(items: &[(&'static str, bool, Option<i64>)]) -> Option<&'static str> {
        most_recent(items.iter(), |(_, running, played)| (*running, *played)).map(|(name, ..)| *name)
    }

    #[test]
    fn freshly_made_presets_dont_beat_what_was_played() {
        // The presets are created on first start, so they come first, but have never been played
        let items = [
            ("Vanilla", false, None),
            ("Performance", false, None),
            ("MyPack", false, Some(1_000)),
        ];
        assert_eq!(latest(&items), Some("MyPack"));
    }

    #[test]
    fn the_last_played_wins() {
        let items = [("Old", false, Some(1_000)), ("New", false, Some(5_000))];
        assert_eq!(latest(&items), Some("New"));
    }

    #[test]
    fn an_instance_being_launched_wins_before_its_play_time_is_recorded() {
        let items = [("Starting", true, Some(1_000)), ("Played", false, Some(5_000))];
        assert_eq!(latest(&items), Some("Starting"));
    }

    #[test]
    fn with_nothing_played_the_first_entry_wins() {
        let items = [("Vanilla", false, None), ("Performance", false, None)];
        assert_eq!(latest(&items), Some("Vanilla"));
        assert_eq!(latest(&[]), None);
    }

    #[test]
    fn the_pose_moves_smoothly() {
        let mut previous = idle_pose(0.0);
        let mut time = 0.0;
        while time < 60.0 {
            time += 1.0 / 60.0;
            let pose = idle_pose(time);
            assert!((pose.head_pitch - previous.head_pitch).abs() < 1.5, "head pitch jumped at {time}");
            assert!((pose.head_yaw - previous.head_yaw).abs() < 2.0, "head yaw jumped at {time}");
            assert!((pose.breath - previous.breath).abs() < 0.05, "breath jumped at {time}");
            previous = pose;
        }
    }

    #[test]
    fn the_head_looks_up_now_and_then() {
        let looks_up = (0..30).any(|glance| glance_target(glance).0 > 10.0);
        assert!(looks_up);
    }

    #[test]
    fn the_pose_stays_natural() {
        let mut time = 0.0;
        while time < 120.0 {
            let pose = idle_pose(time);
            assert!((-5.0..=30.0).contains(&pose.head_pitch), "{pose:?}");
            assert!(pose.head_yaw.abs() <= 32.0, "{pose:?}");
            assert!((0.0..=7.0).contains(&pose.arm_roll), "{pose:?}");
            assert!((0.0..=0.35).contains(&pose.breath), "{pose:?}");
            time += 0.1;
        }
    }

    #[test]
    fn yaw_wraps_into_a_half_turn_either_way() {
        assert_eq!(wrap_degrees(190.0), -170.0);
        assert_eq!(wrap_degrees(-190.0), 170.0);
        assert_eq!(wrap_degrees(45.0), 45.0);
    }
}
