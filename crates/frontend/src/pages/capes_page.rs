//! The capes that were made here, and those the community has published.

use std::{path::PathBuf, sync::Arc};

use bridge::{
    account::Account,
    capes::community_url,
    message::{AccountSkinResult, MessageToBackend, SkinDestination},
    modal_action::ModalAction,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, Selectable, Sizable, WindowExt,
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
    cape_library::{self, FoundCape, LastSaved, SavedCape},
    component::{
        cape_view::CapeView,
        file_drop,
        player_model::{DEFAULT_YAW, PlayerModel, PlayerModelState},
    },
    entity::DataEntities,
    icon::PandoraIcon,
    minecraft_capes,
    modals::rename_instance::open_rename_dialog,
    pages::{page::Page, skin_editor_page},
    skin_editor,
};

pub mod add_dialog;
mod community;
mod dialogs;
mod elsewhere;

use community::Community;

/// Capes are on the back, so that's the side that's shown.
const BACK_YAW: f64 = DEFAULT_YAW - 180.0;
const PREVIEW_WIDTH: Pixels = px(260.0);
const CARD_WIDTH: Pixels = px(128.0);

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
}

#[derive(Clone, Copy)]
struct TurningPlayer;

impl Render for TurningPlayer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

pub struct CapesPage {
    data: DataEntities,
    shelf: Shelf,
    model: Entity<PlayerModelState>,
    /// Where the mouse was last while it's turning the player.
    turning: Option<Point<Pixels>>,
    worn: Option<Worn>,

    /// The library, once it's been read.
    capes: Option<Vec<SavedCape>>,
    views: FxHashMap<Arc<str>, Entity<CapeView>>,
    _reading: Task<()>,

    community: Community,
    /// The account whose skin the player has.
    wearer: Option<Uuid>,
    _loading_skin: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl CapesPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cape_library::add_defaults(cx);
        let (skin, variant) = skin_editor::wearer(cx);
        let model = PlayerModelState::new(cx, skin, variant);
        model.update(cx, |model, _| model.yaw = BACK_YAW);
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
                }
            }),
            cx.observe_global::<LastSaved>(|this, cx| this.show_last_saved(cx)),
            cx.observe(&data.accounts, |this, _, cx| this.dress_as_account(cx)),
        ];
        let mut this = Self {
            data: data.clone(),
            shelf: Shelf::Mine,
            model,
            turning: None,
            worn: None,
            capes: None,
            views: FxHashMap::default(),
            _reading: Task::ready(()),
            community: Community::new(search),
            wearer: None,
            _loading_skin: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.show_last_saved(cx);
        this.dress_as_account(cx);
        this
    }

    /// The account that things are published as, which has to be a real one.
    fn account(&self, cx: &App) -> Option<Account> {
        self.data.accounts.read(cx).selected_account.clone().filter(|account| !account.offline)
    }

    /// Gives the player in the preview the skin of the selected account.
    fn dress_as_account(&mut self, cx: &mut Context<Self>) {
        let account = self.account(cx).map(|account| account.uuid);
        if self.wearer == account {
            return;
        }
        self.wearer = account;
        let Some(account) = account else {
            self.dress(None, cx);
            return;
        };
        let (result, skin) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetAccountSkin { account, result });
        self._loading_skin = cx.spawn(async move |this, cx| {
            if let Ok(AccountSkinResult::Success { skin, variant }) = skin.await {
                _ = this.update(cx, |this, cx| this.dress(skin.map(|skin| (skin, variant)), cx));
            }
        });
    }

    fn dress(&mut self, wearer: Option<(UniqueBytes, schema::minecraft_profile::SkinVariant)>, cx: &mut Context<Self>) {
        skin_editor::set_wearer(wearer, cx);
        let (skin, variant) = skin_editor::wearer(cx);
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
        if let Some(file) = cx.try_global::<LastSaved>().and_then(|saved| saved.0.clone()) {
            self.worn = Some(Worn::Mine(file));
        }
        self.read_library(cx);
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
        self.capes = Some(capes);

        // The one that's worn may have been changed or deleted
        let worn = match &self.worn {
            Some(Worn::Community(_)) => return cx.notify(),
            Some(Worn::Mine(file)) if self.saved(file).is_some() => Some(file.clone()),
            _ => self.capes.iter().flatten().next().map(|newest| newest.file.clone()),
        };
        self.wear(worn.map(Worn::Mine), cx);
    }

    fn saved(&self, file: &str) -> Option<&SavedCape> {
        self.capes.iter().flatten().find(|cape| *cape.file == *file)
    }

    fn worn_cape(&self) -> Option<UniqueBytes> {
        match self.worn.as_ref()? {
            Worn::Mine(file) => self.saved(file).map(|cape| cape.png.clone()),
            Worn::Community(id) => self.community.picture(id).map(|picture| picture.png.clone()),
        }
    }

    fn wear(&mut self, worn: Option<Worn>, cx: &mut Context<Self>) {
        self.worn = worn;
        let cape = self.worn_cape();
        self.model.update(cx, |model, cx| {
            model.cape = cape;
            cx.notify();
        });
        cx.notify();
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
                    self.worn = Some(Worn::Mine(worn));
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

    /// Adds capes to the library, after showing what it is if there's only one. Other pictures are
    /// something to make a cape of, which is done in the editor.
    fn add_files(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let paths = paths.to_vec();
        let read = cx.background_executor().spawn(async move {
            let read = |path: PathBuf| {
                let bytes = std::fs::read(&path).ok()?;
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                Some(FoundCape::read(name, bytes))
            };
            paths.into_iter().filter_map(read).collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let mut files = read.await;
            _ = this.update_in(cx, |this, window, cx| {
                if let [Ok(_)] = files.as_slice()
                    && let Some(Ok(found)) = files.pop()
                {
                    this.show_found(found, window, cx);
                    return;
                }
                let mut picture = None;
                for file in files {
                    match file {
                        Ok(found) => {
                            this.shelf = Shelf::Mine;
                            this.keep(&found.name, &found.png, window, cx);
                        },
                        Err(other) => _ = picture.get_or_insert(other),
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

    fn turn(&mut self, event: &DragMoveEvent<TurningPlayer>, window: &mut Window, cx: &mut Context<Self>) {
        if cx.active_drag_cursor_style() != Some(CursorStyle::ClosedHand) {
            cx.set_active_drag_cursor_style(CursorStyle::ClosedHand, window);
        }
        let position = event.event.position;
        if let Some(last) = self.turning.replace(position) {
            self.model.update(cx, |model, cx| {
                let yaw = model.yaw + (position.x - last.x).to_f64() * 0.5;
                model.yaw = (yaw + 180.0).rem_euclid(360.0) - 180.0;
                model.pitch = (model.pitch + (position.y - last.y).to_f64() * 0.5).clamp(-90.0, 90.0);
                cx.notify();
            });
        }
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let wings = self.model.read(cx).wings;
        // The wings are wider than the player
        let zoom = if wings { 0.95 } else { 1.15 };
        let part = |id: &'static str, label: &'static str, shows_wings: bool| {
            Button::new(id)
                .label(label)
                .small()
                .flex_1()
                .selected(wings == shows_wings)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.model.update(cx, |model, _| model.wings = shows_wings);
                    cx.notify();
                }))
        };
        let (name, by, actions) = match &self.worn {
            Some(Worn::Mine(file)) if let Some(cape) = self.saved(file) => {
                let note = (!cape.preview.from_pandora).then(|| t::capes::library::from_elsewhere().into());
                (SharedString::from(cape.name().to_owned()), note, self.library_actions(cape, cx))
            },
            Some(Worn::Community(id)) if let Some(cape) = self.community.find(id) => {
                let by = t::capes::preview::by(&self.author_name(cape, cx)).into();
                (SharedString::from(&cape.name), Some(by), self.community_actions(cape, cx))
            },
            _ => (t::capes::preview::none().into(), None::<SharedString>, Vec::new()),
        };

        v_flex()
            .w(PREVIEW_WIDTH)
            .flex_shrink_0()
            .h_full()
            .gap_3()
            .child(
                div()
                    .id("cape-preview")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .cursor_grab()
                    .child(PlayerModel::new(&self.model).fill().zoom(zoom).hidden_parts(Vec::new()))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, _| this.turning = None))
                    .on_drag(TurningPlayer, |_, _, _, cx| cx.new(|_| TurningPlayer))
                    .on_drag_move(cx.listener(Self::turn)),
            )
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
                    .child(part("show-elytra", t::capes::editor::parts::elytra(), true)),
            )
            .child(v_flex().gap_2().children(actions))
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
                .flex_1()
                .on_click(cx.listener(move |this, _, window, cx| this.ask_to_publish(&file, window, cx)))
        });
        let wear = {
            let file = file.clone();
            Button::new("wear-cape")
                .label(t::capes::wear::action())
                .icon(PandoraIcon::Cape)
                .w_full()
                .success()
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(cape) = this.saved(&file) {
                        let account = this.account(cx).map(|account| account.uuid);
                        elsewhere::wear(cape, account, &this.data.backend_handle, window, cx);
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
        vec![
            wear.into_any_element(),
            h_flex().gap_2().child(edit).children(publish).into_any_element(),
            h_flex().gap_2().child(rename).child(delete).into_any_element(),
        ]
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
        let selected = self.worn.as_ref() == Some(&worn);
        let animated = view.as_ref().is_some_and(|view| view.read(cx).preview().is_animated());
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
                selected,
                |this| this.bg(theme.list_active).border_color(theme.list_active_border),
                |this| {
                    this.bg(theme.tokens.button.background)
                        .border_color(theme.input)
                        .hover(move |style| style.bg(hover))
                },
            )
            .child(
                div()
                    .w(px(crate::cape::VIEW_SIZE.0 as f32))
                    .h(px(crate::cape::VIEW_SIZE.1 as f32))
                    .children(view.clone()),
            )
            .child(div().w_full().text_center().text_sm().truncate().child(name))
            .children(by.map(|by| {
                let muted = theme.muted_foreground;
                div().w_full().text_center().text_xs().text_color(muted).truncate().child(by)
            }))
            .when(animated, |this| {
                let icon = Icon::new(PandoraIcon::Play).size_3().text_color(theme.muted_foreground);
                this.child(icon.absolute().top_2().left_2())
            })
            .children(
                corner.map(|corner| corner.absolute().top_1().right_1().xsmall().ghost().block_mouse_except_scroll()),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.wear(Some(worn.clone()), cx)))
            .on_hover(move |hovered, _, cx| {
                if let Some(view) = &view {
                    view.update(cx, |view, cx| view.play(*hovered, cx));
                }
            })
    }

    fn render_library(&self, cx: &mut Context<Self>) -> AnyElement {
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
                    elsewhere::import(this.data.backend_handle.clone(), window, cx);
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
    fn controls(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }

    fn scrollable(&self, _: &App) -> bool {
        false
    }
}

impl Render for CapesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (buttons, capes) = match self.shelf {
            Shelf::Mine => (self.library_buttons(cx), self.render_library(cx)),
            Shelf::Community => (self.community_buttons(cx), self.render_community(cx)),
        };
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
            .child(self.render_preview(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap_3()
                    .children(tabs)
                    .child(h_flex().gap_2().flex_wrap().children(buttons))
                    .child(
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
