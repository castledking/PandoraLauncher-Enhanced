//! The capes that players have published.

use std::{sync::Arc, time::Duration};

use bridge::{
    capes::{CapeSearch, CapesError, CommunityCape, CommunityCapes},
    message::MessageToBackend,
};
use futures::{StreamExt, future::BoxFuture};
use gpui::{prelude::*, *};
use gpui_component::{
    Selectable, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputState},
    notification::Notification,
    skeleton::Skeleton,
    v_flex,
};
use rustc_hash::FxHashMap;
use schema::unique_bytes::UniqueBytes;

use super::{CapesPage, Shelf, Worn, dialogs, message, warn};
use crate::{
    cape::{Cape, CapePreview},
    component::cape_view::CapeView,
    data_asset_loader::DataAssetLoader,
    entity::account::redact_username,
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
};

/// How many pictures are fetched at the same time.
const PICTURES_AT_ONCE: usize = 6;
/// How long to wait after a letter is typed, for more to follow.
const TYPING_PAUSE: Duration = Duration::from_millis(350);

pub(super) struct Picture {
    pub png: UniqueBytes,
    pub view: Entity<CapeView>,
}

pub(super) struct Community {
    capes: Vec<CommunityCape>,
    pictures: FxHashMap<Arc<str>, Picture>,
    next: Option<Arc<str>>,
    state: State,
    search: Entity<InputState>,
    /// Shows only those the account has published.
    only_mine: bool,
    _asking: Task<()>,
    _fetching: Vec<Task<()>>,
}

#[derive(PartialEq)]
enum State {
    NotAsked,
    Asking,
    Answered,
    Failed(CapesError),
}

impl Community {
    pub fn new(search: Entity<InputState>) -> Self {
        Self {
            capes: Vec::new(),
            pictures: FxHashMap::default(),
            next: None,
            state: State::NotAsked,
            search,
            only_mine: false,
            _asking: Task::ready(()),
            _fetching: Vec::new(),
        }
    }

    pub fn was_asked_for(&self) -> bool {
        self.state != State::NotAsked
    }

    pub fn find(&self, id: &str) -> Option<&CommunityCape> {
        self.capes.iter().find(|cape| *cape.id == *id)
    }

    pub fn picture(&self, id: &str) -> Option<&Picture> {
        self.pictures.get(id)
    }
}

impl CapesPage {
    pub(super) fn search_soon(&mut self, cx: &mut Context<Self>) {
        self.community._asking = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            _ = this.update(cx, |this, cx| this.search(cx));
        });
    }

    /// Looks for the community's capes anew.
    pub(super) fn search(&mut self, cx: &mut Context<Self>) {
        self.ask(None, cx);
    }

    fn ask(&mut self, after: Option<Arc<str>>, cx: &mut Context<Self>) {
        let is_more = after.is_some();
        let search = CapeSearch {
            text: self.community.search.read(cx).value().trim().into(),
            author: self.account(cx).filter(|_| self.community.only_mine).map(|account| account.uuid),
            after,
        };
        let (result, found) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetCommunityCapes { search, result });
        self.community.state = State::Asking;
        self.community._asking = cx.spawn(async move |this, cx| {
            let found = found.await.unwrap_or(Err(CapesError::Unreachable));
            _ = this.update(cx, |this, cx| this.found(found, is_more, cx));
        });
        cx.notify();
    }

    fn found(&mut self, found: Result<CommunityCapes, CapesError>, is_more: bool, cx: &mut Context<Self>) {
        cx.notify();
        let CommunityCapes { capes, next } = match found {
            Ok(found) => found,
            Err(error) => {
                self.community.state = State::Failed(error);
                return;
            },
        };
        self.community.state = State::Answered;
        self.community.next = next;
        if !is_more {
            self.community.capes.clear();
            self.community._fetching.clear();
            self.community.pictures.retain(|id, _| capes.iter().any(|cape| cape.id == *id));
        }
        // One that was published in between moves the others along
        let new: Vec<_> = capes.into_iter().filter(|cape| self.community.find(&cape.id).is_none()).collect();
        self.fetch_pictures(&new, cx);
        self.community.capes.extend(new);

        if let Some(Worn::Community(id)) = &self.worn
            && self.community.find(id).is_none()
        {
            let newest = self.capes.iter().flatten().next().map(|cape| Worn::Mine(cape.file.clone()));
            self.wear(newest, cx);
        }
    }

    fn fetch_pictures(&mut self, capes: &[CommunityCape], cx: &mut Context<Self>) {
        let missing: Vec<_> = capes
            .iter()
            .filter(|cape| self.community.picture(&cape.id).is_none())
            .map(|cape| {
                let url = SharedUri::from(SharedString::from(&cape.url));
                let png: BoxFuture<'static, _> = Box::pin(DataAssetLoader::load(Resource::Uri(url), cx));
                let (id, executor) = (cape.id.clone(), cx.background_executor().clone());
                async move {
                    let png = png.await?;
                    let read = {
                        let png = png.clone();
                        executor.spawn(async move { Cape::read(&png).map(|cape| CapePreview::new(&cape)) })
                    };
                    Some((id, png, read.await?))
                }
            })
            .collect();
        self.community._fetching.push(cx.spawn(async move |this, cx| {
            let mut pictures = futures::stream::iter(missing).buffer_unordered(PICTURES_AT_ONCE);
            while let Some(picture) = pictures.next().await {
                let Some((id, png, preview)) = picture else {
                    continue;
                };
                let shown = this.update(cx, |this, cx| {
                    let view = CapeView::new(Arc::new(preview), cx);
                    this.community.pictures.insert(id.clone(), Picture { png, view });
                    let worn = Worn::Community(id);
                    if this.worn.as_ref() == Some(&worn) {
                        this.wear(Some(worn), cx);
                    }
                    cx.notify();
                });
                if shown.is_err() {
                    break;
                }
            }
        }));
    }

    /// Shows a cape that was published just now, without having to look for it.
    pub(super) fn was_published(&mut self, cape: CommunityCape, cx: &mut Context<Self>) {
        self.shelf = Shelf::Community;
        self.community.search.update(cx, |_, cx| cx.notify());
        self.reset.changed(super::Part::Cape);
        self.worn = Some(Worn::Community(cape.id.clone()));
        self.fetch_pictures(std::slice::from_ref(&cape), cx);
        self.community.capes.retain(|other| other.id != cape.id);
        self.community.capes.insert(0, cape);
        if !self.community.was_asked_for() {
            self.search(cx);
        }
        cx.notify();
    }

    pub(super) fn author_name(&self, cape: &CommunityCape, cx: &App) -> SharedString {
        let is_mine = self.data.accounts.read(cx).accounts.iter().any(|account| account.uuid == cape.author);
        redact_username(&cape.author_name, is_mine && InterfaceConfig::get(cx).hide_usernames)
    }

    fn is_mine(&self, cape: &CommunityCape, cx: &App) -> bool {
        self.account(cx).is_some_and(|account| account.uuid == cape.author)
    }

    fn unpublish(&mut self, cape: CommunityCape, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        dialogs::confirm(
            t::capes::community::unpublish_confirm(&cape.name).into(),
            t::capes::community::unpublish_note(),
            t::capes::community::unpublish(),
            window,
            cx,
            move |window, cx| {
                let cape = cape.clone();
                this.update(cx, |this, cx| {
                    let (result, unpublished) = tokio::sync::oneshot::channel();
                    this.data.backend_handle.send(MessageToBackend::UnpublishCape {
                        account: cape.author,
                        cape: cape.id.clone(),
                        result,
                    });
                    cx.spawn_in(window, async move |this, cx| {
                        let result = unpublished.await.unwrap_or(Err(CapesError::Unreachable));
                        _ = this.update_in(cx, |this, window, cx| match result {
                            Ok(()) => {
                                this.community.capes.retain(|other| other.id != cape.id);
                                this.community.pictures.remove(&cape.id);
                                if this.worn == Some(Worn::Community(cape.id)) {
                                    this.wear(None, cx);
                                }
                                let message = t::capes::community::unpublished(&cape.name);
                                window.push_notification(Notification::success(message), cx);
                                cx.notify();
                            },
                            Err(error) => {
                                let error = Notification::error(dialogs::describe(&error)).autohide(false);
                                window.push_notification(error, cx);
                            },
                        });
                    })
                    .detach();
                });
            },
        );
    }

    fn ask_to_report(&mut self, cape: &CommunityCape, window: &mut Window, cx: &mut Context<Self>) {
        match self.account(cx) {
            Some(account) => dialogs::report(&account, cape, window, cx),
            None => warn(t::capes::community::needs_account(), window, cx),
        }
    }

    pub(super) fn ask_to_publish(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cape) = self.saved(file).cloned() else {
            return;
        };
        match self.account(cx) {
            Some(account) => dialogs::publish(&account, &cape, window, cx),
            None => warn(t::capes::community::needs_account(), window, cx),
        }
    }

    pub(super) fn community_actions(&self, cape: &CommunityCape, cx: &Context<Self>) -> Vec<AnyElement> {
        let save = {
            let cape = cape.clone();
            Button::new("save-cape")
                .label(t::capes::community::save())
                .icon(PandoraIcon::Download)
                .success()
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(picture) = this.community.picture(&cape.id) {
                        let png = picture.png.clone();
                        // It stays selected, for more to be saved from here
                        let worn = this.worn.clone();
                        this.keep(&cape.name, &png, window, cx);
                        this.worn = worn;
                    }
                }))
        };
        let cape = cape.clone();
        let other = if self.is_mine(&cape, cx) {
            Button::new("unpublish-cape")
                .label(t::capes::community::unpublish())
                .icon(PandoraIcon::Trash2)
                .danger()
                .on_click(cx.listener(move |this, _, window, cx| this.unpublish(cape.clone(), window, cx)))
        } else {
            Button::new("report-cape")
                .label(t::capes::report::action())
                .icon(PandoraIcon::Flag)
                .on_click(cx.listener(move |this, _, window, cx| this.ask_to_report(&cape, window, cx)))
        };
        vec![save.into_any_element(), other.into_any_element()]
    }

    pub(super) fn community_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let search = Input::new(&self.community.search)
            .prefix(PandoraIcon::Search)
            .cleanable(true)
            .small()
            .w(px(260.0));
        let mut buttons = vec![search.into_any_element()];
        if self.account(cx).is_some() {
            let only_mine = Button::new("only-mine")
                .label(t::capes::community::only_mine())
                .small()
                .selected(self.community.only_mine)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.community.only_mine ^= true;
                    this.search(cx);
                }));
            buttons.push(only_mine.into_any_element());
        }
        buttons
    }

    pub(super) fn render_community(&self, cx: &mut Context<Self>) -> AnyElement {
        let community = &self.community;
        let is_asking = community.state == State::Asking;
        if let State::Failed(error) = &community.state {
            let text = match error {
                CapesError::Refused(reason) => reason.into(),
                _ => SharedString::from(t::capes::community::unreachable()),
            };
            return v_flex()
                .items_center()
                .child(message(text, cx))
                .child(
                    Button::new("ask-again")
                        .label(t::capes::community::retry())
                        .icon(PandoraIcon::RefreshCcw)
                        .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
                )
                .into_any_element();
        }
        if community.capes.is_empty() {
            if is_asking {
                let cards = (0..8).map(|_| Skeleton::new().w(super::CARD_WIDTH).h(px(184.0)));
                return h_flex().flex_wrap().gap_2().children(cards).into_any_element();
            }
            let was_searched = community.only_mine || !community.search.read(cx).value().trim().is_empty();
            let text = if was_searched {
                t::capes::community::none_found()
            } else {
                t::capes::community::empty()
            };
            return message(text, cx).into_any_element();
        }

        let cards = community.capes.iter().map(|cape| {
            let report = (!self.is_mine(cape, cx)).then(|| {
                let cape = cape.clone();
                Button::new("report")
                    .icon(PandoraIcon::Flag)
                    .tooltip(t::capes::report::action())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.ask_to_report(&cape, window, cx);
                    }))
            });
            self.render_card(
                ElementId::Name(format!("community-{}", cape.id).into()),
                Worn::Community(cape.id.clone()),
                SharedString::from(&cape.name),
                Some(t::capes::preview::by(&self.author_name(cape, cx)).into()),
                community.picture(&cape.id).map(|picture| picture.view.clone()),
                report,
                cx,
            )
        });
        let cards = h_flex().w_full().items_start().flex_wrap().gap_2().children(cards);
        let more = community.next.clone().map(|next| {
            Button::new("more-capes")
                .label(t::capes::community::more())
                .loading(is_asking)
                .on_click(cx.listener(move |this, _, _, cx| this.ask(Some(next.clone()), cx)))
        });
        v_flex().w_full().gap_3().items_center().child(cards).children(more).into_any_element()
    }
}
