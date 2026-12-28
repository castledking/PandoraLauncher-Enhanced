//! What's being played, in Quickplay's corner: how many games are running, and behind that which
//! ones, each with a button to close it.
use std::{rc::Rc, time::Duration};

use bridge::{
    instance::{InstanceID, InstanceStatus},
    message::MessageToBackend,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonCustomVariant, ButtonVariants as _},
    h_flex,
    notification::NotificationType,
    popover::Popover,
};
use gpui_component::{WindowExt as _, scroll::ScrollableElement as _, v_flex};
use schema::game::GameId;

use crate::{
    component::instance_identity::instance_icon, entity::DataEntities, icon::PandoraIcon,
    interface_config::InterfaceConfig,
};

/// How often to look whether Hytale is open. Its own launcher starts it, so nothing says when.
const HYTALE_INTERVAL: Duration = Duration::from_secs(2);

const ICON_SIZE: Pixels = px(20.0);

pub struct RunningGames {
    data: DataEntities,
    /// Hytale's launcher or the game itself is open.
    hytale_open: bool,
    /// Hytale has been asked to close.
    hytale_closing: bool,
    _hytale_watch: Task<()>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Game {
    Instance(InstanceID),
    Horizon(String),
    Hytale,
}

#[derive(Clone)]
struct Running {
    game: Game,
    name: SharedString,
    closing: bool,
}

/// Whether something with this status is being played, and if so whether it's closing already.
fn closing(status: InstanceStatus) -> Option<bool> {
    match status {
        InstanceStatus::Running => Some(false),
        InstanceStatus::Stopping => Some(true),
        InstanceStatus::NotRunning | InstanceStatus::Launching => None,
    }
}

impl RunningGames {
    pub fn new(data: &DataEntities, cx: &mut Context<Self>) -> Self {
        Self {
            data: data.clone(),
            hytale_open: false,
            hytale_closing: false,
            _hytale_watch: Self::watch_hytale(cx),
        }
    }

    fn watch_hytale(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(answer) = this.update(cx, |this, cx| {
                    InterfaceConfig::get(cx).workspace.visible(GameId::Hytale).then(|| {
                        let (channel, answer) = tokio::sync::oneshot::channel();
                        this.data.backend_handle.send(MessageToBackend::IsHytaleOpen { channel });
                        answer
                    })
                }) else {
                    return;
                };
                let open = match answer {
                    Some(answer) => answer.await.unwrap_or(false),
                    None => false,
                };
                let updated = this.update(cx, |this, cx| {
                    if this.hytale_open != open {
                        this.hytale_open = open;
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    return;
                }
                cx.background_executor().timer(HYTALE_INTERVAL).await;
            }
        })
    }

    /// Everything being played, by game. Servers aren't: they run by themselves and have their
    /// own pages.
    fn running(&self, cx: &App) -> Vec<Running> {
        let minecraft = self.data.instances.read(cx).entries.values().filter_map(|entry| {
            let entry = entry.read(cx);
            Some(Running {
                closing: closing(entry.status).filter(|_| entry.is_regular_instance())?,
                game: Game::Instance(entry.id),
                name: entry.name.clone(),
            })
        });
        let horizon = self.data.horizon.read(cx);
        let horizon = horizon.instances.iter().filter_map(|instance| {
            Some(Running {
                closing: closing(horizon.status(&instance.id))?,
                game: Game::Horizon(instance.id.clone()),
                name: instance.name.clone().into(),
            })
        });
        let hytale = self.hytale_open.then(|| Running {
            game: Game::Hytale,
            name: GameId::Hytale.name().into(),
            closing: self.hytale_closing,
        });
        minecraft.chain(horizon).chain(hytale).collect()
    }

    fn close(&mut self, game: &Game, window: &mut Window, cx: &mut Context<Self>) {
        match game {
            Game::Instance(id) => self.data.backend_handle.send(MessageToBackend::KillInstance { id: *id }),
            Game::Horizon(id) => self.data.horizon.update(cx, |state, cx| state.stop_game(id, cx)),
            Game::Hytale => self.close_hytale(window, cx),
        }
    }

    fn close_hytale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hytale_closing {
            return;
        }
        self.hytale_closing = true;
        cx.notify();
        let (channel, answer) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::CloseHytale { channel });
        cx.spawn_in(window, async move |this, cx| {
            let closed = answer.await.unwrap_or(false);
            _ = this.update_in(cx, |this, window, cx| {
                this.hytale_closing = false;
                this.hytale_open = !closed;
                if !closed {
                    let message = SharedString::from(t::quickplay::running::hytale_still_open());
                    window.push_notification((NotificationType::Warning, message), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn icon(&self, game: &Game, cx: &mut App) -> AnyElement {
        match game {
            Game::Instance(id) => match self.data.instances.read(cx).entries.get(id).cloned() {
                Some(entry) => {
                    let entry = entry.read(cx).clone();
                    instance_icon(&entry, ICON_SIZE, cx)
                },
                None => Icon::new(PandoraIcon::Box).size(ICON_SIZE).into_any_element(),
            },
            Game::Horizon(_) => crate::ui::game_icon_at(GameId::Horizon, ICON_SIZE),
            Game::Hytale => crate::ui::game_icon_at(GameId::Hytale, ICON_SIZE),
        }
    }
}

fn row(this: &Entity<RunningGames>, index: usize, running: &Running, cx: &mut App) -> AnyElement {
    let icon = this.update(cx, |this, cx| this.icon(&running.game, cx));
    let after = if running.closing {
        div()
            .px_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(t::quickplay::stopping())
            .into_any_element()
    } else {
        let this = this.clone();
        let game = running.game.clone();
        Button::new(("close-running", index))
            .ghost()
            .small()
            .icon(PandoraIcon::Close)
            .tooltip(t::quickplay::running::close())
            .on_click(move |_, window, cx| this.update(cx, |this, cx| this.close(&game, window, cx)))
            .into_any_element()
    };
    h_flex()
        .w_full()
        .gap_2()
        .pl_2()
        .pr_1()
        .min_h_8()
        .text_sm()
        .child(div().flex_shrink_0().child(icon))
        .child(div().flex_1().min_w_0().truncate().child(running.name.clone()))
        .child(div().flex_shrink_0().child(after))
        .into_any_element()
}

impl Render for RunningGames {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running: Rc<[Running]> = self.running(cx).into();
        if running.is_empty() {
            return Empty.into_any_element();
        }
        // On the background like the switches in the other corner
        let look = ButtonCustomVariant::new(cx)
            .color(black().opacity(0.3))
            .foreground(white().opacity(0.9))
            .hover(black().opacity(0.45))
            .active(black().opacity(0.55));
        let trigger = Button::new("quickplay-running").custom(look).small().child(
            h_flex()
                .gap_2()
                .text_sm()
                .child(div().size_2().flex_shrink_0().rounded_full().bg(cx.theme().success))
                .child(t::quickplay::running(running.len()))
                .child(Icon::new(PandoraIcon::ChevronDown).size_4()),
        );
        let this = cx.entity();
        Popover::new("quickplay-running")
            .trigger(trigger)
            .p_1()
            .w_64()
            .content(move |_, _, cx| {
                let rows = running.iter().enumerate().map(|(index, running)| row(&this, index, running, cx));
                let rows = Vec::from_iter(rows);
                v_flex().w_full().max_h(px(320.0)).overflow_y_scrollbar().children(rows)
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Not a glob: gpui exports its own `test` macro, which would shadow the standard one
    use bridge::instance::InstanceStatus;

    use super::closing;

    #[test]
    fn only_what_has_started_and_not_ended_is_running() {
        assert_eq!(closing(InstanceStatus::NotRunning), None);
        assert_eq!(closing(InstanceStatus::Launching), None);
        assert_eq!(closing(InstanceStatus::Running), Some(false));
        assert_eq!(closing(InstanceStatus::Stopping), Some(true));
    }
}
