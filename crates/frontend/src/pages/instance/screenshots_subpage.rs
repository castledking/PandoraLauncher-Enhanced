use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::Arc,
};

use bridge::{
    handle::BackendHandle,
    horizon::{FolderRequest, FolderResponse},
    instance::{InstanceID, InstanceScreenshotSummary},
    message::{BridgeDataLoadState, MessageToBackend},
    serial::AtomicOptionSerial,
    storage::format_size,
};
use chrono::{DateTime, Local, NaiveDateTime};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Colorize, Disableable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement,
    spinner::Spinner,
    tab::{Tab, TabBar},
    v_flex,
};
use parking_lot::Mutex;
use rustc_hash::FxHashSet;
use schema::unique_bytes::UniqueBytes;

use crate::{
    entity::{DataEntities, horizon, instance::InstanceEntry},
    icon::PandoraIcon,
    interface_config::{InterfaceConfig, ScreenshotSort},
    png_render_cache,
};

/// Where the screenshots shown are from.
enum Source {
    Instance {
        id: InstanceID,
        state: BridgeDataLoadState,
        serial: AtomicOptionSerial,
    },
    /// One of Horizon's instances, by its folder.
    Horizon {
        home: Arc<Path>,
        data: DataEntities,
    },
}

pub struct InstanceScreenshotsSubpage {
    source: Source,
    screenshots: Entity<Option<Arc<[InstanceScreenshotSummary]>>>,
    backend_handle: BackendHandle,
    load_task: Task<()>,
    thumbs: HashMap<Arc<Path>, LoadedThumbnail>,
    thumb_queue: VecDeque<InstanceScreenshotSummary>,
    thumb_task: Option<Task<()>>,
    search_state: Entity<InputState>,
    search_query: String,
    listed: Arc<[InstanceScreenshotSummary]>,
    scroll: UniformListScrollHandle,
    selected: Option<InstanceScreenshotSummary>,
    expanded: bool,
    full_image: Option<(Arc<RenderImage>, u32, u32)>,
    full_task: Option<Task<()>>,
    confirming_delete: Arc<Mutex<FxHashSet<Arc<Path>>>>,
}

struct LoadedThumbnail {
    summary: InstanceScreenshotSummary,
    image: Option<UniqueBytes>,
}

impl InstanceScreenshotsSubpage {
    pub fn new(
        instance: &Entity<InstanceEntry>,
        data: &DataEntities,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        cx.observe(instance, |_, _, cx| {
            cx.notify();
        })
        .detach();
        let instance = instance.read(cx);
        let source = Source::Instance {
            id: instance.id,
            state: instance.screenshots_state.clone(),
            serial: AtomicOptionSerial::default(),
        };
        let screenshots = instance.screenshots.clone();
        Self::with_source(source, screenshots, data, window, cx)
    }

    pub fn for_horizon(home: Arc<Path>, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let screenshots = cx.new(|_| None);
        let source = Source::Horizon {
            home,
            data: data.clone(),
        };
        let mut this = Self::with_source(source, screenshots, data, window, cx);
        this.reload(cx);
        cx.subscribe(&data.horizon, |this, _, horizon::FolderChanged(changed), cx| {
            if matches!(&this.source, Source::Horizon { home, .. } if **home == **changed) {
                this.reload(cx);
            }
        })
        .detach();
        // The game took more while it had the screen
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.reload(cx);
            }
        })
        .detach();
        this
    }

    /// Reads the folder of a Horizon instance again. Nothing watches those.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let Source::Horizon { home, .. } = &self.source else {
            return;
        };
        let answer = horizon::ask_folder(&self.backend_handle, home.clone(), FolderRequest::Screenshots);
        let screenshots = self.screenshots.clone();
        self.load_task = cx.spawn(async move |_, cx| {
            let found = match answer.await {
                Ok(FolderResponse::Screenshots(found)) => found,
                _ => Arc::from([]),
            };
            screenshots.update(cx, |screenshots, cx| {
                if screenshots.as_ref() != Some(&found) {
                    *screenshots = Some(found);
                    cx.notify();
                }
            });
        });
    }

    fn delete(&mut self, path: Arc<Path>, window: &mut Window, cx: &mut Context<Self>) {
        match &self.source {
            Source::Instance { id, .. } => {
                self.backend_handle.send(MessageToBackend::DeleteScreenshots { id: *id, path });
            },
            Source::Horizon { home, data } => {
                let request = FolderRequest::DeleteScreenshot(path);
                horizon::change_folder(data, home, request, window, cx);
            },
        }
    }

    fn with_source(
        source: Source,
        screenshots: Entity<Option<Arc<[InstanceScreenshotSummary]>>>,
        data: &DataEntities,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_state = cx.new(|cx| InputState::new(window, cx).placeholder(t::common::search()));
        cx.subscribe(&search_state, Self::on_search).detach();

        cx.observe(&screenshots, |this, _, cx| {
            this.refresh(cx);
        })
        .detach();

        cx.on_release(Self::clear_preview).detach();

        let mut this = Self {
            source,
            screenshots,
            backend_handle: data.backend_handle.clone(),
            load_task: Task::ready(()),
            thumbs: HashMap::new(),
            thumb_queue: VecDeque::new(),
            thumb_task: None,
            search_state,
            search_query: String::new(),
            listed: Arc::from([]),
            scroll: UniformListScrollHandle::new(),
            selected: None,
            expanded: false,
            full_image: None,
            full_task: None,
            confirming_delete: Default::default(),
        };

        this.refresh(cx);
        this
    }

    fn on_search(&mut self, entity: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>) {
        if let InputEvent::Change = event {
            self.search_query = entity.read(cx).value().to_lowercase();
            self.refresh(cx);
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let all = self.screenshots.read(cx).clone().unwrap_or_default();
        let config = InterfaceConfig::get(cx);
        let list = config.screenshot_list;
        self.listed = sorted_matches(&all, &self.search_query, config.screenshot_sort).into();
        let selected = self.selected.as_ref().and_then(|old| self.listed.iter().find(|s| s.path == old.path));
        if selected.is_none() {
            self.expanded = false;
        }
        let next = selected.or_else(|| if list { self.listed.first() } else { None }).cloned();
        if next != self.selected {
            self.clear_preview(cx);
            self.confirming_delete.lock().clear();
            if let Some(next) = next {
                self.select(next, cx);
            }
        }
        if list {
            self.thumb_queue.clear();
            self.thumb_task = None;
            self.thumbs.clear();
        } else {
            self.queue_missing_thumbs(&all, cx);
        }
        cx.notify();
    }

    fn queue_missing_thumbs(&mut self, screenshots: &[InstanceScreenshotSummary], cx: &mut Context<Self>) {
        let current_set = screenshots.iter().collect::<FxHashSet<_>>();
        self.thumbs.retain(|_, loaded| current_set.contains(&loaded.summary));

        self.thumb_queue = self.listed.iter().filter(|s| !self.thumbs.contains_key(&s.path)).cloned().collect();
        self.maybe_start_thumb(cx);
    }

    fn maybe_start_thumb(&mut self, cx: &mut Context<Self>) {
        if self.thumb_task.is_some() {
            return;
        }
        let Some(summary) = std::iter::from_fn(|| self.thumb_queue.pop_front())
            .find(|s| !self.thumbs.get(&s.path).is_some_and(|thumb| thumb.summary == *s))
        else {
            return;
        };

        let thumbnail = cx.background_executor().spawn(async move {
            let image = std::fs::read(&summary.path)
                .ok()
                .and_then(|bytes| image::load_from_memory(&bytes).ok())
                .map(|image| image.resize(320, 320, image::imageops::FilterType::Lanczos3))
                .and_then(|thumb| {
                    let mut buf = Vec::new();
                    thumb.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png).ok()?;
                    Some(UniqueBytes::from(buf))
                });
            LoadedThumbnail { summary, image }
        });

        self.thumb_task = Some(cx.spawn(async move |this, cx| {
            let thumb = thumbnail.await;
            _ = this.update(cx, move |this, cx| {
                this.thumbs.insert(thumb.summary.path.clone(), thumb);
                this.thumb_task = None;
                this.maybe_start_thumb(cx);
                cx.notify();
            });
        }));
    }

    fn clear_preview(&mut self, cx: &mut App) {
        self.selected = None;
        self.full_task = None;
        if let Some((image, _, _)) = self.full_image.take() {
            cx.drop_image(image, None);
        }
    }

    fn select(&mut self, screenshot: InstanceScreenshotSummary, cx: &mut Context<Self>) {
        self.confirming_delete.lock().clear();
        cx.notify();
        if self.selected.as_ref() == Some(&screenshot) {
            return;
        }
        self.clear_preview(cx);
        let path = screenshot.path.clone();
        self.selected = Some(screenshot);

        // Decode once, off the UI thread, even for full-resolution screenshots.
        let preview = cx.background_executor().spawn(async move {
            let bytes = std::fs::read(path).ok()?;
            let image = image::load_from_memory(&bytes).ok()?;
            let (width, height) = (image.width(), image.height());
            Some((png_render_cache::to_render_image(image), width, height))
        });
        self.full_task = Some(cx.spawn(async move |this, cx| {
            let image = preview.await;
            _ = this.update(cx, |this, cx| {
                this.full_image = image;
                this.full_task = None;
                cx.notify();
            });
        }));
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        let config = InterfaceConfig::get(cx);
        let sort = config.screenshot_sort;
        let page = cx.entity();
        let order = Button::new("sort-screenshots")
            .icon(PandoraIcon::SortDescending)
            .label(sort.title())
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for by in ScreenshotSort::ALL {
                    let page = page.clone();
                    menu = menu.item(PopupMenuItem::new(by.title()).checked(sort == by).on_click(move |_, _, cx| {
                        page.update(cx, |this, cx| {
                            InterfaceConfig::get_mut(cx).screenshot_sort = by;
                            this.refresh(cx);
                            this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        })
                    }));
                }
                menu
            });
        let layout = TabBar::new("screenshot-layout")
            .segmented()
            .selected_index(usize::from(config.screenshot_list))
            .child(Tab::new().label(t::instance::screenshots::grid()))
            .child(Tab::new().label(t::common::layout::list()))
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                InterfaceConfig::get_mut(cx).screenshot_list = *index == 1;
                this.refresh(cx);
            }));
        h_flex()
            .p_4()
            .pb_0()
            .gap_2()
            .child(div().flex_1().min_w_0().child(Input::new(&self.search_state).prefix(PandoraIcon::Search)))
            .child(order)
            .child(layout)
    }

    fn preview(&self, cx: &mut Context<Self>) -> Div {
        let preview = v_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .items_center()
            .justify_center()
            .rounded(cx.theme().radius)
            .bg(cx.theme().muted.opacity(0.35));
        if let Some((image, _, _)) = &self.full_image {
            preview.child(
                png_render_cache::CachedImage::still(image.clone())
                    .absolute()
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            )
        } else if self.full_task.is_some() {
            preview.child(Spinner::new().color(cx.theme().muted_foreground).with_size(px(36.0)))
        } else {
            preview.text_color(cx.theme().muted_foreground).child(t::instance::screenshots::failed())
        }
    }

    fn render_list(&self, cx: &mut Context<Self>) -> Div {
        let listed = self.listed.clone();
        let rows = uniform_list(
            "screenshot-files",
            listed.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|index| {
                        let item = &listed[index];
                        let selected = this.selected.as_ref() == Some(item);
                        let theme = cx.theme();
                        v_flex()
                            .id(("screenshot", index))
                            .w_full()
                            .h(px(56.))
                            .px_3()
                            .justify_center()
                            .gap_1()
                            .border_l_2()
                            .border_color(if selected { theme.primary } else { theme.transparent })
                            .when(selected, |row| row.bg(theme.primary.opacity(0.14)))
                            .when(!selected, |row| row.hover(|style| style.bg(theme.muted)))
                            .cursor_pointer()
                            .child(div().truncate().text_sm().child(SharedString::from(item.filename.clone())))
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format_size(item.size_in_bytes)),
                            )
                            .on_click(cx.listener({
                                let item = item.clone();
                                move |this, _, _, cx| this.select(item.clone(), cx)
                            }))
                            .into_any_element()
                    })
                    .collect()
            }),
        )
        .size_full()
        .track_scroll(&self.scroll);
        let files = div()
            .relative()
            .w(relative(0.34))
            .h_full()
            .border_1()
            .rounded(cx.theme().radius)
            .border_color(cx.theme().border)
            .overflow_hidden()
            .child(rows)
            .vertical_scrollbar(&self.scroll);
        let mut layout = h_flex().size_full().flex_1().min_h_0().gap_4().p_4().child(files);
        if let Some(item) = &self.selected {
            let path = item.path.clone();
            let copy = path.clone();
            let mut details =
                format!("{}   ·   {}", taken_at(item).format("%Y-%m-%d %H:%M:%S"), format_size(item.size_in_bytes));
            if let Some((_, w, h)) = &self.full_image {
                details.push_str(&format!("   ·   {w} × {h}"));
            }
            let tools = h_flex()
                .gap_1()
                .flex_wrap()
                .child(
                    Button::new("expand")
                        .icon(PandoraIcon::Maximize)
                        .tooltip(t::instance::screenshots::expand())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.expanded = true;
                            this.confirming_delete.lock().clear();
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("reveal")
                        .icon(PandoraIcon::FolderOpen)
                        .tooltip(t::instance::screenshots::reveal())
                        .on_click(move |_, _, cx| cx.reveal_path(&path)),
                )
                .child(
                    Button::new("copy")
                        .icon(PandoraIcon::Copy)
                        .tooltip(t::instance::screenshots::copy())
                        .on_click(move |_, _, cx| copy_image(&copy, cx)),
                )
                .child(self.delete_button(&item.path, "delete", cx));
            layout = layout.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap_2()
                    .child(self.preview(cx))
                    .child(div().text_sm().truncate().child(SharedString::from(item.filename.clone())))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(details))
                    .child(tools),
            );
        }
        layout
    }

    fn delete_button(&self, path: &Arc<Path>, button_id: impl Into<ElementId>, cx: &Context<Self>) -> Button {
        if self.confirming_delete.lock().contains(path) {
            let confirming_delete = self.confirming_delete.clone();
            let delete_path = path.clone();
            Button::new(button_id).danger().icon(PandoraIcon::Check).on_click(cx.listener(
                move |this, _, window, cx| {
                    cx.stop_propagation();
                    confirming_delete.lock().remove(&delete_path);
                    this.delete(delete_path.clone(), window, cx);
                    cx.notify();
                },
            ))
        } else {
            let confirming_delete = self.confirming_delete.clone();
            let arm_path = path.clone();
            Button::new(button_id)
                .ghost()
                .icon(PandoraIcon::Trash2)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    confirming_delete.lock().clear();
                    confirming_delete.lock().insert(arm_path.clone());
                    cx.notify();
                }))
        }
    }
}

impl Render for InstanceScreenshotsSubpage {
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        let muted_foreground = cx.theme().muted_foreground;
        if let Source::Instance { id, state, serial } = &self.source {
            state.set_observed();
            if state.should_load() {
                self.backend_handle
                    .send_with_serial(MessageToBackend::RequestLoadScreenshots { id: *id }, serial);
            }
        }

        let all_screenshots = self.screenshots.read(cx).clone();
        let Some(all_screenshots) = all_screenshots else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .child(Spinner::new().color(muted_foreground).with_size(px(36.0)))
                .into_any_element();
        };

        let no_screenshots_at_all = all_screenshots.is_empty();
        let screenshots = self.listed.clone();
        if self.expanded
            && let Some(index) = screenshots.iter().position(|item| Some(item) == self.selected.as_ref())
        {
            return self.render_viewer(&screenshots, index, cx).into_any_element();
        }

        let header = self.header(cx);
        if screenshots.is_empty() {
            let message = if no_screenshots_at_all {
                t::instance::screenshots::empty()
            } else {
                t::common::no_results()
            };
            return v_flex()
                .size_full()
                .child(header)
                .child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(div().child(PandoraIcon::Image).text_color(muted_foreground))
                        .child(div().text_color(muted_foreground).child(message)),
                )
                .into_any_element();
        }

        if InterfaceConfig::get(cx).screenshot_list {
            return v_flex().size_full().child(header).child(self.render_list(cx)).into_any_element();
        }

        let theme = cx.theme();
        let bg_opacity = InterfaceConfig::get(cx).bg_opacity();
        let radius = theme.radius;
        let border = theme.border;
        let input = theme.input;
        let transparent = theme.transparent;
        let bg = theme.group_box.opacity(bg_opacity * 0.4);
        let cards = screenshots
            .iter()
            .enumerate()
            .map(|(index, screenshot)| {
                let thumb: AnyElement = match self.thumbs.get(&screenshot.path).map(|loaded| &loaded.image) {
                    Some(Some(bytes)) => png_render_cache::render(bytes.clone(), cx)
                        .size_full()
                        .aspect_ratio(16.0 / 9.0)
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                    Some(None) => gpui::img(ImageSource::Resource(Resource::Embedded("images/missing.png".into())))
                        .size_full()
                        .aspect_ratio(16.0 / 9.0)
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                    None => v_flex()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .child(Spinner::new().color(muted_foreground))
                        .into_any_element(),
                };

                let group_name: SharedString = format!("screenshot-{index}").into();
                let path = screenshot.path.clone();
                let filename: SharedString = SharedString::from(screenshot.filename.clone());

                let is_confirming = self.confirming_delete.lock().contains(&path);

                v_flex()
                    .id(("screenshot-card", index))
                    .group(group_name.clone())
                    .gap_1()
                    .p_2()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(bg)
                    .hover(|style| style.bg(input.mix_oklab(transparent, 0.5)))
                    .on_click(cx.listener({
                        let screenshot = screenshot.clone();
                        move |this, _, _, cx| {
                            this.expanded = true;
                            this.select(screenshot.clone(), cx);
                        }
                    }))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .aspect_ratio(16.0 / 9.0)
                            .rounded(radius)
                            .overflow_hidden()
                            .bg(input.mix_oklab(transparent, 0.5))
                            .child(thumb)
                            .child(
                                div()
                                    .absolute()
                                    .right_1()
                                    .top_1()
                                    .when(!is_confirming, |this| {
                                        this.invisible().group_hover(group_name.clone(), |style| style.visible())
                                    })
                                    .child(
                                        h_flex()
                                            .gap_0p5()
                                            .p_0p5()
                                            .rounded(radius)
                                            .bg(cx.theme().background.opacity(0.85))
                                            .border_1()
                                            .border_color(border.opacity(0.6))
                                            .child(
                                                Button::new(("screenshot-folder", index))
                                                    .ghost()
                                                    .compact()
                                                    .small()
                                                    .icon(PandoraIcon::FolderOpen)
                                                    .tooltip(t::instance::screenshots::reveal())
                                                    .on_click({
                                                        let path = path.clone();
                                                        move |_, _, cx| {
                                                            cx.stop_propagation();
                                                            cx.reveal_path(&path);
                                                        }
                                                    }),
                                            )
                                            .child(
                                                Button::new(("screenshot-copy", index))
                                                    .ghost()
                                                    .compact()
                                                    .small()
                                                    .icon(PandoraIcon::Copy)
                                                    .tooltip(t::instance::screenshots::copy())
                                                    .on_click({
                                                        let path = path.clone();
                                                        move |_, _, cx| {
                                                            cx.stop_propagation();
                                                            copy_image(&path, cx);
                                                        }
                                                    }),
                                            )
                                            .child(
                                                self.delete_button(&path, ("screenshot-delete", index), cx)
                                                    .compact()
                                                    .small(),
                                            ),
                                    ),
                            ),
                    )
                    .child(div().w_full().px_0p5().text_xs().truncate().child(filename))
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        v_flex()
            .size_full()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .overflow_y_scrollbar()
                    .child(div().p_4().child(div().grid().grid_cols(4).w_full().gap_4().children(cards))),
            )
            .into_any_element()
    }
}

impl InstanceScreenshotsSubpage {
    fn render_viewer(
        &mut self,
        screenshots: &[InstanceScreenshotSummary],
        index: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let screenshot = &screenshots[index];

        let filename: SharedString = SharedString::from(screenshot.filename.clone());
        let delete_path = screenshot.path.clone();
        let folder_path = screenshot.path.clone();
        let prev_path = index.checked_sub(1).and_then(|index| screenshots.get(index)).cloned();
        let next_path = screenshots.get(index + 1).cloned();

        let header = h_flex()
            .px_2()
            .pt_2()
            .gap_2()
            .items_center()
            .child(
                Button::new("back")
                    .icon(PandoraIcon::ArrowLeft)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.expanded = false;
                        if InterfaceConfig::get(cx).screenshot_list {
                            this.scroll.scroll_to_item(index, ScrollStrategy::Center);
                        } else {
                            this.clear_preview(cx);
                        }
                        this.confirming_delete.lock().clear();
                        cx.notify();
                    })),
            )
            .child(div().flex_1().overflow_x_hidden().whitespace_nowrap().child(filename.clone()))
            .child(Button::new("open-folder").icon(PandoraIcon::FolderOpen).on_click(move |_, window, cx| {
                if let Some(parent) = folder_path.parent() {
                    crate::open_folder(parent, window, cx);
                }
            }))
            .child(Button::new("copy").icon(PandoraIcon::Copy).on_click({
                let copy_path = screenshot.path.clone();
                move |_, _, cx| {
                    copy_image(&copy_path, cx);
                }
            }))
            .child(self.delete_button(&delete_path, "delete", cx));

        let body = self.preview(cx);

        let footer = h_flex()
            .px_4()
            .pb_4()
            .pt_2()
            .gap_2()
            .items_center()
            .justify_center()
            .child(
                Button::new("prev")
                    .icon(PandoraIcon::ChevronLeft)
                    .disabled(index == 0)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(path) = prev_path.clone() {
                            this.select(path, cx);
                        }
                    })),
            )
            .child(format!("{} / {}", index + 1, screenshots.len()))
            .child(
                Button::new("next")
                    .icon(PandoraIcon::ChevronRight)
                    .disabled(index + 1 >= screenshots.len())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(path) = next_path.clone() {
                            this.select(path, cx);
                        }
                    })),
            );

        v_flex().size_full().min_h_0().overflow_hidden().child(header).child(body).child(footer)
    }
}

fn copy_image(path: &Arc<Path>, cx: &mut App) {
    let mut paths = ExternalPaths::default();
    paths.0.push(path.to_path_buf());
    cx.write_to_clipboard(ClipboardItem {
        entries: vec![ClipboardEntry::ExternalPaths(paths)],
    });
}

impl ScreenshotSort {
    const ALL: [Self; 4] = [Self::Newest, Self::Oldest, Self::Name, Self::NameDescending];

    fn title(self) -> &'static str {
        match self {
            Self::Newest => t::skins::sort::newest_first(),
            Self::Oldest => t::skins::sort::oldest_first(),
            Self::Name => t::instance::screenshots::name_asc(),
            Self::NameDescending => t::instance::screenshots::name_desc(),
        }
    }
}

/// Minecraft names screenshots by local capture time, including duplicates ending in "_2".
/// For renamed files use the file timestamp instead.
fn taken_at(item: &InstanceScreenshotSummary) -> NaiveDateTime {
    item.filename
        .get(..19)
        .and_then(|prefix| NaiveDateTime::parse_from_str(prefix, "%Y-%m-%d_%H.%M.%S").ok())
        .unwrap_or_else(|| {
            DateTime::from_timestamp_millis(item.modified_unix_ms as i64)
                .unwrap_or_default()
                .with_timezone(&Local)
                .naive_local()
        })
}

fn sorted_matches(
    all: &[InstanceScreenshotSummary],
    query: &str,
    sort: ScreenshotSort,
) -> Vec<InstanceScreenshotSummary> {
    let mut items = all
        .iter()
        .filter(|item| query.is_empty() || item.filename.to_lowercase().contains(query))
        .cloned()
        .collect::<Vec<_>>();
    match sort {
        ScreenshotSort::Newest => items.sort_by_cached_key(|s| (std::cmp::Reverse(taken_at(s)), s.filename.clone())),
        ScreenshotSort::Oldest => items.sort_by_cached_key(|s| (taken_at(s), s.filename.clone())),
        ScreenshotSort::Name | ScreenshotSort::NameDescending => {
            items.sort_by_cached_key(|s| (s.filename.to_lowercase(), s.filename.clone()));
            if sort == ScreenshotSort::NameDescending {
                items.reverse();
            }
        },
    }
    items
}

#[cfg(test)]
mod tests {
    use super::{InstanceScreenshotSummary, InterfaceConfig, ScreenshotSort::*, sorted_matches, taken_at};
    use std::{path::Path, sync::Arc};

    #[test]
    fn existing_profiles_keep_the_grid_and_save_new_display_choices() {
        let mut config: InterfaceConfig = serde_json::from_str("{}").unwrap();
        assert!(!config.screenshot_list);
        assert_eq!(config.screenshot_sort, Newest);
        config.screenshot_list = true;
        config.screenshot_sort = NameDescending;
        let saved: InterfaceConfig = serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        assert!(saved.screenshot_list);
        assert_eq!(saved.screenshot_sort, NameDescending);
    }

    #[test]
    fn dates_survive_copying_and_search_works_in_each_order() {
        let make = |name: &str, modified| InstanceScreenshotSummary {
            filename: name.into(),
            path: Arc::from(Path::new(name)),
            modified_unix_ms: modified,
            size_in_bytes: 12,
        };
        let items = [
            make("2026-11-30_19.55.09_2.png", 0),
            make("2025-01-01_08.10.40.png", 42),
            make("Zoo.png", 23),
            make("alpha.PNG", 45),
        ];
        assert_eq!(taken_at(&items[0]).to_string(), "2026-11-30 19:55:09");
        assert_eq!(sorted_matches(&items, "png", Newest)[0], items[0]);
        assert_eq!(sorted_matches(&items, "202", Oldest)[0], items[1]);
        assert_eq!(sorted_matches(&items, ".png", Name)[2], items[3]);
        assert_eq!(sorted_matches(&items, "", NameDescending)[0], items[2]);
        assert_eq!(sorted_matches(&items, "alpha", Newest), [items[3].clone()]);
        assert!(sorted_matches(&items, "missing", Oldest).is_empty());
    }
}
