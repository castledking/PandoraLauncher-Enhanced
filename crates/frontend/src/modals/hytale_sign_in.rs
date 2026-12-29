//! Link the Hytale player Quickplay shows: the last one on this computer, one looked up by
//! username, or through Hytale Connect in the system browser once Pandora is registered there.
use crate::{
    entity::{DataEntities, account::redact_username, hytale::HytaleAccountEntry},
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
};
use bridge::{
    handle::BackendHandle,
    hytale_character::{HytaleProfile, HytaleSignIn},
    message::MessageToBackend,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonVariants},
    dialog::{Confirm, Dialog},
    h_flex,
    input::{Input, InputState},
    spinner::Spinner,
    v_flex,
};
use std::{path::Path, sync::Arc};
use t::hytale::account as strings;

/// The game's pictures of characters are 92 × 149.
const PICTURE: Size<Pixels> = size(px(74.0), px(120.0));

pub fn open_hytale_sign_in(data: &DataEntities, window: &mut Window, cx: &mut App) {
    let state = cx.new(|cx| {
        let subscription =
            cx.observe_in(&data.hytale_account, window, |this: &mut SignInDialog, account, window, cx| {
                let state = &account.read(cx).state;
                match &state.sign_in {
                    None if state.profile.is_some() => window.close_dialog(cx),
                    Some(HytaleSignIn::EnterName(_)) => this.type_name(window, cx),
                    _ => {},
                }
                cx.notify();
            });
        SignInDialog {
            account: data.hytale_account.clone(),
            backend: data.backend_handle.clone(),
            name: cx.new(|cx| InputState::new(window, cx).placeholder(strings::name_placeholder())),
            typing: false,
            _subscription: subscription,
        }
    });
    data.backend_handle.send(MessageToBackend::StartHytaleSignIn);
    window.open_dialog(cx, move |dialog, _, cx| {
        let ok = state.clone();
        cx.update_entity(&state, |state, cx| state.render(dialog, cx)).on_ok(move |_, _, cx| {
            ok.update(cx, |state, cx| state.confirm(cx));
            false // Closes once the player is linked
        })
    });
}

struct SignInDialog {
    account: Entity<HytaleAccountEntry>,
    backend: BackendHandle,
    name: Entity<InputState>,
    /// The found player isn't the one wanted, or there was none.
    typing: bool,
    _subscription: Subscription,
}

impl SignInDialog {
    fn start(&mut self, _: &ClickEvent, _: &mut Window, _: &mut Context<Self>) {
        self.backend.send(MessageToBackend::StartHytaleSignIn);
    }

    fn type_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.typing = true;
        self.name.update(cx, |name, cx| name.focus(window, cx));
        cx.notify();
    }

    /// What the Enter key and the main button do.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        match &self.account.read(cx).state.sign_in {
            Some(HytaleSignIn::Found { .. }) if !self.typing => {
                self.backend.send(MessageToBackend::LinkFoundHytalePlayer);
            },
            Some(HytaleSignIn::Found { .. } | HytaleSignIn::EnterName(_)) => {
                let username = self.name.read(cx).value();
                if !username.trim().is_empty() {
                    self.backend.send(MessageToBackend::LinkHytaleName {
                        username: username.trim().into(),
                    });
                }
            },
            _ => {},
        }
    }

    fn render_found(
        &self,
        profile: &HytaleProfile,
        picture: Option<Arc<Path>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let config = InterfaceConfig::get(cx);
        let name = redact_username(&profile.username, config.hide_usernames);
        let picture = picture.filter(|_| !config.hide_skins);
        h_flex()
            .gap_4()
            .items_start()
            .when_some(picture, |this, picture| {
                this.child(
                    img(picture)
                        .w(PICTURE.width)
                        .h(PICTURE.height)
                        .flex_shrink_0()
                        .rounded(cx.theme().radius)
                        .object_fit(ObjectFit::Cover),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div().text_sm().text_color(cx.theme().muted_foreground).child(strings::is_this_you()),
                            )
                            .child(div().text_lg().font_semibold().truncate().child(name)),
                    )
                    .child(div().text_sm().child(strings::found_desc()))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                Button::new("hytale-found-confirm")
                                    .primary()
                                    .label(strings::confirm())
                                    .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                            )
                            .child(
                                Button::new("hytale-found-other")
                                    .outline()
                                    .label(strings::other_name())
                                    .on_click(cx.listener(|this, _, window, cx| this.type_name(window, cx))),
                            ),
                    ),
            )
    }

    fn render_name(&self, error: Option<Arc<str>>, looking_up: bool, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(div().text_sm().child(strings::enter_name()))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.name).disabled(looking_up)))
                    .child(
                        Button::new("hytale-name-add")
                            .primary()
                            .loading(looking_up)
                            .label(strings::add_name())
                            // Enter in the field does the same
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(Confirm { secondary: false }), cx)
                            }),
                    ),
            )
            .when_some(error, |this, error| {
                this.child(div().text_sm().text_color(cx.theme().danger).child(SharedString::from(error)))
            })
    }

    fn render(&mut self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let muted = cx.theme().muted_foreground;
        let sign_in = self.account.read(cx).state.sign_in.clone();
        let body = match sign_in {
            None | Some(HytaleSignIn::Starting) => h_flex()
                .gap_2()
                .child(Spinner::new().color(muted).with_size(px(16.0)))
                .child(strings::starting())
                .into_any_element(),
            Some(HytaleSignIn::Found { profile, picture }) if !self.typing => {
                self.render_found(&profile, picture, cx).into_any_element()
            },
            Some(HytaleSignIn::Found { .. }) => self.render_name(None, false, cx).into_any_element(),
            Some(HytaleSignIn::EnterName(error)) => self.render_name(error, false, cx).into_any_element(),
            Some(HytaleSignIn::LookingUp) => self.render_name(None, true, cx).into_any_element(),
            Some(HytaleSignIn::Browser(url)) => v_flex()
                .gap_3()
                .child(div().text_sm().child(strings::choose_profile()))
                .child(
                    Button::new("hytale-account-open")
                        .primary()
                        .w_full()
                        .icon(PandoraIcon::Globe)
                        .label(strings::browser())
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .text_color(muted)
                        .child(Spinner::new().color(muted).with_size(px(14.0)))
                        .child(div().flex_1().child(strings::waiting()))
                        .child(Button::new("hytale-cancel").outline().label(t::common::cancel()).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.backend.send(MessageToBackend::CancelHytaleSignIn);
                                window.close_dialog(cx);
                            }),
                        )),
                )
                .into_any_element(),
            Some(HytaleSignIn::Failed(message)) => v_flex()
                .gap_3()
                .child(div().font_semibold().child(strings::failed()))
                .child(div().text_sm().text_color(muted).child(SharedString::from(message)))
                .child(
                    Button::new("hytale-retry")
                        .primary()
                        .label(strings::try_again())
                        .on_click(cx.listener(Self::start)),
                )
                .into_any_element(),
        };

        let backend = self.backend.clone();
        dialog
            .title(strings::add())
            .w(px(468.0))
            .child(
                v_flex()
                    .gap_4()
                    .child(body)
                    .child(div().text_xs().text_color(muted).child(strings::privacy())),
            )
            .on_close(move |_, _, _| backend.send(MessageToBackend::CancelHytaleSignIn))
    }
}
