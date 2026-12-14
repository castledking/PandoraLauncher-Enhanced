//! Link a Quickplay profile through Hytale Connect. Only the provider's URL
//! reaches the UI. Sign-in and player selection happen in the system browser.
use crate::{
    entity::{DataEntities, hytale::HytaleAccountEntry},
    icon::PandoraIcon,
};
use bridge::{
    handle::BackendHandle,
    hytale_character::{HytaleSignIn, valid_public_id},
    message::MessageToBackend,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonVariants},
    dialog::Dialog,
    h_flex,
    input::{Input, InputState},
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
            client_id: cx.new(|cx| InputState::new(window, cx).placeholder(strings::client_id())),
            copied: false,
            _subscription: subscription,
        }
    });
    data.backend_handle.send(MessageToBackend::StartHytaleSignIn { public_client_id: None });
    window.open_dialog(cx, move |dialog, _, cx| cx.update_entity(&state, |state, cx| state.render(dialog, cx)));
}

struct SignInDialog {
    account: Entity<HytaleAccountEntry>,
    backend: BackendHandle,
    client_id: Entity<InputState>,
    copied: bool,
    _subscription: Subscription,
}

impl SignInDialog {
    fn start(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.client_id.read(cx).value();
        self.backend.send(MessageToBackend::StartHytaleSignIn {
            public_client_id: (!id.trim().is_empty()).then(|| id.trim().into()),
        });
    }

    fn render(&mut self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let muted = cx.theme().muted_foreground;
        let client_id = self.client_id.read(cx).value();
        let valid = valid_public_id(client_id.trim());
        let body = match self.account.read(cx).state.sign_in.clone() {
            None | Some(HytaleSignIn::Starting) => h_flex()
                .gap_2()
                .child(Spinner::new().color(muted).with_size(px(16.0)))
                .child(strings::starting())
                .into_any_element(),
            Some(HytaleSignIn::Setup { redirect }) => v_flex()
                .gap_3()
                .child(div().font_semibold().child(strings::setup()))
                .child(div().text_sm().text_color(muted).child(strings::registration()))
                .child(
                    Button::new("hytale-redirect")
                        .outline()
                        .w_full()
                        .icon(if self.copied {
                            PandoraIcon::Check
                        } else {
                            PandoraIcon::Copy
                        })
                        .label(redirect)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(redirect.into()));
                            this.copied = true;
                            cx.notify();
                        })),
                )
                .child(Input::new(&self.client_id))
                .when(!client_id.trim().is_empty() && !valid, |this| {
                    this.child(div().text_sm().text_color(cx.theme().danger).child(strings::invalid_id()))
                })
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("hytale-register")
                                .flex_1()
                                .outline()
                                .label(strings::developer_apps())
                                .on_click(|_, _, cx| {
                                    cx.open_url("https://accounts.hytale.com/third-party-developer-apps")
                                }),
                        )
                        .child(
                            Button::new("hytale-configure")
                                .flex_1()
                                .primary()
                                .label(strings::continue_setup())
                                .disabled(!valid)
                                .on_click(cx.listener(Self::start)),
                        ),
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
            .child(
                v_flex()
                    .gap_4()
                    .child(body)
                    .child(div().text_xs().text_color(muted).child(strings::privacy())),
            )
            .on_close(move |_, _, _| backend.send(MessageToBackend::CancelHytaleSignIn))
    }
}
