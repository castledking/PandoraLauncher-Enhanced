use std::{rc::Rc, sync::Arc};

use bridge::{
    account::Account,
    capes::{CapesError, CommunityCape, ReportReason},
    message::MessageToBackend,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    notification::Notification,
    radio::{Radio, RadioGroup},
    v_flex,
};
use schema::unique_bytes::UniqueBytes;
use uuid::Uuid;

use super::CapesPage;
use crate::{
    cape::{Cape, VIEW_SIZE},
    cape_library::SavedCape,
    component::cape_view::CapeView,
    entity::account::AccountExt,
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
};

const LONGEST_NAME: usize = 40;
const LONGEST_DETAILS: usize = 500;

/// Has someone confirm something that can't be taken back.
pub(super) fn confirm(
    question: SharedString,
    note: &'static str,
    action: &'static str,
    window: &mut Window,
    cx: &mut App,
    go_ahead: impl Fn(&mut Window, &mut App) + 'static,
) {
    let go_ahead = Rc::new(go_ahead);
    window.open_dialog(cx, move |dialog, _, _| {
        let (clicked, entered) = (go_ahead.clone(), go_ahead.clone());
        let confirm = Button::new("confirm").danger().label(action).on_click(move |_, window, cx| {
            window.close_dialog(cx);
            clicked(window, cx);
        });
        dialog
            .title(question.clone())
            .child(v_flex().gap_3().child(note).child(buttons(false, confirm)))
            .on_ok(move |_, window, cx| {
                entered(window, cx);
                true
            })
    });
}

pub(super) fn describe(error: &CapesError) -> SharedString {
    match error {
        CapesError::Unreachable => t::capes::community::unreachable().into(),
        CapesError::NeedsLogin => t::capes::community::needs_login().into(),
        CapesError::Refused(reason) => reason.into(),
    }
}

pub(super) fn buttons(sending: bool, confirm: Button) -> Div {
    let cancel = Button::new("cancel")
        .label(t::common::cancel())
        .on_click(|_, window, cx| window.close_dialog(cx));
    h_flex()
        .gap_2()
        .justify_end()
        .child(cancel)
        .child(confirm.loading(sending).disabled(sending))
}

/// Something that's sent as a player, and might come back with an error.
struct Sending {
    page: WeakEntity<CapesPage>,
    account: Uuid,
    sending: bool,
    error: Option<CapesError>,
}

impl Sending {
    fn new(account: Uuid, page: &Context<CapesPage>) -> Self {
        Self {
            page: page.entity().downgrade(),
            account,
            sending: false,
            error: None,
        }
    }

    fn render_error(&self, cx: &App) -> Option<impl IntoElement> {
        let error = self.error.as_ref()?;
        let (page, account) = (self.page.clone(), self.account);
        let log_in = (*error == CapesError::NeedsLogin).then(|| {
            Button::new("log-in").label(t::login::title()).small().on_click(move |_, window, cx| {
                _ = page.update(cx, |page, cx| page.log_in(account, window, cx));
            })
        });
        Some(
            h_flex()
                .gap_2()
                .text_color(cx.theme().danger)
                .child(div().flex_1().min_w_0().child(describe(error)))
                .children(log_in),
        )
    }
}

struct PublishDialog {
    sending: Sending,
    png: UniqueBytes,
    view: Entity<CapeView>,
    /// The name it'll be shown with.
    author: SharedString,
    name: Entity<InputState>,
}

pub(super) fn publish(account: &Account, cape: &SavedCape, window: &mut Window, cx: &mut Context<CapesPage>) {
    let author = account.username(InterfaceConfig::get(cx).hide_usernames);
    let sending = Sending::new(account.uuid, cx);
    let name: String = cape.name().chars().take(LONGEST_NAME).collect();
    let dialog = cx.new(|cx| PublishDialog {
        sending,
        png: cape.png.clone(),
        view: CapeView::new(cape.preview.clone(), cx),
        author,
        name: cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(name)
                .validate(|name, _| name.chars().count() <= LONGEST_NAME)
        }),
    });
    dialog.read(cx).view.clone().update(cx, |view, cx| view.play(true, cx));
    window.open_dialog(cx, move |this, _, _| {
        let publish = dialog.clone();
        this.title(t::capes::publish::title()).child(dialog.clone()).on_ok(move |_, window, cx| {
            publish.update(cx, |this, cx| this.publish(window, cx));
            false
        })
    });
}

impl PublishDialog {
    fn publish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending.sending {
            return;
        }
        let name: Arc<str> = self.name.read(cx).value().trim().into();
        if name.is_empty() {
            self.sending.error = Some(CapesError::Refused(t::capes::publish::name_needed().into()));
            cx.notify();
            return;
        }
        let Ok(backend) = self.sending.page.read_with(cx, |page, _| page.data.backend_handle.clone()) else {
            return;
        };
        self.sending.sending = true;
        self.sending.error = None;
        cx.notify();

        let (png, account) = (self.png.clone(), self.sending.account);
        // Whatever the file is like, what's published only has the cape in it
        let cape = cx.background_executor().spawn(async move { Cape::read(&png).map(|cape| cape.to_png()) });
        cx.spawn_in(window, async move |this, cx| {
            let (result, published) = tokio::sync::oneshot::channel();
            if let Some(cape) = cape.await {
                backend.send(MessageToBackend::PublishCape {
                    account,
                    name,
                    cape: UniqueBytes::new(&cape),
                    result,
                });
            }
            let published = published.await.unwrap_or(Err(CapesError::Unreachable));
            _ = this.update_in(cx, |this, window, cx| {
                this.sending.sending = false;
                cx.notify();
                match published {
                    Ok(cape) => {
                        window.close_dialog(cx);
                        let message = t::capes::publish::published(&cape.name);
                        window.push_notification(Notification::success(message), cx);
                        _ = this.sending.page.update(cx, |page, cx| page.was_published(cape, cx));
                    },
                    Err(error) => this.sending.error = Some(error),
                }
            });
        })
        .detach();
    }
}

impl Render for PublishDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let publish = Button::new("publish")
            .label(t::capes::publish::action())
            .icon(PandoraIcon::Upload)
            .success()
            .on_click(cx.listener(|this, _, window, cx| this.publish(window, cx)));
        v_flex()
            .gap_4()
            .text_sm()
            .child(
                h_flex()
                    .gap_4()
                    .items_start()
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(VIEW_SIZE.0 as f32))
                            .h(px(VIEW_SIZE.1 as f32))
                            .child(self.view.clone()),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(t::capes::publish::name())
                            .child(Input::new(&self.name))
                            .child(div().text_color(muted).child(t::capes::publish::note(&self.author))),
                    ),
            )
            .children(self.sending.render_error(cx))
            .child(buttons(self.sending.sending, publish))
    }
}

struct ReportDialog {
    sending: Sending,
    cape: Arc<str>,
    reason: Option<ReportReason>,
    details: Entity<TextareaState>,
}

pub(super) fn report(account: &Account, cape: &CommunityCape, window: &mut Window, cx: &mut Context<CapesPage>) {
    let title = SharedString::from(t::capes::report::title(&cape.name));
    let sending = Sending::new(account.uuid, cx);
    let dialog = cx.new(|cx| ReportDialog {
        sending,
        cape: cape.id.clone(),
        reason: None,
        details: cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 6).placeholder(t::capes::report::details())),
    });
    window.open_dialog(cx, move |this, _, _| {
        let report = dialog.clone();
        this.title(title.clone()).child(dialog.clone()).on_ok(move |_, window, cx| {
            report.update(cx, |this, cx| this.report(window, cx));
            false
        })
    });
}

impl ReportDialog {
    fn report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reason) = self.reason.filter(|_| !self.sending.sending) else {
            return;
        };
        let Ok(backend) = self.sending.page.read_with(cx, |page, _| page.data.backend_handle.clone()) else {
            return;
        };
        self.sending.sending = true;
        self.sending.error = None;
        cx.notify();

        let details: String = self.details.read(cx).value().trim().chars().take(LONGEST_DETAILS).collect();
        let (result, reported) = tokio::sync::oneshot::channel();
        backend.send(MessageToBackend::ReportCape {
            account: self.sending.account,
            cape: self.cape.clone(),
            reason,
            details: details.into(),
            result,
        });
        cx.spawn_in(window, async move |this, cx| {
            let reported = reported.await.unwrap_or(Err(CapesError::Unreachable));
            _ = this.update_in(cx, |this, window, cx| {
                this.sending.sending = false;
                cx.notify();
                match reported {
                    Ok(()) => {
                        window.close_dialog(cx);
                        window.push_notification(Notification::success(t::capes::report::sent()), cx);
                    },
                    Err(error) => this.sending.error = Some(error),
                }
            });
        })
        .detach();
    }
}

impl Render for ReportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = |reason| match reason {
            ReportReason::Offensive => t::capes::report::offensive(),
            ReportReason::Stolen => t::capes::report::stolen(),
            ReportReason::Other => t::capes::report::other(),
        };
        let reasons = RadioGroup::vertical("report-reason")
            .children(ReportReason::ALL.map(|reason| Radio::new(reason.as_str()).label(label(reason))))
            .selected_index(ReportReason::ALL.iter().position(|reason| Some(*reason) == self.reason))
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.reason = ReportReason::ALL.get(*index).copied();
                cx.notify();
            }));
        let report = Button::new("report")
            .label(t::capes::report::action())
            .icon(PandoraIcon::Flag)
            .danger()
            .on_click(cx.listener(|this, _, window, cx| this.report(window, cx)));
        v_flex()
            .gap_4()
            .text_sm()
            .child(reasons)
            .child(Textarea::new(&self.details))
            .children(self.sending.render_error(cx))
            .child(buttons(self.sending.sending, report.disabled(self.reason.is_none())))
    }
}
