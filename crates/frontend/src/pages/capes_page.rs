//! The capes that were made here, the ears that go with them, and what the community has published.

use std::{path::PathBuf, sync::Arc};

use bridge::{
    account::Account,
    capes::community_url,
    message::{MessageToBackend, SkinDestination},
    modal_action::ModalAction,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Selectable, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{InputEvent, InputState},
    notification::{Notification, NotificationType},
    scroll::ScrollableElement,
    tab::{Tab, TabBar},
    v_flex,
};
use rustc_hash::FxHashMap;
use schema::unique_bytes::UniqueBytes;
use uuid::Uuid;

use crate::{
    cape_library::{self, FoundCape, FoundEars, Kept, LastSaved, SavedCape},
    component::{
        cape_view::CapeView,
        file_drop,
        player_model::{DEFAULT_YAW, PlayerModelState},
        player_model_widget::{PlayerModelWidget, PlayerPage},
    },
    entity::{DataEntities, account::AccountPreview},
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    minecraft_capes,
    modals::rename_instance::open_rename_dialog,
    pages::{page::Page, skin_editor_page},
    skin_editor,
};

pub mod add_dialog;
mod community;
mod dialogs;
pub mod ears;
mod elsewhere;

use community::Community;
use ears::{Ears, WornEars};

/// Capes are on the back, so that's the side that's shown.
const BACK_YAW: f64 = DEFAULT_YAW - 180.0;
const PREVIEW_WIDTH: Pixels = px(260.0);
/// How high the window has to be for the player to be seen well with the sliders below them.
const HEIGHT_FOR_SLIDERS: Pixels = px(680.0);
const CARD_WIDTH: Pixels = px(128.0);
/// How far the flag of the card that's picked is from its corner.
const FLAG_INSET: Pixels = px(7.0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shelf {
    Mine,
    Community,
}

/// The cape the player's wearing in the preview.
#[derive(Clone, PartialEq)]
enum Worn {
    /// One of the library's, by its file.
    Mine(Arc<str>),
    /// One of the community's, by its ID.
    Community(Arc<str>),
    /// The account's texture need not have a local file.
    Account(UniqueBytes),
}

/// What's in a file that's added.
enum Added {
    Cape(FoundCape),
    Ears(FoundEars),
    /// Something else, with its name.
    Picture(String, Vec<u8>),
}

/// Keep decoded local files between page visits. We still check the folders for edits.
#[derive(Default, Clone)]
struct LibraryPreview {
    capes: Option<Vec<SavedCape>>,
    ears: Option<Vec<cape_library::SavedEars>>,
}

impl Global for LibraryPreview {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Cape,
    Ears,
}

enum PreviewReset {
    Available,
    Loading {
        _task: Task<()>,
        keep: Option<Part>,
    },
    Restored,
}

impl PreviewReset {
    /// A local choice made while the profile loads takes precedence for that part only.
    fn changed(&mut self, part: Part) {
        if let Self::Loading { keep, .. } = self
            && keep.is_none_or(|previous| previous == part)
        {
            *keep = Some(part);
            return;
        }
        // Both parts were changed, or there's no pending request.
        *self = Self::Available;
    }
}

pub struct CapesPage {
    data: DataEntities,
    shelf: Shelf,
    player: Entity<PlayerModelWidget>,
    /// The player's.
    model: Entity<PlayerModelState>,
    worn: Option<Worn>,
    /// Whether the player's to have no cape, rather than the newest one.
    is_taken_off: bool,

    /// The library, once it's been read.
    capes: Option<Vec<SavedCape>>,
    views: FxHashMap<Arc<str>, Entity<CapeView>>,
    _reading: Task<()>,
    ears: Ears,

    community: Community,
    /// The account whose skin the player has.
    wearer: Option<Uuid>,
    _loading_skin: Task<()>,
    reset: PreviewReset,
    _subscriptions: Vec<Subscription>,
}

impl CapesPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cape_library::add_defaults(cx);
        let (skin, variant) = skin_editor::wearer(cx);
        let player = cx.new(|cx| PlayerModelWidget::new(PlayerPage::Capes, cx, skin));
        let model = player.read(cx).model().clone();
        model.update(cx, |model, _| {
            model.variant = variant;
            model.yaw = BACK_YAW;
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t::capes::community::search()));
        let subscriptions = vec![
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search_soon(cx);
                }
            }),
            // Capes may have been put in the folder in the meantime
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.read_library(cx);
                    this.read_ears(cx);
                }
            }),
            cx.observe_global::<LastSaved>(|this, cx| {
                if cx.has_global::<LastSaved>() {
                    this.show_last_saved(cx);
                }
            }),
            cx.observe_in(&data.accounts, window, |this, _, window, cx| this.dress_as_account(window, cx)),
            cx.observe(&player, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            data: data.clone(),
            shelf: Shelf::Mine,
            player,
            model,
            worn: None,
            is_taken_off: false,
            capes: None,
            views: FxHashMap::default(),
            _reading: Task::ready(()),
            ears: Ears::new(),
            community: Community::new(search),
            wearer: None,
            _loading_skin: Task::ready(()),
            reset: PreviewReset::Available,
            _subscriptions: subscriptions,
        };
        this.ears.set_skin(&this.model.read(cx).skin.clone(), cx);
        this.dress_as_account(window, cx);
        let cached = cx.default_global::<LibraryPreview>().clone();
        if let Some(capes) = cached.capes {
            this.set_library(capes, cx);
        }
        if let Some(ears) = cached.ears {
            this.set_ears(ears, cx);
        }
        this.show_last_saved(cx);
        this
    }

    /// The account that things are published as, which has to be a real one.
    fn account(&self, cx: &App) -> Option<Account> {
        self.data.accounts.read(cx).selected_account.clone().filter(|account| !account.offline)
    }

    /// Load the account’s skin and MinecraftCapes outfit together on entry and account changes.
    fn dress_as_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let account = self.account(cx).map(|account| account.uuid);
        if self.wearer == account {
            if account.is_none() {
                self.dress(cx);
            }
            return;
        }
        self.reset = PreviewReset::Available;
        self.wearer = account;
        // Don't select the newest library cape while waiting for the account's outfit.
        self.is_taken_off = account.is_some();
        self.wear(None, cx);
        self.put_on_ears(None, cx);
        self.dress(cx);
        let Some(account) = account else {
            self._loading_skin = Task::ready(());
            return;
        };
        self.load_outfit(account, false, window, cx);
        let loading = cx.default_global::<AccountPreview>().skin.is_none();
        self.player.update(cx, |player, _| player.loading_skin = loading);
        let (result, skin) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetAccountSkin { account, result });
        self._loading_skin = cx.spawn(async move |this, cx| {
            let result = skin.await;
            _ = this.update(cx, |this, cx| {
                if this.wearer != Some(account) {
                    return;
                }
                if let Ok(skin) = result {
                    cx.default_global::<AccountPreview>().remember(account, &skin, None);
                }
                this.dress(cx);
            });
        });
    }

    fn dress(&mut self, cx: &mut Context<Self>) {
        self.player.update(cx, |player, _| player.loading_skin = false);
        let (skin, variant) = skin_editor::wearer(cx);
        self.ears.set_skin(&skin, cx);
        self.model.update(cx, |model, cx| {
            model.skin = skin;
            model.variant = variant;
            cx.notify();
        });
    }

    // The library

    fn read_library(&mut self, cx: &mut Context<Self>) {
        let folder = cape_library::folder(cx);
        let known = self.capes.clone().unwrap_or_default();
        let read = cx.background_executor().spawn(async move { cape_library::read(&folder, &known) });
        self._reading = cx.spawn(async move |this, cx| {
            let capes = read.await;
            _ = this.update(cx, |this, cx| this.set_library(capes, cx));
        });
    }

    fn show_last_saved(&mut self, cx: &mut Context<Self>) {
        // This is a one-time handoff from the editor or import dialog, not a saved preference.
        let saved = cx
            .has_global::<LastSaved>()
            .then(|| cx.remove_global::<LastSaved>())
            .and_then(|saved| saved.0);
        match saved {
            Some(Kept::Cape(file)) => {
                self.reset.changed(Part::Cape);
                self.worn = Some(Worn::Mine(file));
            },
            Some(Kept::Ears(file)) => self.show_ears(file, cx),
            None => {},
        }
        self.read_library(cx);
        self.read_ears(cx);
    }

    fn set_library(&mut self, capes: Vec<SavedCape>, cx: &mut Context<Self>) {
        let views = std::mem::take(&mut self.views);
        self.views = capes
            .iter()
            .map(|cape| {
                let known = views.get(&cape.file);
                let known = known.filter(|view| Arc::ptr_eq(view.read(cx).preview(), &cape.preview)).cloned();
                (cape.file.clone(), known.unwrap_or_else(|| CapeView::new(cape.preview.clone(), cx)))
            })
            .collect();
        cx.default_global::<LibraryPreview>().capes = Some(capes.clone());
        self.capes = Some(capes);

        // The one that's worn may have been changed or deleted
        let worn = match &self.worn {
            Some(Worn::Community(_) | Worn::Account(_)) => return cx.notify(),
            Some(Worn::Mine(file)) if self.saved(file).is_some() => Some(file.clone()),
            None if self.is_taken_off => None,
            _ => self.capes.iter().flatten().next().map(|newest| newest.file.clone()),
        };
        self.wear(worn.map(Worn::Mine), cx);
    }

    fn saved(&self, file: &str) -> Option<&SavedCape> {
        self.capes.iter().flatten().find(|cape| *cape.file == *file)
    }

    fn worn_cape(&self) -> Option<UniqueBytes> {
        match self.worn.as_ref()? {
            Worn::Account(png) => Some(png.clone()),
            Worn::Mine(file) => self.saved(file).map(|cape| cape.png.clone()),
            Worn::Community(id) => self.community.picture(id).map(|picture| picture.png.clone()),
        }
    }

    fn wear(&mut self, worn: Option<Worn>, cx: &mut Context<Self>) {
        self.is_taken_off &= worn.is_none();
        self.worn = worn;
        let cape = self.worn_cape();
        self.model.update(cx, |model, cx| {
            model.cape = cape;
            cx.notify();
        });
        cx.notify();
    }

    fn take_off(&mut self, cx: &mut Context<Self>) {
        self.is_taken_off = true;
        self.reset.changed(Part::Cape);
        self.ears.are_picked = matches!(self.ears.worn, Some(WornEars::Mine(_)));
        self.wear(None, cx);
    }

    /// Puts on a cape that was just picked, or takes it off if it already had been.
    fn pick(&mut self, worn: Worn, cx: &mut Context<Self>) {
        self.reset.changed(Part::Cape);
        let were_ears_picked = std::mem::take(&mut self.ears.are_picked);
        if !were_ears_picked && self.worn.as_ref() == Some(&worn) {
            self.take_off(cx);
            return;
        }
        self.wear(Some(worn), cx);
        // Wings are seen from everywhere
        if !self.model.read(cx).wings {
            self.show_side(BACK_YAW, cx);
        }
    }

    /// Turns the player around if the side that's seen from there faces away.
    fn show_side(&mut self, yaw: f64, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            if (model.yaw - yaw).to_radians().cos() < 0.0 {
                model.yaw = yaw;
                cx.notify();
            }
        });
    }

    /// Does something to the folder of capes, and then shows what became of it.
    fn change_library(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&std::path::Path) -> std::io::Result<Option<Arc<str>>>,
    ) -> bool {
        let result = change(&cape_library::folder(cx));
        self.read_library(cx);
        match result {
            Ok(worn) => {
                if let Some(worn) = worn {
                    self.reset.changed(Part::Cape);
                    self.worn = Some(Worn::Mine(worn));
                    self.ears.are_picked = false;
                }
                true
            },
            Err(error) => {
                let message = t::skins::editor::save_failed(&error.to_string());
                window.push_notification(Notification::error(message).autohide(false), cx);
                false
            },
        }
    }

    /// Keeps a cape that isn't in the library yet.
    fn keep(&mut self, name: &str, png: &[u8], window: &mut Window, cx: &mut Context<Self>) {
        let destination = SkinDestination::New { name: name.into() };
        let kept = self.change_library(window, cx, |folder| cape_library::save(folder, png, &destination).map(Some));
        if kept {
            window.push_notification(Notification::success(t::capes::library::added(name)), cx);
        }
    }

    /// Shows a cape from a file, and keeps it once that's confirmed.
    fn show_found(&mut self, found: FoundCape, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        add_dialog::show_found(found, window, cx, move |name, png, window, cx| {
            _ = this.update(cx, |this, cx| {
                this.shelf = Shelf::Mine;
                this.keep(name, png, window, cx);
            });
        });
    }

    /// Adds capes and ears to the library, after showing what it is if there's only one. Other
    /// pictures are something to make a cape of, which is done in the editor.
    fn add_files(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let paths = paths.to_vec();
        let read = cx.background_executor().spawn(async move {
            let read = |path: PathBuf| {
                let bytes = std::fs::read(&path).ok()?;
                let name = cape_library::name_from(&path);
                Some(if let Some(ears) = FoundEars::read(name.clone(), &bytes) {
                    Added::Ears(ears)
                } else {
                    match FoundCape::read(name, bytes) {
                        Ok(cape) => Added::Cape(cape),
                        Err((name, picture)) => Added::Picture(name, picture),
                    }
                })
            };
            paths.into_iter().filter_map(read).collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let mut files = read.await;
            _ = this.update_in(cx, |this, window, cx| {
                if files.len() == 1 {
                    match files.pop() {
                        Some(Added::Cape(found)) => return this.show_found(found, window, cx),
                        Some(Added::Ears(found)) => return this.show_found_ears(found, window, cx),
                        picture => files.extend(picture),
                    }
                }
                let mut picture = None;
                for file in files {
                    match file {
                        Added::Cape(found) => {
                            this.shelf = Shelf::Mine;
                            this.keep(&found.name, &found.png, window, cx);
                        },
                        Added::Ears(found) => {
                            this.shelf = Shelf::Mine;
                            this.keep_ears(&found.name, &found.png, window, cx);
                        },
                        Added::Picture(name, contents) => _ = picture.get_or_insert((name, contents)),
                    }
                }
                if let Some((name, picture)) = picture {
                    skin_editor_page::make_cape_of(name.into(), picture, window, cx);
                }
            });
        })
        .detach();
    }

    fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t::capes::library::select().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                _ = this.update_in(cx, |this, window, cx| this.add_files(&paths, window, cx));
            }
        })
        .detach();
    }

    fn rename(&mut self, file: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.saved(&file).map(|cape| SharedString::from(cape.name().to_owned())) else {
            return;
        };
        let this = cx.entity();
        open_rename_dialog(name, window, cx, move |name, window, cx| {
            if name.is_empty() {
                return Err(t::capes::publish::name_needed());
            }
            this.update(cx, |this, cx| {
                this.change_library(window, cx, |folder| cape_library::rename(folder, &file, name).map(Some));
            });
            Ok(())
        });
    }

    fn delete(&mut self, file: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.saved(&file).map(|cape| cape.name().to_owned()) else {
            return;
        };
        let this = cx.entity();
        dialogs::confirm(
            t::capes::library::delete_confirm(&name).into(),
            t::common::cannot_be_undone(),
            t::capes::library::delete(),
            window,
            cx,
            move |window, cx| {
                this.update(cx, |this, cx| {
                    this.change_library(window, cx, |folder| cape_library::delete(folder, &file).map(|_| None));
                });
            },
        );
    }

    /// Asks someone to log in to their account again, which it takes to publish anything.
    fn log_in(&mut self, account: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let modal_action = ModalAction::default();
        self.data.backend_handle.send(MessageToBackend::Login {
            account,
            modal_action: modal_action.clone(),
        });
        crate::modals::generic::show_modal(
            window,
            cx,
            t::login::title().into(),
            t::login::error().into(),
            modal_action,
        );
    }

    // The views

    fn render_preview(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let wings = self.model.read(cx).wings;
        // The wings and ears are wider than the player
        let zoom = if wings || self.ears.worn.is_some() { 0.95 } else { 1.0 };
        let account = self.data.accounts.read(cx).selected_account.clone();
        let has_room = window.viewport_size().height >= HEIGHT_FOR_SLIDERS;
        let (player, toggles, sliders) = self.player.update(cx, |player, cx| {
            player.show_name_of(account.as_ref(), cx);
            let sliders = has_room.then(|| player.render_sliders(cx));
            (player.render_player(zoom, window, cx), player.render_toggles(cx), sliders)
        });
        let part = |id: &'static str, label: &'static str, shows_wings: bool| {
            Button::new(id).label(label).flex_1().selected(wings == shows_wings).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.model.update(cx, |model, _| model.wings = shows_wings);
                    cx.notify();
                },
            ))
        };
        let picked_ears = self.ears.picked().map(|ears| {
            let kind = SharedString::from(t::capes::ears::title());
            (SharedString::from(ears.name().to_owned()), Some(kind), self.ears_actions(ears, cx))
        });
        let (name, by, actions) = picked_ears.unwrap_or_else(|| match &self.worn {
            Some(Worn::Mine(file)) if let Some(cape) = self.saved(file) => {
                let note = (!cape.preview.from_pandora).then(|| t::capes::library::from_elsewhere().into());
                (SharedString::from(cape.name().to_owned()), note, self.library_actions(cape, cx))
            },
            Some(Worn::Community(id)) if let Some(cape) = self.community.find(id) => {
                let by = t::capes::preview::by(&self.author_name(cape, cx)).into();
                (SharedString::from(&cape.name), Some(by), self.community_actions(cape, cx))
            },
            _ => {
                let equipped =
                    matches!(self.worn, Some(Worn::Account(_))) || matches!(self.ears.worn, Some(WornEars::Account(_)));
                let label = if equipped {
                    t::capes::preview::equipped()
                } else {
                    t::capes::preview::none()
                };
                // Reset is still available after taking off the last local item.
                let actions = self.wearer.map(|_| self.wear_row(None, cx)).into_iter().collect();
                (label.into(), None::<SharedString>, actions)
            },
        });

        v_flex()
            .w(PREVIEW_WIDTH)
            .flex_shrink_0()
            .h_full()
            .gap_3()
            .child(player.flex_1().min_h_0().w_full())
            .child(
                v_flex()
                    .text_center()
                    .child(div().text_base().truncate().child(name))
                    .children(by.map(|by| div().text_xs().text_color(muted).child(by))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(part("show-cape", t::capes::editor::parts::cape(), false))
                    .child(part("show-elytra", t::capes::editor::parts::elytra(), true))
                    .children(toggles),
            )
            .child(v_flex().gap_2().children(actions))
            .children(sliders)
    }

    fn wear_row(&self, wear: Option<Button>, cx: &Context<Self>) -> AnyElement {
        let loading = matches!(self.reset, PreviewReset::Loading { keep: None, .. });
        let reset = Button::new("reset-changes")
            .label(t::common::reset())
            .when(self.wearer.is_some(), |button| button.tooltip(t::capes::wear::reset_hint()))
            .disabled(loading || matches!(self.reset, PreviewReset::Restored))
            .loading(loading)
            .on_click(cx.listener(|this, _, window, cx| this.reset_preview(window, cx)));
        let disabled = loading || wear.is_none();
        let wear = wear.unwrap_or_else(|| Button::new("wear-cape").icon(PandoraIcon::Cape));
        h_flex()
            .gap_2()
            .child(reset)
            .child(wear.flex_1().label(t::capes::wear::action()).success().disabled(disabled))
            .into_any_element()
    }

    fn library_actions(&self, cape: &SavedCape, cx: &Context<Self>) -> Vec<AnyElement> {
        let file = cape.file.clone();
        let edit = {
            let (png, name, file) = (cape.png.clone(), SharedString::from(cape.name().to_owned()), file.clone());
            Button::new("edit-cape")
                .label(t::capes::library::edit())
                .icon(PandoraIcon::Brush)
                .flex_1()
                .on_click(move |_, window, cx| {
                    skin_editor_page::open_cape_in_editor(png.clone(), name.clone(), Some(file.clone()), window, cx);
                })
        };
        let publish = community_url().map(|_| {
            let file = file.clone();
            Button::new("publish-cape")
                .label(t::capes::publish::action())
                .icon(PandoraIcon::Upload)
                .w_full()
                .on_click(cx.listener(move |this, _, window, cx| this.ask_to_publish(&file, window, cx)))
        });
        let take_off = Button::new("take-off-cape")
            .label(t::capes::library::take_off())
            .icon(PandoraIcon::EyeOff)
            .flex_1()
            .on_click(cx.listener(|this, _, _, cx| this.take_off(cx)));
        let wear = {
            let file = file.clone();
            Button::new("wear-cape")
                .icon(PandoraIcon::Cape)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(cape) = this.saved(&file) {
                        this.wear_in_game(elsewhere::Item::Cape(cape), window, cx);
                    }
                }))
        };
        let rename = {
            let file = file.clone();
            Button::new("rename-cape")
                .label(t::common::rename())
                .icon(PandoraIcon::Pencil)
                .flex_1()
                .on_click(cx.listener(move |this, _, window, cx| this.rename(file.clone(), window, cx)))
        };
        let delete = Button::new("delete-cape")
            .label(t::capes::library::delete())
            .icon(PandoraIcon::Trash2)
            .flex_1()
            .danger()
            .on_click(cx.listener(move |this, _, window, cx| this.delete(file.clone(), window, cx)));
        let edit = h_flex().gap_2().child(edit).child(take_off).into_any_element();
        let rename = h_flex().gap_2().child(rename).child(delete).into_any_element();
        let publish = publish.map(IntoElement::into_any_element);
        [self.wear_row(Some(wear), cx), edit].into_iter().chain(publish).chain([rename]).collect()
    }

    /// A cape to pick, with room for something in its corner.
    fn render_card(
        &self,
        id: ElementId,
        worn: Worn,
        name: SharedString,
        by: Option<SharedString>,
        view: Option<Entity<CapeView>>,
        corner: Option<Button>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let animated = view.as_ref().is_some_and(|view| view.read(cx).preview().is_animated());
        let is_picked = self.worn.as_ref() == Some(&worn);
        card(id, is_picked, cx)
            .child(
                div()
                    .w(px(crate::cape::VIEW_SIZE.0 as f32))
                    .h(px(crate::cape::VIEW_SIZE.1 as f32))
                    .children(view.clone()),
            )
            .child(caption(is_picked).text_sm().child(name))
            .children(by.map(|by| caption(is_picked).text_xs().text_color(theme.muted_foreground).child(by)))
            .when(animated, |this| {
                let icon = Icon::new(PandoraIcon::Play).size_3().text_color(theme.muted_foreground);
                this.child(icon.absolute().top_2().left_2())
            })
            .children(
                corner.map(|corner| corner.absolute().top_1().right_1().xsmall().ghost().block_mouse_except_scroll()),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.pick(worn.clone(), cx)))
            .on_hover(move |hovered, _, cx| {
                if let Some(view) = &view {
                    view.update(cx, |view, cx| view.play(*hovered, cx));
                }
            })
    }

    /// The capes, and then the ears.
    fn render_library(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_collapsed = InterfaceConfig::get(cx).collapse_capes_in_capes_page;
        let header = section_header("toggle-capes", t::capes::title(), is_collapsed, |cx| {
            let config = InterfaceConfig::get_mut(cx);
            config.collapse_capes_in_capes_page = !config.collapse_capes_in_capes_page;
        });
        let capes = (!is_collapsed).then(|| self.render_capes(cx));
        v_flex()
            .w_full()
            .gap_3()
            .child(header.children(self.library_buttons(cx)))
            .children(capes)
            .child(div().mt_4().child(self.render_ears(cx)))
            .into_any_element()
    }

    fn render_capes(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(capes) = &self.capes else {
            return div().into_any_element();
        };
        if capes.is_empty() {
            return message(t::capes::library::empty(), cx).into_any_element();
        }
        let cards = capes.iter().map(|cape| {
            self.render_card(
                ElementId::Name(format!("cape-{}", cape.file).into()),
                Worn::Mine(cape.file.clone()),
                cape.name().to_owned().into(),
                None,
                self.views.get(&cape.file).cloned(),
                None,
                cx,
            )
        });
        h_flex().w_full().items_start().flex_wrap().gap_2().children(cards).into_any_element()
    }

    fn library_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        vec![
            Button::new("new-cape")
                .label(t::capes::library::new())
                .icon(PandoraIcon::Plus)
                .success()
                .small()
                .on_click(|_, window, cx| skin_editor_page::new_cape_in_editor(window, cx))
                .into_any_element(),
            Button::new("add-cape")
                .label(t::capes::library::add())
                .icon(PandoraIcon::File)
                .small()
                .on_click(cx.listener(|this, _, window, cx| this.choose_files(window, cx)))
                .into_any_element(),
            Button::new("import-cape")
                .label(t::capes::web::action())
                .icon(PandoraIcon::Globe)
                .small()
                .on_click(cx.listener(|this, _, window, cx| {
                    elsewhere::import(false, this.data.backend_handle.clone(), window, cx);
                }))
                .into_any_element(),
            Button::new("browse-minecraft-capes")
                .label(t::capes::library::browse())
                .icon(PandoraIcon::ExternalLink)
                .tooltip(t::capes::library::browse_note())
                .small()
                .on_click(|_, _, cx| cx.open_url(minecraft_capes::GALLERY_PAGE))
                .into_any_element(),
            Button::new("open-capes-folder")
                .label(t::skins::open_folder())
                .icon(PandoraIcon::FolderOpen)
                .small()
                .on_click(|_, window, cx| crate::open_folder(&cape_library::folder(cx), window, cx))
                .into_any_element(),
        ]
    }

    fn show_shelf(&mut self, shelf: Shelf, cx: &mut Context<Self>) {
        self.shelf = shelf;
        if shelf == Shelf::Community && !self.community.was_asked_for() {
            self.search(cx);
        }
        cx.notify();
    }
}

/// The name of a part of the page, which folds it up, with room for buttons after it.
fn section_header(
    id: &'static str,
    title: &'static str,
    is_collapsed: bool,
    toggle: impl Fn(&mut App) + 'static,
) -> Div {
    let chevron = if is_collapsed {
        PandoraIcon::ChevronLeft
    } else {
        PandoraIcon::ChevronDown
    };
    h_flex().flex_wrap().gap_2().child(
        h_flex()
            .id(id)
            .flex_shrink_0()
            .whitespace_nowrap()
            .cursor_pointer()
            .child(title)
            .child(chevron)
            .on_click(move |_, _, cx| toggle(cx)),
    )
}

/// Something to pick.
fn card(id: ElementId, is_picked: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let hover = theme.tokens.button_hover.background;
    v_flex()
        .id(id)
        .relative()
        .w(CARD_WIDTH)
        .p_2()
        .gap_1()
        .items_center()
        .rounded(theme.radius)
        .border_1()
        .cursor_pointer()
        .when_else(
            is_picked,
            |this| this.bg(theme.list_active).border_color(theme.list_active_border),
            |this| {
                this.bg(theme.tokens.button.background)
                    .border_color(theme.input)
                    .hover(move |style| style.bg(hover))
            },
        )
        .when(is_picked, |this| {
            this.child(Icon::new(PandoraIcon::Flag).absolute().right(FLAG_INSET).bottom(FLAG_INSET))
        })
}

/// A line of text at the bottom of a card, which leaves room for the flag if there's one.
fn caption(is_picked: bool) -> Div {
    div()
        .w_full()
        .text_center()
        .truncate()
        .when(is_picked, |this| this.px(FLAG_INSET + px(8.0)))
}

/// Says something where there would be capes.
fn message(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .w_full()
        .py_8()
        .text_center()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn warn(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification((NotificationType::Warning, text.into()), cx);
}

impl Page for CapesPage {
    fn scrollable(&self, _: &App) -> bool {
        false
    }
}

impl Render for CapesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (buttons, capes) = match self.shelf {
            Shelf::Mine => (None, self.render_library(cx)),
            Shelf::Community => (Some(self.community_buttons(cx)), self.render_community(cx)),
        };
        let buttons = buttons.map(|buttons| h_flex().gap_2().flex_wrap().children(buttons));
        let shelves = [
            (Shelf::Mine, t::capes::library::title()),
            (Shelf::Community, t::capes::community::title()),
        ];
        let tabs = community_url().map(|_| {
            TabBar::new("cape-shelves")
                .underline()
                .selected_index((self.shelf == Shelf::Community) as usize)
                .children(shelves.map(|(_, title)| Tab::new().label(title)))
                .on_click(cx.listener(move |this, index: &usize, _, cx| this.show_shelf(shelves[*index].0, cx)))
        });
        file_drop::take_pictures(h_flex(), &self.data, cx.listener(Self::add_files))
            .relative()
            .size_full()
            .p_4()
            .gap_4()
            .overflow_hidden()
            .child(self.render_preview(window, cx))
            .child(
                v_flex().flex_1().min_w_0().h_full().gap_3().children(tabs).children(buttons).child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(div().size_full().child(capes).overflow_y_scrollbar()),
                ),
            )
            .children(file_drop::picture_hint(t::capes::library::drop_hint(), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Part, PreviewReset};
    use gpui::Task;

    #[test]
    fn choosing_a_cape_during_profile_load_still_restores_ears_and_vice_versa() {
        for (first, second) in [(Part::Cape, Part::Ears), (Part::Ears, Part::Cape)] {
            let mut reset = PreviewReset::Loading {
                _task: Task::ready(()),
                keep: None,
            };
            // Picking, renaming or taking off the same item leaves the other part pending.
            reset.changed(first);
            reset.changed(first);
            assert!(matches!(reset, PreviewReset::Loading { keep: Some(part), .. } if part == first));

            reset.changed(second);
            assert!(matches!(reset, PreviewReset::Available));
        }
    }
}
