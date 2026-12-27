//! Link a Quickplay profile through Hytale Connect. Only the provider's URL
//! reaches the UI. Sign-in and player selection happen in the system browser.
use crate::{
    entity::{DataEntities, hytale::HytaleAccountEntry},
    icon::PandoraIcon,
};
use bridge::{handle::BackendHandle, hytale_character::HytaleSignIn, message::MessageToBackend};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonVariants},
    dialog::Dialog,
    h_flex,
    spinner::Spinner,
    v_flex,
};
use t::hytale::account as strings;

pub fn open_hytale_sign_in(data: &DataEntities, window: &mut Window, cx: &mut App) {
    let state = cx.new(|cx| {
        let subscription = cx.observe_in(&data.hytale_account, window, |_: &mut SignInDialog, account, window, cx| {
            let state = &account.read(cx).state;
            if state.sign_in.is_none() && state.profile.is_some() {
                window.close_dialog(cx);
            }
            cx.notify();
        });
        SignInDialog {
            account: data.hytale_account.clone(),
            backend: data.backend_handle.clone(),
            _subscription: subscription,
        }
    });
    data.backend_handle.send(MessageToBackend::StartHytaleSignIn);
    window.open_dialog(cx, move |dialog, _, cx| cx.update_entity(&state, |state, cx| state.render(dialog, cx)));
}

struct SignInDialog {
    account: Entity<HytaleAccountEntry>,
    backend: BackendHandle,
    _subscription: Subscription,
}

impl SignInDialog {
    fn start(&mut self, _: &ClickEvent, _: &mut Window, _: &mut Context<Self>) {
        self.backend.send(MessageToBackend::StartHytaleSignIn);
    }

    fn render(&mut self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let muted = cx.theme().muted_foreground;
        let sign_in = self.account.read(cx).state.sign_in.clone();
        let can_sign_in = sign_in != Some(HytaleSignIn::Unavailable);
        let body = match sign_in {
            None | Some(HytaleSignIn::Starting) => h_flex()
                .gap_2()
                .child(Spinner::new().color(muted).with_size(px(16.0)))
                .child(strings::starting())
                .into_any_element(),
            Some(HytaleSignIn::Unavailable) => v_flex()
                .gap_3()
                .child(div().font_semibold().child(strings::unavailable()))
                .child(div().text_sm().text_color(muted).child(strings::unavailable_desc()))
                .child(
                    Button::new("hytale-official-launcher")
                        .primary()
                        .icon(PandoraIcon::ExternalLink)
                        .label(t::hytale::client::open_launcher())
                        .on_click(|_, window, cx| {
                            window.close_dialog(cx);
                            crate::pages::quickplay::open_hytale_launcher(cx);
                        }),
                )
                .into_any_element(),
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
            .title(strings::sign_in())
            .w(px(468.0))
            .child(v_flex().gap_4().child(body).when(can_sign_in, |this| {
                this.child(div().text_xs().text_color(muted).child(strings::privacy()))
            }))
            .on_close(move |_, _, _| backend.send(MessageToBackend::CancelHytaleSignIn))
    }
}
