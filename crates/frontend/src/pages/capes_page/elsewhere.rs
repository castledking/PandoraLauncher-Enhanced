//! Capes and ears from other websites, and wearing the capes from here with MinecraftCapes.

use std::{path::PathBuf, sync::Arc};

use bridge::{
    capes::{CapeFileError, CapeSource, NoCapeSource},
    handle::BackendHandle,
    message::MessageToBackend,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    notification::Notification,
    spinner::Spinner,
    v_flex,
};
use uuid::Uuid;

use super::{Added, CapesPage, dialogs::buttons};
use crate::{
    cape::{Cape, CapePreview, VIEW_SIZE},
    cape_library::{self, FoundCape, FoundEars, SavedCape},
    component::cape_view::CapeView,
    icon::PandoraIcon,
    minecraft_capes::{self, Upload},
    pages::skin_editor_page,
    ui::PageType,
};

/// Gets a cape or ears by their link or by who wears them.
struct ImportDialog {
    /// Whether it's ears that are wanted.
    ears: bool,
    page: WeakEntity<CapesPage>,
    backend: BackendHandle,
    link: Entity<InputState>,
    loading: bool,
    error: Option<&'static str>,
    _subscription: Subscription,
}

pub(super) fn import(ears: bool, backend: BackendHandle, window: &mut Window, cx: &mut Context<CapesPage>) {
    let page = cx.entity().downgrade();
    let link = cx.new(|cx| InputState::new(window, cx).placeholder(t::capes::web::placeholder()));
    let input = link.clone();
    let dialog = cx.new(|cx| ImportDialog {
        ears,
        page,
        backend,
        _subscription: cx.subscribe(&link, |this: &mut ImportDialog, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.error = None;
                cx.notify();
            }
        }),
        link,
        loading: false,
        error: None,
    });
    window.open_dialog(cx, move |this, _, _| {
        let import = dialog.clone();
        this.title(t::capes::web::title()).child(dialog.clone()).on_ok(move |_, window, cx| {
            import.update(cx, |this, cx| this.import(window, cx));
            false
        })
    });
    // Opening it takes the focus
    input.update(cx, |input, cx| input.focus(window, cx));
}

impl ImportDialog {
    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        cx.notify();
        let source = match CapeSource::parse(&self.link.read(cx).value()) {
            Ok(source) if self.ears => source.ears(),
            Ok(source) => source,
            Err(error) => {
                self.error = Some(match error {
                    NoCapeSource::Gallery => t::capes::web::gallery(),
                    NoCapeSource::Unknown => t::capes::web::unknown(),
                });
                return;
            },
        };
        self.loading = true;
        self.error = None;
        let ears = self.ears;
        let (result, file) = tokio::sync::oneshot::channel();
        self.backend.send(MessageToBackend::FetchCape { source, result });
        cx.spawn_in(window, async move |this, cx| {
            let file = file.await.unwrap_or(Err(CapeFileError::Unreachable));
            let read = cx.background_executor().spawn(async move {
                let file = file?;
                let name = file.name.map(|name| name.to_string());
                if let Some(ears) = FoundEars::read(name.clone(), &file.contents) {
                    return Ok(Added::Ears(ears));
                }
                if ears || image::guess_format(&file.contents).is_err() {
                    return Err(CapeFileError::NotFound);
                }
                Ok(match FoundCape::read(name, file.contents.to_vec()) {
                    Ok(cape) => Added::Cape(cape),
                    Err((name, picture)) => Added::Picture(name, picture),
                })
            });
            let read = read.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                cx.notify();
                match read {
                    Ok(file) => {
                        window.close_dialog(cx);
                        match file {
                            Added::Cape(found) => {
                                _ = this.page.update(cx, |page, cx| page.show_found(found, window, cx));
                            },
                            Added::Ears(found) => {
                                _ = this.page.update(cx, |page, cx| page.show_found_ears(found, window, cx));
                            },
                            Added::Picture(name, picture) => {
                                skin_editor_page::make_cape_of(name.into(), picture, window, cx);
                            },
                        }
                    },
                    Err(CapeFileError::NotFound) if ears => this.error = Some(t::capes::ears::web_not_found()),
                    Err(CapeFileError::NotFound) => this.error = Some(t::capes::web::not_found()),
                    Err(CapeFileError::Unreachable) => this.error = Some(t::capes::web::unreachable()),
                }
            });
        })
        .detach();
    }
}

impl Render for ImportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let import = Button::new("import-from-web")
            .label(t::capes::web::import())
            .icon(PandoraIcon::Download)
            .success()
            .on_click(cx.listener(|this, _, window, cx| this.import(window, cx)));
        let note = if self.ears {
            t::capes::ears::web_note()
        } else {
            t::capes::web::note()
        };
        v_flex()
            .gap_3()
            .text_sm()
            .child(Input::new(&self.link))
            .child(div().text_color(cx.theme().muted_foreground).child(note))
            .children(self.error.map(|error| div().text_color(cx.theme().danger).child(error)))
            .child(buttons(self.loading, import))
    }
}

/// What a player wears on MinecraftCapes.
pub(super) enum WornThere {
    Loading,
    Nothing,
    Shown(AnyView),
    /// It's not known whose it would be, or what they wear.
    Unknown,
}

impl WornThere {
    /// Shows it as large as this, or says that there's nothing.
    pub fn render(&self, (width, height): (u32, u32), nothing: &'static str, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (view, label) = match self {
            Self::Loading => (Some(Spinner::new().into_any_element()), t::capes::wear::now()),
            Self::Shown(view) => (Some(view.clone().into_any_element()), t::capes::wear::now()),
            Self::Nothing => (None, nothing),
            Self::Unknown => (None, t::capes::wear::unknown()),
        };
        let (width, height) = (px(width as f32), px(height as f32));
        v_flex()
            .flex_shrink_0()
            .w(width + px(24.0))
            .gap_2()
            .items_center()
            .child(h_flex().justify_center().w(width).h(height).bg(theme.muted).children(view))
            .child(div().text_xs().text_center().text_color(theme.muted_foreground).child(label))
    }
}

/// Something to do for wearing what's from here there.
pub(super) fn step(button: Button, note: &'static str, cx: &App) -> Div {
    v_flex()
        .gap_1()
        .child(h_flex().child(button.small()))
        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(note))
}

pub(super) fn get_mod(cx: &App) -> Div {
    let button = Button::new("get-minecraft-capes")
        .label(t::capes::wear::get_mod())
        .icon(PandoraIcon::Download)
        .on_click(|_, window, cx| {
            window.close_dialog(cx);
            let page = PageType::ModrinthProject {
                project_id: minecraft_capes::MOD.into(),
                project_title: minecraft_capes::MOD_NAME.into(),
                install_for: None,
            };
            crate::root::switch_page(page, &[PageType::Capes], window, cx);
        });
    step(button, t::capes::wear::get_mod_note(), cx)
}

/// Takes a cape to MinecraftCapes, which is what shows it in game.
struct WearDialog {
    name: SharedString,
    folder: Arc<std::path::Path>,
    has_overlay: bool,
    /// What there is to upload, once it's been made.
    upload: Option<Arc<Upload>>,
    saving: bool,
    worn: WornThere,
    _making: Task<()>,
    _asking: Task<()>,
}

pub(super) fn wear(
    cape: &SavedCape,
    account: Option<Uuid>,
    backend: &BackendHandle,
    window: &mut Window,
    cx: &mut Context<CapesPage>,
) {
    let name = SharedString::from(cape.name().to_owned());
    let title = SharedString::from(t::capes::wear::title(&name));
    let (png, folder) = (cape.png.clone(), cape_library::folder(cx));
    let worn = account.map(|account| {
        let (result, worn) = tokio::sync::oneshot::channel();
        backend.send(MessageToBackend::FetchCape {
            source: CapeSource::MinecraftCapes(account.simple().to_string().into()),
            result,
        });
        worn
    });
    let dialog = cx.new(|cx| WearDialog {
        name,
        folder,
        has_overlay: cape.preview.has_overlay(),
        upload: None,
        saving: false,
        worn: if worn.is_some() {
            WornThere::Loading
        } else {
            WornThere::Unknown
        },
        _making: cx.spawn(async move |this: WeakEntity<WearDialog>, cx| {
            let made = cx
                .background_executor()
                .spawn(async move { Cape::read(&png).map(|cape| Upload::new(&cape)) });
            let made = made.await;
            _ = this.update(cx, |this, cx| {
                this.upload = made.map(Arc::new);
                cx.notify();
            });
        }),
        _asking: cx.spawn(async move |this: WeakEntity<WearDialog>, cx| {
            let Some(worn) = worn else {
                return;
            };
            let worn = worn.await.unwrap_or(Err(CapeFileError::Unreachable));
            let read = cx.background_executor().spawn(async move {
                let cape = Cape::read(&worn?.contents).ok_or(CapeFileError::Unreachable)?;
                Ok(Arc::new(CapePreview::new(&cape)))
            });
            let read = read.await;
            _ = this.update(cx, |this, cx| {
                this.worn = match read {
                    Ok(cape) => {
                        let view = CapeView::new(cape, cx);
                        view.update(cx, |view, cx| view.play(true, cx));
                        WornThere::Shown(view.into())
                    },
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

impl WearDialog {
    /// Saves what there is to upload, and shows where it is.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(upload) = self.upload.clone() else {
            return;
        };
        let (folder, name) = (self.folder.clone(), self.name.clone());
        let saved = cx
            .background_executor()
            .spawn(async move { cape_library::save_upload(&folder, &name, &upload.file, upload.extension) });
        self.saving = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let saved: std::io::Result<PathBuf> = saved.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                cx.notify();
                match saved {
                    Ok(path) => cx.reveal_path(&path),
                    Err(error) => {
                        let message = t::skins::editor::save_failed(&error.to_string());
                        window.push_notification(Notification::error(message).autohide(false), cx);
                    },
                }
            });
        })
        .detach();
    }
}

impl Render for WearDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let save = Button::new("save-upload")
            .label(t::capes::wear::save())
            .icon(PandoraIcon::File)
            .loading(self.saving)
            .disabled(self.saving || self.upload.is_none())
            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
        let upload = Button::new("open-upload-page")
            .label(t::capes::wear::upload())
            .icon(PandoraIcon::ExternalLink)
            .on_click(|_, _, cx| cx.open_url(minecraft_capes::UPLOAD_PAGE));
        let worn = self.worn.render(VIEW_SIZE, t::capes::wear::nothing(), cx);
        let is_faster = self.upload.as_ref().is_some_and(|upload| upload.is_faster);
        let notes = [
            self.has_overlay.then(t::capes::wear::overlay),
            is_faster.then(t::capes::wear::faster),
        ];

        v_flex().gap_4().text_sm().child(t::capes::wear::note()).child(
            h_flex().gap_4().items_start().child(worn).child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .child(get_mod(cx))
                    .child(step(save, t::capes::wear::save_note(), cx))
                    .children(notes.into_iter().flatten().map(|note| div().text_xs().text_color(muted).child(note)))
                    .child(step(upload, t::capes::wear::upload_note(), cx)),
            ),
        )
    }
}
