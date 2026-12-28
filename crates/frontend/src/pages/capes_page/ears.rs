//! Ears, which are worn with a cape or without one. They're only seen by those with MinecraftCapes.

use std::{path::PathBuf, rc::Rc, sync::Arc};

use bridge::{
    capes::{CapeFileError, CapeSource},
    message::{MessageToBackend, SkinDestination},
};
use gpui::{prelude::*, *};
use gpui_component::{
    Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputState},
    notification::Notification,
    v_flex,
};
use image::RgbaImage;
use rustc_hash::FxHashMap;

use super::{
    BACK_YAW, CapesPage, add_dialog, caption, card, dialogs,
    elsewhere::{self, WornThere},
    message, section_header, warn,
};
use crate::{
    cape_library::{self, FoundEars, SavedEars},
    component::{
        ears_view::EarsView,
        player_model::{DEFAULT_YAW, PlayerModelState},
    },
    ears,
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    minecraft_capes,
    modals::rename_instance::open_rename_dialog,
    pages::skin_editor_page,
    skin_editor,
};

pub(super) struct Ears {
    /// All there are, once they've been read.
    saved: Option<Vec<SavedEars>>,
    views: FxHashMap<Arc<str>, Entity<EarsView>>,
    /// The ones on the player in the preview, by their file.
    pub worn: Option<Arc<str>>,
    /// Whether what's said below the preview is about them, rather than the cape.
    pub are_picked: bool,
    face: Arc<RgbaImage>,
    _reading: Task<()>,
}

impl Ears {
    pub fn new() -> Self {
        Self {
            saved: None,
            views: FxHashMap::default(),
            worn: None,
            are_picked: false,
            face: Arc::new(RgbaImage::new(8, 8)),
            _reading: Task::ready(()),
        }
    }

    pub fn find(&self, file: &str) -> Option<&SavedEars> {
        self.saved.iter().flatten().find(|ears| *ears.file == *file)
    }

    /// The ones to say something about below the preview.
    pub fn picked(&self) -> Option<&SavedEars> {
        self.worn.as_ref().filter(|_| self.are_picked).and_then(|file| self.find(file))
    }

    /// Puts all of them on the head of the player with this skin.
    pub fn set_skin(&mut self, skin: &[u8], cx: &mut App) {
        self.face = Arc::new(ears::face(skin));
        for view in self.views.values() {
            view.update(cx, |view, cx| view.set_face(self.face.clone(), cx));
        }
    }
}

impl CapesPage {
    pub(super) fn read_ears(&mut self, cx: &mut Context<Self>) {
        let folder = cape_library::ears_folder(cx);
        let known = self.ears.saved.clone().unwrap_or_default();
        let read = cx.background_executor().spawn(async move { cape_library::read_ears(&folder, &known) });
        self.ears._reading = cx.spawn(async move |this, cx| {
            let saved = read.await;
            _ = this.update(cx, |this, cx| this.set_ears(saved, cx));
        });
    }

    fn set_ears(&mut self, saved: Vec<SavedEars>, cx: &mut Context<Self>) {
        let views = std::mem::take(&mut self.ears.views);
        self.ears.views = saved
            .iter()
            .map(|ears| {
                let known = views.get(&ears.file);
                let known = known.filter(|view| Arc::ptr_eq(view.read(cx).ears(), &ears.preview)).cloned();
                let new = || EarsView::new(ears.preview.clone(), self.ears.face.clone(), cx);
                (ears.file.clone(), known.unwrap_or_else(new))
            })
            .collect();
        self.ears.saved = Some(saved);
        // They may have been changed or deleted
        let worn = self.ears.worn.clone().filter(|file| self.ears.find(file).is_some());
        self.put_on_ears(worn, cx);
    }

    fn put_on_ears(&mut self, worn: Option<Arc<str>>, cx: &mut Context<Self>) {
        self.ears.are_picked &= worn.is_some();
        self.ears.worn = worn;
        let picture = self
            .ears
            .worn
            .as_ref()
            .and_then(|file| self.ears.find(file))
            .map(|ears| ears.preview.clone());
        self.model.update(cx, |model, cx| {
            // They're on top of the player, who has to make room for that
            model.offset = (0.0, if picture.is_some() { 2.0 } else { 0.0 });
            model.ears = picture;
            cx.notify();
        });
        cx.notify();
    }

    /// Puts ears on that were just picked, or takes them off if they already had been.
    fn pick_ears(&mut self, file: Arc<str>, cx: &mut Context<Self>) {
        if self.ears.picked().is_some_and(|picked| picked.file == file) {
            self.put_on_ears(None, cx);
            return;
        }
        self.ears.are_picked = true;
        self.put_on_ears(Some(file), cx);
        self.show_side(DEFAULT_YAW, cx);
    }

    /// Does something to the folder of ears, and puts on those that came of it.
    fn change_ears(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&std::path::Path) -> std::io::Result<Option<Arc<str>>>,
    ) -> bool {
        let result = change(&cape_library::ears_folder(cx));
        self.read_ears(cx);
        match result {
            Ok(Some(worn)) => self.show_ears(worn, cx),
            Ok(None) => {},
            Err(error) => {
                let message = t::skins::editor::save_failed(&error.to_string());
                window.push_notification(Notification::error(message).autohide(false), cx);
                return false;
            },
        }
        true
    }

    /// Wears ears that are still being read.
    pub(super) fn show_ears(&mut self, file: Arc<str>, cx: &mut Context<Self>) {
        self.ears.worn = Some(file);
        self.ears.are_picked = true;
        if InterfaceConfig::get(cx).collapse_ears_in_capes_page {
            InterfaceConfig::get_mut(cx).collapse_ears_in_capes_page = false;
        }
        self.show_side(DEFAULT_YAW, cx);
    }

    pub(super) fn keep_ears(&mut self, name: &str, png: &[u8], window: &mut Window, cx: &mut Context<Self>) {
        let destination = SkinDestination::New { name: name.into() };
        if self.change_ears(window, cx, |folder| cape_library::save(folder, png, &destination).map(Some)) {
            window.push_notification(Notification::success(t::capes::ears::added(name)), cx);
        }
    }

    /// Shows ears from elsewhere, and keeps them once that's confirmed.
    pub(super) fn show_found_ears(&mut self, found: FoundEars, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        show_found(found, window, cx, move |name, png, window, cx| {
            _ = this.update(cx, |this, cx| this.keep_ears(name, png, window, cx));
        });
    }

    fn choose_ears(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t::capes::ears::select().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let read = |path: PathBuf| {
                let found = FoundEars::read(cape_library::name_from(&path), &std::fs::read(&path).ok()?);
                Some(found.ok_or(path))
            };
            let found = cx
                .background_executor()
                .spawn(async move { paths.into_iter().filter_map(read).collect() });
            let found: Vec<_> = found.await;
            _ = this.update_in(cx, |this, window, cx| {
                let (found, others): (Vec<_>, Vec<_>) = found.into_iter().partition(Result::is_ok);
                let mut found: Vec<_> = found.into_iter().flatten().collect();
                if !others.is_empty() {
                    warn(t::capes::ears::none_selected(), window, cx);
                }
                if found.len() == 1
                    && let Some(found) = found.pop()
                {
                    this.show_found_ears(found, window, cx);
                }
                for found in found {
                    this.keep_ears(&found.name, &found.png, window, cx);
                }
            });
        })
        .detach();
    }

    fn rename_ears(&mut self, file: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.ears.find(&file).map(|ears| SharedString::from(ears.name().to_owned())) else {
            return;
        };
        let this = cx.entity();
        open_rename_dialog(name, window, cx, move |name, window, cx| {
            if name.is_empty() {
                return Err(t::capes::publish::name_needed());
            }
            this.update(cx, |this, cx| {
                this.change_ears(window, cx, |folder| cape_library::rename(folder, &file, name).map(Some));
            });
            Ok(())
        });
    }

    fn delete_ears(&mut self, file: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.ears.find(&file).map(|ears| ears.name().to_owned()) else {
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
                    this.change_ears(window, cx, |folder| cape_library::delete(folder, &file).map(|_| None));
                });
            },
        );
    }

    /// What can be done with the ears that are picked.
    pub(super) fn ears_actions(&self, ears: &SavedEars, cx: &Context<Self>) -> Vec<AnyElement> {
        let button = |id: &'static str, label: &'static str, icon: PandoraIcon| Button::new(id).label(label).icon(icon);
        let wear = button("wear-ears", t::capes::wear::action(), PandoraIcon::Cat)
            .w_full()
            .success()
            .on_click(cx.listener({
                let file = ears.file.clone();
                move |this, _, window, cx| this.wear_ears(&file, window, cx)
            }));
        let take_off = button("take-off-ears", t::capes::library::take_off(), PandoraIcon::EyeOff)
            .flex_1()
            .on_click(cx.listener(|this, _, _, cx| this.put_on_ears(None, cx)));
        let rename = button("rename-ears", t::common::rename(), PandoraIcon::Pencil)
            .flex_1()
            .on_click(cx.listener({
                let file = ears.file.clone();
                move |this, _, window, cx| this.rename_ears(file.clone(), window, cx)
            }));
        let delete = button("delete-ears", t::capes::library::delete(), PandoraIcon::Trash2)
            .flex_1()
            .danger()
            .on_click(cx.listener({
                let file = ears.file.clone();
                move |this, _, window, cx| this.delete_ears(file.clone(), window, cx)
            }));
        let edit = button("edit-ears", t::capes::library::edit(), PandoraIcon::Brush).flex_1().on_click({
            let (file, name) = (ears.file.clone(), SharedString::from(ears.name().to_owned()));
            move |_, window, cx| skin_editor_page::open_ears_in_editor(file.clone(), name.clone(), window, cx)
        });
        vec![
            wear.into_any_element(),
            h_flex().gap_2().child(edit).child(take_off).into_any_element(),
            h_flex().gap_2().child(rename).child(delete).into_any_element(),
        ]
    }

    pub(super) fn render_ears(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_collapsed = InterfaceConfig::get(cx).collapse_ears_in_capes_page;
        let header = section_header("toggle-ears", t::capes::ears::title(), is_collapsed, |cx| {
            let config = InterfaceConfig::get_mut(cx);
            config.collapse_ears_in_capes_page = !config.collapse_ears_in_capes_page;
        });
        let new = Button::new("new-ears")
            .label(t::capes::ears::new())
            .icon(PandoraIcon::Plus)
            .success()
            .small()
            .on_click(|_, window, cx| skin_editor_page::new_ears_in_editor(window, cx));
        let add = Button::new("add-ears")
            .label(t::capes::library::add())
            .icon(PandoraIcon::File)
            .small()
            .on_click(cx.listener(|this, _, window, cx| this.choose_ears(window, cx)));
        let import = Button::new("import-ears")
            .label(t::capes::web::action())
            .icon(PandoraIcon::Globe)
            .small()
            .on_click(cx.listener(|this, _, window, cx| {
                elsewhere::import(true, this.data.backend_handle.clone(), window, cx);
            }));
        let open = Button::new("open-ears-folder")
            .label(t::skins::open_folder())
            .icon(PandoraIcon::FolderOpen)
            .small()
            .on_click(|_, window, cx| crate::open_folder(&cape_library::ears_folder(cx), window, cx));
        let ears = self.ears.saved.as_ref().filter(|_| !is_collapsed).map(|saved| {
            if saved.is_empty() {
                return message(t::capes::ears::empty(), cx).into_any_element();
            }
            let cards = saved.iter().map(|ears| {
                let (file, name) = (ears.file.clone(), ears.name().to_owned());
                let id = ElementId::Name(format!("ears-{file}").into());
                let is_picked = self.ears.worn.as_ref() == Some(&file);
                card(id, is_picked, cx)
                    .children(self.ears.views.get(&file).cloned())
                    .child(caption(is_picked).text_sm().child(name))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_ears(file.clone(), cx)))
            });
            h_flex().w_full().items_start().flex_wrap().gap_2().children(cards).into_any_element()
        });
        v_flex()
            .w_full()
            .gap_3()
            .child(header.child(new).child(add).child(import).child(open))
            .children(ears)
    }

    /// Takes ears to MinecraftCapes, which is what shows them in game.
    fn wear_ears(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ears) = self.ears.find(file) else {
            return;
        };
        let title = SharedString::from(t::capes::wear::title(ears.name()));
        let path = cape_library::ears_folder(cx).join(file);
        let face = self.ears.face.clone();
        let asked = self.account(cx).map(|account| {
            let (result, worn) = tokio::sync::oneshot::channel();
            self.data.backend_handle.send(MessageToBackend::FetchCape {
                source: CapeSource::MinecraftCapesEars(account.uuid.simple().to_string().into()),
                result,
            });
            worn
        });
        let dialog = cx.new(|cx| WearDialog {
            path,
            worn: if asked.is_some() {
                WornThere::Loading
            } else {
                WornThere::Unknown
            },
            _asking: cx.spawn(async move |this: WeakEntity<WearDialog>, cx| {
                let Some(asked) = asked else {
                    return;
                };
                let worn = asked.await.unwrap_or(Err(CapeFileError::Unreachable));
                let worn = worn.and_then(|worn| ears::read(&worn.contents).ok_or(CapeFileError::Unreachable));
                _ = this.update(cx, |this, cx| {
                    this.worn = match worn {
                        Ok(ears) => WornThere::Shown(EarsView::new(Arc::new(ears), face, cx).into()),
                        Err(CapeFileError::NotFound) => WornThere::Nothing,
                        Err(CapeFileError::Unreachable) => WornThere::Unknown,
                    };
                    cx.notify();
                });
            }),
        });
        window.open_dialog(cx, move |this, _, _| {
            this.title(title.clone()).w(px(520.0)).child(dialog.clone()).on_ok(|_, _, _| false)
        });
    }
}

struct WearDialog {
    path: PathBuf,
    worn: WornThere,
    _asking: Task<()>,
}

impl Render for WearDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let path = self.path.clone();
        let show = Button::new("show-ears-file")
            .label(t::capes::ears::file())
            .icon(PandoraIcon::File)
            .on_click(move |_, _, cx| cx.reveal_path(&path));
        let site = Button::new("open-minecraft-capes")
            .label(t::capes::ears::site())
            .icon(PandoraIcon::ExternalLink)
            .on_click(|_, _, cx| cx.open_url(minecraft_capes::HOME_PAGE));
        let worn = self.worn.render(ears::VIEW_SIZE, t::capes::ears::nothing(), cx);
        v_flex().gap_4().text_sm().child(t::capes::ears::wear_note()).child(
            h_flex().gap_4().items_start().child(worn).child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .child(elsewhere::get_mod(cx))
                    .child(elsewhere::step(show, t::capes::ears::file_note(), cx))
                    .child(elsewhere::step(site, t::capes::ears::site_note(), cx)),
            ),
        )
    }
}

type OnAdd = Rc<dyn Fn(&str, &[u8], &mut Window, &mut App)>;

struct AddDialog {
    found: FoundEars,
    name: Entity<InputState>,
    /// The player with the ears on, from the front and from behind.
    models: [Entity<PlayerModelState>; 2],
    on_add: OnAdd,
}

/// Shows ears that were found in a file, and adds them under the name they're given once that's
/// confirmed.
pub fn show_found(
    found: FoundEars,
    window: &mut Window,
    cx: &mut App,
    on_add: impl Fn(&str, &[u8], &mut Window, &mut App) + 'static,
) {
    let name = cx.new(|cx| InputState::new(window, cx).default_value(found.name.clone()));
    let input = name.clone();
    let (skin, variant) = skin_editor::wearer(cx);
    let models = [DEFAULT_YAW, BACK_YAW].map(|yaw| {
        let model = PlayerModelState::new(cx, skin.clone(), variant);
        model.update(cx, |model, _| {
            model.yaw = yaw;
            model.ears = Some(found.picture.clone());
            // Closer to the head, which is what this is about
            model.offset = (0.0, 7.0);
        });
        model
    });
    let dialog = cx.new(|_| AddDialog {
        found,
        name,
        models,
        on_add: Rc::new(on_add),
    });
    window.open_dialog(cx, move |this, _, _| {
        let add = dialog.clone();
        this.title(t::capes::ears::add_title())
            .w(px(520.0))
            .child(dialog.clone())
            .on_ok(move |_, window, cx| {
                add.update(cx, |this, cx| this.add(window, cx));
                false
            })
    });
    // Opening it takes the focus
    input.update(cx, |input, cx| input.focus(window, cx));
}

impl AddDialog {
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value();
        let name = match name.trim() {
            "" => &self.found.name,
            name => name,
        };
        window.close_dialog(cx);
        (self.on_add)(name, &self.found.png, window, cx);
    }
}

impl Render for AddDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let labels = [t::capes::ears::front(), t::capes::ears::back()];
        let models = self
            .models
            .iter()
            .zip(labels)
            .map(|(model, label)| add_dialog::view(model, 1.15, label, cx));
        let models = h_flex().gap_3().children(models);
        let add = Button::new("add-found-ears")
            .label(t::capes::ears::confirm())
            .success()
            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx)));
        v_flex()
            .gap_3()
            .text_sm()
            .child(models)
            .child(Input::new(&self.name))
            .child(dialogs::buttons(false, add))
    }
}
