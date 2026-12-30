//! Capes and ears from other websites, and wearing items from here with MinecraftCapes.

use std::{path::PathBuf, sync::Arc};

use bridge::{
    account::Account,
    capes::{
        CapeFileError, CapeSource, MinecraftCapesChange as Change, MinecraftCapesError as WearError,
        MinecraftCapesOutfit, NoCapeSource,
    },
    handle::BackendHandle,
    message::MessageToBackend,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    notification::Notification,
    spinner::Spinner,
    v_flex,
};
use image::RgbaImage;

use super::{
    Added, CapesPage, Part, PreviewReset, Worn,
    dialogs::{buttons, confirm},
    ears::WornEars,
    warn,
};
use crate::{
    cape::{Cape, CapePreview, VIEW_SIZE},
    cape_library::{self, FoundCape, FoundEars, SavedCape, SavedEars},
    component::{cape_view::CapeView, ears_view::EarsView},
    ears,
    entity::account::AccountExt,
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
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
enum WornThere {
    Loading,
    Nothing,
    Shown(AnyView),
    /// It's not known whose it would be, or what they wear.
    Unknown,
}

fn texture_preview(view: &AnyView, (width, height): (u32, u32), label: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    let (width, height) = (px(width as f32), px(height as f32));
    v_flex()
        .flex_shrink_0()
        .w(width)
        .gap_2()
        .items_center()
        .child(h_flex().justify_center().w(width).h(height).bg(theme.muted).child(view.clone()))
        .child(div().text_xs().text_center().text_color(theme.muted_foreground).child(label))
}

fn cape_view(preview: Arc<CapePreview>, cx: &mut App) -> AnyView {
    let view = CapeView::new(preview, cx);
    view.update(cx, |view, cx| view.play(true, cx));
    view.into()
}

pub(super) enum Item<'a> {
    Cape(&'a SavedCape),
    Ears(&'a SavedEars, Arc<RgbaImage>),
}

struct WearDialog {
    page: WeakEntity<CapesPage>,
    account: Option<Account>,
    name: SharedString,
    ears: bool,
    has_overlay: bool,
    reduced: bool,
    upload: Option<Upload>,
    still: bool,
    saving: bool,
    sending: bool,
    error: Option<&'static str>,
    selected: AnyView,
    worn: WornThere,
    _making: Task<()>,
    _asking: Task<()>,
}

#[derive(Default)]
struct OutfitPreview {
    cape: Option<Worn>,
    ears: Option<WornEars>,
}

impl OutfitPreview {
    /// Validate both textures before replacing either part of the preview.
    fn read(outfit: MinecraftCapesOutfit) -> Option<Self> {
        let cape = match outfit.cape {
            Some(png) => {
                let png = if png.starts_with(b"GIF") {
                    cape_library::from_file(&png)?.into()
                } else {
                    Cape::read(&png)?;
                    png
                };
                Some(Worn::Account(png))
            },
            None => None,
        };
        let ears = match outfit.ears {
            Some(png) => Some(WornEars::Account(Arc::new(ears::read(&png)?))),
            None => None,
        };
        Some(Self { cape, ears })
    }
}

impl CapesPage {
    fn restore_preview(&mut self, preview: OutfitPreview, keep: Option<Part>, cx: &mut Context<Self>) {
        self.reset = if keep.is_none() {
            PreviewReset::Restored
        } else {
            PreviewReset::Available
        };
        if keep != Some(Part::Cape) {
            self.is_taken_off = preview.cape.is_none();
            self.wear(preview.cape, cx);
        }
        if keep != Some(Part::Ears) {
            self.put_on_ears(preview.ears, cx);
        }
    }

    pub(super) fn reset_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account) = self.wearer else {
            self.restore_preview(OutfitPreview::default(), None, cx);
            return;
        };
        self.load_outfit(account, true, window, cx);
    }

    pub(super) fn load_outfit(
        &mut self,
        account: uuid::Uuid,
        warn_on_failure: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (result, outfit) = tokio::sync::oneshot::channel();
        self.data
            .backend_handle
            .send(MessageToBackend::GetMinecraftCapesOutfit { account, result });
        let task = cx.spawn_in(window, async move |this, cx| {
            let preview = match outfit.await {
                Ok(Ok(outfit)) => cx.background_executor().spawn(async move { OutfitPreview::read(outfit) }).await,
                _ => None,
            };
            _ = this.update_in(cx, |this, window, cx| {
                let PreviewReset::Loading { keep, .. } = this.reset else {
                    return;
                };
                if this.wearer != Some(account) {
                    return;
                }
                if let Some(preview) = preview {
                    this.restore_preview(preview, keep, cx);
                } else {
                    this.reset = PreviewReset::Available;
                    if warn_on_failure {
                        warn(t::capes::wear::reset_failed(), window, cx);
                    }
                    cx.notify();
                }
            });
        });
        self.reset = PreviewReset::Loading {
            _task: task,
            keep: None,
        };
        cx.notify();
    }

    pub(super) fn wear_in_game(&self, item: Item<'_>, window: &mut Window, cx: &mut Context<Self>) {
        let (name, has_overlay, face, reduced, selected, making) = match item {
            Item::Cape(cape) => {
                let png = cape.png.clone();
                let making = cx
                    .background_executor()
                    .spawn(async move { Cape::read(&png).map(|cape| Upload::new(&cape)) });
                (
                    cape.name(),
                    cape.preview.has_overlay(),
                    None,
                    false,
                    cape_view(cape.preview.clone(), cx),
                    making,
                )
            },
            Item::Ears(ears, face) => {
                let picture = ears.preview.clone();
                let reduced = picture.width() > ears::WIDTH;
                let making = cx.background_executor().spawn(async move { Some(Upload::ears(&picture)) });
                let selected = EarsView::new(ears.preview.clone(), face.clone(), cx);
                (ears.name(), false, Some(face), reduced, selected.into(), making)
            },
        };
        let ears = face.is_some();
        let title = SharedString::from(t::capes::wear::title(name));
        let page = cx.weak_entity();
        let account = self.account(cx);
        let worn = account.as_ref().map(|account| {
            let (result, worn) = tokio::sync::oneshot::channel();
            let source = CapeSource::MinecraftCapes(account.uuid.simple().to_string().into());
            self.data.backend_handle.send(MessageToBackend::FetchCape {
                source: if ears { source.ears() } else { source },
                result,
            });
            worn
        });
        let dialog = cx.new(|cx| WearDialog {
            page,
            account,
            name: name.to_owned().into(),
            ears,
            has_overlay,
            reduced,
            selected,
            upload: None,
            still: false,
            saving: false,
            sending: false,
            error: None,
            worn: if worn.is_some() {
                WornThere::Loading
            } else {
                WornThere::Unknown
            },
            _making: cx.spawn(async move |this: WeakEntity<WearDialog>, cx| {
                let upload = making.await;
                _ = this.update(cx, |this, cx| {
                    if upload.is_none() {
                        this.error = Some(t::capes::wear::prepare_failed());
                    }
                    this.upload = upload;
                    cx.notify();
                });
            }),
            _asking: cx.spawn(async move |this: WeakEntity<WearDialog>, cx| {
                let Some(worn) = worn else { return };
                let worn = worn.await.unwrap_or(Err(CapeFileError::Unreachable));
                let view = if let Some(face) = face {
                    let read = worn.and_then(|worn| ears::read(&worn.contents).ok_or(CapeFileError::Unreachable));
                    read.map(|ears| cx.update(|cx| EarsView::new(Arc::new(ears), face, cx).into()))
                } else {
                    let read = cx
                        .background_executor()
                        .spawn(async move {
                            let cape = Cape::read(&worn?.contents).ok_or(CapeFileError::Unreachable)?;
                            Ok(Arc::new(CapePreview::new(&cape)))
                        })
                        .await;
                    read.map(|cape| cx.update(|cx| cape_view(cape, cx)))
                };
                _ = this.update(cx, |this, cx| {
                    this.worn = match view {
                        Ok(view) => WornThere::Shown(view),
                        Err(CapeFileError::NotFound) => WornThere::Nothing,
                        Err(CapeFileError::Unreachable) => WornThere::Unknown,
                    };
                    cx.notify();
                });
            }),
        });
        window.open_dialog(cx, move |this, _, cx| {
            let busy = dialog.read(cx).sending;
            this.title(title.clone())
                .w(px(520.0))
                .child(dialog.clone())
                .close_button(!busy)
                .keyboard(!busy)
                .overlay_closable(!busy)
                .on_ok(|_, _, _| false)
        });
    }
}

impl WearDialog {
    fn change(&mut self, remove: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        let Some(account) = self.account.as_ref().map(|account| account.uuid) else {
            return;
        };
        let Ok(Some(backend)) = self.page.read_with(cx, |page, cx| {
            page.account(cx)
                .filter(|current| current.uuid == account)
                .map(|_| page.data.backend_handle.clone())
        }) else {
            self.error = Some(t::capes::wear::switched());
            cx.notify();
            return;
        };
        let change = if remove {
            if self.ears {
                Change::RemoveEars
            } else {
                Change::RemoveCape
            }
        } else {
            let Some(upload) = &self.upload else { return };
            upload.change(self.ears, self.still)
        };
        let animated = matches!(change, Change::AnimatedCape(_));
        self.sending = true;
        self.error = None;
        cx.notify();
        let (result, answer) = tokio::sync::oneshot::channel();
        backend.send(MessageToBackend::ChangeMinecraftCapes {
            account,
            change,
            result,
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await.unwrap_or(Err(WearError::Unreachable));
            _ = this.update_in(cx, |this, window, cx| {
                this.sending = false;
                cx.notify();
                match answer {
                    Ok(()) => {
                        window.close_dialog(cx);
                        let message = match (remove, this.ears) {
                            (true, true) => t::capes::wear::removed_ears().to_owned(),
                            (true, false) => t::capes::wear::removed_cape().to_owned(),
                            (false, _) => t::capes::wear::applied(&this.name),
                        };
                        window.push_notification(Notification::success(message), cx);
                    },
                    Err(WearError::NeedsLogin) => {
                        this.error = Some(t::capes::wear::needs_login());
                        _ = this.page.update(cx, |page, cx| page.log_in(account, window, cx));
                    },
                    Err(error) => {
                        this.error = Some(match error {
                            WearError::Verification => t::capes::wear::verification(),
                            WearError::Refused if animated => t::capes::wear::animation_refused(),
                            WearError::Refused => t::capes::wear::refused(),
                            WearError::RateLimited => t::capes::wear::rate_limited(),
                            _ => t::capes::wear::unreachable(),
                        })
                    },
                }
            });
        })
        .detach();
    }

    fn confirm_removal(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account) = &self.account else { return };
        let username = account.username(InterfaceConfig::get(cx).hide_usernames);
        let question = if self.ears {
            t::capes::wear::confirm_ears(&username)
        } else {
            t::capes::wear::confirm_cape(&username)
        };
        let dialog = cx.weak_entity();
        confirm(
            question.into(),
            t::capes::wear::keep_local(),
            t::capes::wear::remove(),
            window,
            cx,
            move |window, cx| {
                _ = dialog.update(cx, |this, cx| this.change(true, window, cx));
            },
        );
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(upload) = &self.upload else { return };
        let (file, extension) = upload.file(self.still);
        let folder = if self.ears {
            cape_library::ears_folder(cx)
        } else {
            cape_library::folder(cx)
        };
        let name = self.name.clone();
        let saved = cx
            .background_executor()
            .spawn(async move { cape_library::save_upload(&folder, &name, &file, extension) });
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
        let (note, size, nothing, apply, remove) = if self.ears {
            (
                t::capes::ears::wear_note(),
                ears::VIEW_SIZE,
                t::capes::ears::nothing(),
                t::capes::wear::apply_ears(),
                t::capes::wear::remove_ears(),
            )
        } else {
            (
                t::capes::wear::note(),
                VIEW_SIZE,
                t::capes::wear::nothing(),
                t::capes::wear::apply_cape(),
                t::capes::wear::remove_cape(),
            )
        };
        let selected = texture_preview(&self.selected, size, t::capes::wear::selected(), cx);
        let current = match &self.worn {
            WornThere::Shown(view) => Some(texture_preview(view, size, t::capes::wear::now(), cx)),
            _ => None,
        };
        let format = self.upload.as_ref().filter(|upload| upload.is_animated()).map(|_| {
            let still = Checkbox::new("wear-first-frame")
                .label(t::capes::wear::still())
                .checked(self.still)
                .disabled(self.sending || self.saving)
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.still = *checked;
                    this.error = None;
                    if let Ok(view) = this.selected.clone().downcast::<CapeView>() {
                        view.update(cx, |view, cx| view.play(!this.still, cx));
                    }
                    cx.notify();
                }));
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(t::capes::wear::premium()))
                .child(still)
        });
        let direct = if let Some(account) = &self.account {
            let username = account.username(InterfaceConfig::get(cx).hide_usernames);
            let apply = Button::new("apply-minecraft-capes")
                .label(apply)
                .icon(PandoraIcon::Upload)
                .success()
                .disabled(self.sending || self.upload.is_none())
                .on_click(cx.listener(|this, _, window, cx| this.change(false, window, cx)));
            let remove = Button::new("remove-minecraft-capes")
                .label(remove)
                .small()
                .ghost()
                .disabled(self.sending)
                .on_click(cx.listener(|this, _, window, cx| this.confirm_removal(window, cx)));
            let status = match self.worn {
                WornThere::Nothing => Some(nothing),
                WornThere::Unknown => Some(t::capes::wear::unknown()),
                _ => None,
            };
            v_flex()
                .gap_2()
                .child(t::capes::wear::account(&username))
                .children(status.map(|label| div().text_xs().text_color(muted).child(label)))
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(apply)
                        .when(!matches!(self.worn, WornThere::Nothing | WornThere::Loading), |row| row.child(remove))
                        .when(self.sending || matches!(self.worn, WornThere::Loading), |row| row.child(Spinner::new())),
                )
        } else {
            v_flex().child(t::capes::wear::offline())
        };
        let notes = [
            self.has_overlay.then(t::capes::wear::overlay),
            self.upload
                .as_ref()
                .is_some_and(|upload| upload.is_faster && !self.still)
                .then(t::capes::wear::faster),
            self.reduced.then(t::capes::wear::reduced),
        ];
        let get_mod = Button::new("get-minecraft-capes")
            .small()
            .label(t::capes::wear::get_mod())
            .icon(PandoraIcon::Download)
            .disabled(self.sending)
            .tooltip(t::capes::wear::get_mod_note())
            .on_click(|_, window, cx| {
                window.close_dialog(cx);
                let page = PageType::ModrinthProject {
                    project_id: minecraft_capes::MOD.into(),
                    project_title: minecraft_capes::MOD_NAME.into(),
                    install_for: None,
                };
                crate::root::switch_page(page, &[PageType::Capes], window, cx);
            });
        let save = Button::new("save-upload")
            .small()
            .label(t::capes::wear::save())
            .icon(PandoraIcon::File)
            .tooltip(t::capes::wear::save_note())
            .loading(self.saving)
            .disabled(self.saving || self.upload.is_none())
            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
        let website = Button::new("open-upload-page")
            .small()
            .label(t::capes::wear::upload())
            .icon(PandoraIcon::ExternalLink)
            .tooltip(t::capes::wear::upload_note())
            .on_click(|_, _, cx| cx.open_url(minecraft_capes::UPLOAD_PAGE));
        v_flex()
            .gap_4()
            .text_sm()
            .child(note)
            .child(
                h_flex().gap_4().items_start().children(current).child(selected).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .children(format)
                        .child(direct)
                        .children(notes.into_iter().flatten().map(|note| div().text_xs().text_color(muted).child(note)))
                        .children(self.error.map(|error| div().text_color(cx.theme().danger).child(error))),
                ),
            )
            .child(h_flex().gap_2().flex_wrap().child(get_mod).child(save).child(website))
    }
}

#[cfg(test)]
mod tests {
    use super::{MinecraftCapesOutfit, OutfitPreview, Worn, WornEars};
    use schema::unique_bytes::UniqueBytes;

    const CAPE: &[u8] = include_bytes!("../../../../../assets/capes/ember-keep.png");
    const EARS: &[u8] = include_bytes!("../../../../../assets/ears/cat.png");

    #[test]
    fn reset_uses_only_the_textures_equipped_on_the_account() {
        for cape in [None, Some(CAPE)] {
            for ears in [None, Some(EARS)] {
                let preview = OutfitPreview::read(MinecraftCapesOutfit {
                    cape: cape.map(UniqueBytes::new),
                    ears: ears.map(UniqueBytes::new),
                })
                .unwrap();
                assert!(preview.cape == cape.map(|png| Worn::Account(UniqueBytes::new(png))));
                match (preview.ears, ears) {
                    (Some(WornEars::Account(image)), Some(png)) => assert_eq!(*image, crate::ears::read(png).unwrap()),
                    (None, None) => {},
                    _ => panic!("unexpected ears in the preview"),
                }
            }
        }
    }

    #[test]
    fn reset_rejects_the_whole_outfit_if_one_texture_is_broken() {
        for (cape, ears) in [(CAPE, &b"broken"[..]), (&b"broken"[..], EARS)] {
            assert!(
                OutfitPreview::read(MinecraftCapesOutfit {
                    cape: Some(UniqueBytes::new(cape)),
                    ears: Some(UniqueBytes::new(ears)),
                })
                .is_none()
            );
        }
    }
}
