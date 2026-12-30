//! What the launcher takes up on the disk, and how much it downloads and writes at once.

use std::{ops::RangeInclusive, rc::Rc, sync::Arc};

use bridge::{
    message::MessageToBackend,
    storage::{StorageUsage, format_size},
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{InputEvent, InputState, NumberInput},
    notification::Notification,
    slider::{Slider, SliderEvent, SliderState},
    spinner::Spinner,
    switch::Switch,
    v_flex,
};
use schema::backend_config::ResourceLimits;

use crate::{
    FrontendDirectories,
    entity::DataEntities,
    icon::PandoraIcon,
    modals::downloaded_content::{self, Shown},
    settings::{SettingGroup, SettingItem, SettingItemWidget, files},
};

/// What the limit on unused downloads starts at once it's turned on.
const DEFAULT_KEEP_UNUSED_GIB: u32 = 10;

pub(super) fn groups(data: &DataEntities, cx: &mut App) -> Vec<SettingGroup> {
    use t::settings::resources;

    let storage = cx.new(|_| StorageView::new(data.clone()));
    vec![
        SettingGroup::new(
            Some(resources::storage),
            [
                SettingItem {
                    title: resources::usage,
                    description: resources::usage_desc,
                    widget: SettingItemWidget::FullWidth(Rc::new(move |_, _| storage.clone().into_any_element())),
                    ..Default::default()
                },
                SettingItem {
                    title: resources::limit_unused,
                    description: resources::limit_unused_desc,
                    widget: SettingItemWidget::Backend(Rc::new(|backend, _, cx| {
                        Switch::new("limit-unused")
                            .checked(backend.resources.keep_unused_gib.is_some())
                            .on_click(cx.listener(|root, limited: &bool, _, cx| {
                                let keep = limited.then_some(DEFAULT_KEEP_UNUSED_GIB);
                                root.update_resource_limits(cx, |limits| limits.keep_unused_gib = keep);
                            }))
                            .into_any_element()
                    })),
                    ..Default::default()
                },
                SettingItem {
                    title: resources::keep_unused,
                    description: resources::keep_unused_desc,
                    widget: keep_unused_input(),
                    shown: Some(|backend, _| backend.resources.keep_unused_gib.is_some()),
                    ..Default::default()
                },
            ],
        ),
        SettingGroup::new(
            None,
            [SettingItem {
                title: resources::app_directory,
                description: resources::app_directory_desc,
                always_described: true,
                widget: SettingItemWidget::FullWidth(Rc::new(|_, cx| {
                    let folder = FrontendDirectories::global(cx).canonical_root_folder.clone();
                    let path = SharedString::from(folder.to_string_lossy().into_owned());
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .rounded(cx.theme().radius)
                                .bg(cx.theme().muted)
                                .text_sm()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .child(path.clone()),
                                )
                                .child(
                                    Button::new("copy-app-directory")
                                        .xsmall()
                                        .ghost()
                                        .icon(PandoraIcon::Copy)
                                        .tooltip(resources::copy_path())
                                        .on_click(move |_, window, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(path.to_string()));
                                            window
                                                .push_notification(Notification::success(resources::copied_path()), cx);
                                        }),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("open-app-directory")
                                        .icon(PandoraIcon::FolderOpen)
                                        .label(resources::open_folder())
                                        .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx)),
                                )
                                .child(
                                    Button::new("change-app-directory")
                                        .icon(PandoraIcon::Folder)
                                        .label(resources::change_directory())
                                        .on_click(cx.listener(|root, _, window, cx| {
                                            files::select_root_folder(root.backend_handle.clone(), window, cx);
                                        })),
                                ),
                        )
                        .into_any_element()
                })),
                ..Default::default()
            }],
        ),
        SettingGroup::new(
            Some(resources::limits),
            [
                SettingItem {
                    title: resources::downloads,
                    description: resources::downloads_desc,
                    widget: limit_slider(
                        "concurrent-downloads",
                        ResourceLimits::DOWNLOADS,
                        |limits| limits.downloads() as u32,
                        |limits, value| limits.concurrent_downloads = value,
                    ),
                    ..Default::default()
                },
                SettingItem {
                    title: resources::writes,
                    description: resources::writes_desc,
                    widget: limit_slider(
                        "concurrent-writes",
                        ResourceLimits::WRITES,
                        |limits| limits.writes() as u32,
                        |limits, value| limits.concurrent_writes = value,
                    ),
                    ..Default::default()
                },
            ],
        ),
    ]
}

fn limit_slider(
    id: &'static str,
    range: RangeInclusive<u32>,
    get: fn(&ResourceLimits) -> u32,
    set: fn(&mut ResourceLimits, u32),
) -> SettingItemWidget {
    SettingItemWidget::Backend(Rc::new(move |backend, window, cx| {
        let saved = get(&backend.resources) as f32;
        let mut created = false;
        let state = window.use_keyed_state(id, cx, |_, _| {
            created = true;
            SliderState::new()
                .min(*range.start() as f32)
                .max(*range.end() as f32)
                .step(1.0)
                .default_value(saved)
        });
        if created {
            // Only once it's let go of, rather than for every value passed on the way there
            cx.subscribe(&state, move |root, _, event: &SliderEvent, cx| {
                if let SliderEvent::Release(value) = event {
                    let value = value.start().round() as u32;
                    root.update_resource_limits(cx, |limits| set(limits, value));
                }
            })
            .detach();
        }

        let value = state.read(cx).value().start().round() as u32;
        h_flex()
            .gap_2()
            .child(div().w(px(180.0)).px_2().child(Slider::new(&state)))
            .child(div().w(px(24.0)).text_sm().text_right().child(value.to_string()))
            .into_any_element()
    }))
}

fn keep_unused_input() -> SettingItemWidget {
    SettingItemWidget::Backend(Rc::new(|backend, window, cx| {
        let saved = backend.resources.keep_unused_gib.unwrap_or(DEFAULT_KEEP_UNUSED_GIB);
        let mut created = false;
        let state = window.use_keyed_state("keep-unused-gib", cx, |window, cx| {
            created = true;
            InputState::new(window, cx)
                .min(0.0)
                .max(ResourceLimits::MAX_KEEP_UNUSED_GIB as f64)
                .default_value(saved.to_string())
        });
        if created {
            cx.subscribe_in(&state, window, |root, state, event: &InputEvent, window, cx| {
                if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    return;
                }
                let typed = state.read(cx).value().trim().parse::<u32>().ok();
                let saved = root.backend_config().and_then(|config| config.resources.keep_unused_gib);
                let value = typed
                    .or(saved)
                    .unwrap_or(DEFAULT_KEEP_UNUSED_GIB)
                    .min(ResourceLimits::MAX_KEEP_UNUSED_GIB);
                state.update(cx, |state, cx| state.set_value(value.to_string(), window, cx));
                root.update_resource_limits(cx, |limits| {
                    // It may have been turned off with the input still focused
                    if limits.keep_unused_gib.is_some() {
                        limits.keep_unused_gib = Some(value);
                    }
                });
            })
            .detach();
        } else if state.read(cx).value().parse() != Ok(saved) && !state.focus_handle(cx).is_focused(window) {
            state.update(cx, |state, cx| state.set_value(saved.to_string(), window, cx));
        }

        h_flex()
            .gap_2()
            .text_sm()
            .child(NumberInput::new(&state).w(px(140.0)))
            .child("GiB")
            .into_any_element()
    }))
}

/// The bar of what's on the disk, and the button that clears what nothing uses.
struct StorageView {
    data: DataEntities,
    usage: Option<StorageUsage>,
    /// Looking through the folders, or clearing them. Only one of these runs at a time.
    task: Option<Task<()>>,
}

impl StorageView {
    fn new(data: DataEntities) -> Self {
        Self {
            data,
            usage: None,
            task: None,
        }
    }

    fn measure(&mut self, cx: &mut Context<Self>) {
        let (channel, usage) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetStorageUsage { channel });
        self.task = Some(cx.spawn(async move |this, cx| {
            let usage = usage.await;
            _ = this.update(cx, |this, cx| {
                // An empty one rather than none if the backend is gone, which would have it asked forever
                this.usage = Some(usage.unwrap_or_default());
                this.task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn clear_unused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (channel, freed) = tokio::sync::oneshot::channel::<Result<u64, Arc<str>>>();
        self.data.backend_handle.send(MessageToBackend::ClearUnusedContent { channel });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let freed = freed.await;
            _ = this.update_in(cx, |this, window, cx| {
                match freed {
                    Ok(Ok(bytes)) => window.push_notification(
                        Notification::success(t::settings::resources::freed(&format_size(bytes))),
                        cx,
                    ),
                    Ok(Err(error)) => window.push_notification(Notification::error(error.to_string()), cx),
                    Err(_) => {},
                }
                this.measure(cx);
            });
        }));
        cx.notify();
    }

    fn show_downloads(&self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let on_deleted = move |cx: &mut App| _ = this.update(cx, |this, cx| this.measure(cx));
        downloaded_content::open(self.data.clone(), shown, on_deleted, window, cx);
    }

    fn ask_to_clear(&self, unused: u64, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let this = this.clone();
            dialog.title(t::settings::resources::clear_unused_title()).child(
                v_flex()
                    .gap_3()
                    .child(t::settings::resources::clear_unused_message(&format_size(unused)))
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("cancel")
                                    .label(t::common::cancel())
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("clear").danger().label(t::settings::resources::clear_unused()).on_click(
                                    move |_, window, cx| {
                                        window.close_dialog(cx);
                                        _ = this.update(cx, |this, cx| this.clear_unused(window, cx));
                                    },
                                ),
                            ),
                    ),
            )
        });
    }
}

impl Render for StorageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use t::settings::resources;

        let busy = self.task.is_some();
        let Some(usage) = self.usage else {
            if !busy {
                self.measure(cx);
            }
            return h_flex()
                .gap_2()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(Spinner::new())
                .child(resources::measuring())
                .into_any_element();
        };

        let total = usage.total();
        let parts = [
            (resources::unique(), usage.unique, cx.theme().blue, Some(Shown::UsedOnce)),
            (resources::shared(), usage.shared, cx.theme().green, Some(Shown::Shared)),
            (resources::unused(), usage.unused, cx.theme().yellow, Some(Shown::Unused)),
            (resources::game(), usage.game, cx.theme().magenta, None),
        ];

        v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .child(div().text_lg().font_semibold().child(resources::total(&format_size(total))))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("measure-storage")
                                    .ghost()
                                    .icon(PandoraIcon::RefreshCcw)
                                    .tooltip(resources::measure_again())
                                    .loading(busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.measure(cx))),
                            )
                            .child(
                                Button::new("show-downloads")
                                    .icon(PandoraIcon::ArrowDownToLine)
                                    .label(resources::show_downloads())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_downloads(Shown::All, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("clear-unused")
                                    .danger()
                                    .icon(PandoraIcon::Trash2)
                                    .label(resources::clear_unused())
                                    .disabled(busy || usage.unused == 0)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.ask_to_clear(usage.unused, window, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .h(px(10.0))
                    .gap(px(2.0))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(cx.theme().muted)
                    .children(parts.iter().filter(|(_, bytes, ..)| *bytes > 0).map(|(name, bytes, color, shown)| {
                        div()
                            .id(*name)
                            .when_some(*shown, |this, shown| {
                                this.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                                    this.show_downloads(shown, window, cx);
                                }))
                            })
                            .h_full()
                            // However small a part is, it's there to be seen
                            .min_w(px(4.0))
                            .flex_basis(relative(*bytes as f32 / total as f32))
                            .bg(*color)
                    })),
            )
            .child(h_flex().flex_wrap().gap_x_5().gap_y_1().text_sm().children(parts.iter().map(
                |(name, bytes, color, shown)| {
                    h_flex()
                        .id(SharedString::from(format!("legend-{name}")))
                        .gap_1p5()
                        .when_some(*shown, |this, shown| {
                            this.cursor_pointer().hover(|this| this.underline()).on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.show_downloads(shown, window, cx);
                                },
                            ))
                        })
                        .child(div().size(px(8.0)).rounded_full().bg(*color))
                        .child(*name)
                        .child(div().text_color(cx.theme().muted_foreground).child(format_size(*bytes)))
                },
            )))
            .into_any_element()
    }
}
