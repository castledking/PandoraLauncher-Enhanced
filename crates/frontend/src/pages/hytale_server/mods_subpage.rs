//! A Hytale server's Mods tab: the plugins and asset packs in its `mods` folder, laid out like a
//! Minecraft server's content list. Files dropped on the list go straight in. Minecraft's list is
//! built around instance content and its update sources, so Hytale mods get a list of their own.

use std::sync::Arc;

use bridge::{
    hytale::{
        HytaleMod, HytaleModChange, HytaleModKind, HytaleModList, HytaleModProblem, HytaleServerId, HytaleServerSummary,
    },
    instance::InstanceStatus,
    message::MessageToBackend,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    switch::Switch,
    tag::Tag,
    v_flex,
};

use crate::{entity::DataEntities, icon::PandoraIcon, pages::hytale_servers_page::server_busy};

/// The server's mods folder, in its working directory.
const MODS_DIR: &str = "mods";

enum Load {
    Loading,
    Loaded(HytaleModList),
    Failed(SharedString),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModSort {
    Name,
    Kind,
}

impl ModSort {
    const ALL: [ModSort; 2] = [ModSort::Name, ModSort::Kind];

    fn name(self) -> &'static str {
        match self {
            ModSort::Name => t::hytale::mods::sort_name(),
            ModSort::Kind => t::hytale::mods::sort_kind(),
        }
    }
}

pub struct HytaleModsSubpage {
    id: HytaleServerId,
    data: DataEntities,
    load: Load,
    /// Whether the list was read while the server ran, to read it again once the server stops.
    read_running: bool,
    /// A change is on its way to the backend. Everything waits for it.
    changing: bool,
    error: Option<SharedString>,
    /// The package whose removal is waiting to be confirmed.
    confirm_remove: Option<Arc<str>>,
    search: Entity<InputState>,
    sort: ModSort,
    enabled_first: bool,
    /// Whether files from outside the launcher are being dragged over the list.
    file_drag_over: bool,
    _load_task: Task<()>,
    _change_task: Task<()>,
    _pick_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl HytaleModsSubpage {
    pub fn new(id: HytaleServerId, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t::common::search()));
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.observe_in(&data.hytale_servers, window, |this, _, window, cx| this.on_servers_changed(window, cx)),
        ];
        let mut this = Self {
            id,
            data: data.clone(),
            load: Load::Loading,
            read_running: false,
            changing: false,
            error: None,
            confirm_remove: None,
            search,
            sort: ModSort::Name,
            enabled_first: false,
            file_drag_over: false,
            _load_task: Task::ready(()),
            _change_task: Task::ready(()),
            _pick_task: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.load(window, cx);
        this
    }

    fn server(&self, cx: &App) -> Option<HytaleServerSummary> {
        self.data.hytale_servers.read(cx).get(self.id).cloned()
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.read_running = self.server(cx).is_some_and(|server| server.status != InstanceStatus::NotRunning);
        let (send, recv) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetHytaleMods {
            id: self.id,
            channel: send,
        });
        self._load_task = cx.spawn_in(window, async move |this, cx| {
            let result = recv.await;
            _ = this.update(cx, |this, cx| {
                this.load = match result {
                    Ok(Ok(list)) => Load::Loaded(list),
                    Ok(Err(error)) => Load::Failed(error.to_string().into()),
                    Err(_) => Load::Failed(t::hytale::mods::unavailable().into()),
                };
                cx.notify();
            });
        });
    }

    /// Sends `change` and shows the list as it is afterwards. A refusal shows above the list, which
    /// is read again in case part of the change happened.
    fn change(&mut self, change: HytaleModChange, window: &mut Window, cx: &mut Context<Self>) {
        if self.changing {
            return;
        }
        self.changing = true;
        self.error = None;
        self.confirm_remove = None;
        let (send, recv) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::ChangeHytaleMods {
            id: self.id,
            change,
            channel: send,
        });
        self._change_task = cx.spawn_in(window, async move |this, cx| {
            let result = recv.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.changing = false;
                match result {
                    Ok(Ok(list)) => {
                        this.load = Load::Loaded(list);
                        this.read_running = false;
                    },
                    Ok(Err(error)) => {
                        this.error = Some(error.to_string().into());
                        this.load(window, cx);
                    },
                    Err(_) => {
                        this.error = Some(t::hytale::mods::unavailable().into());
                        this.load(window, cx);
                    },
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Adds `paths`, once the server is stopped.
    fn add(&mut self, paths: Vec<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        if self.server(cx).is_none_or(|server| server_busy(&server)) {
            self.error = Some(t::hytale::mods::stop_to_change().into());
            cx.notify();
            return;
        }
        self.change(HytaleModChange::Add { paths: paths.into() }, window, cx);
    }

    fn add_from_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t::hytale::mods::add_prompt().into()),
        });
        self._pick_task = cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            _ = this.update_in(cx, |this, window, cx| this.add(paths, window, cx));
        });
    }

    fn on_servers_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A server that ran may have changed its config.json when it stopped
        let stopped = self.server(cx).is_some_and(|server| server.status == InstanceStatus::NotRunning);
        if stopped && self.read_running && !self.changing {
            self.load(window, cx);
        }
        cx.notify();
    }

    /// The mods to show, matching the search, in the chosen order.
    fn shown<'a>(&self, list: &'a HytaleModList, cx: &App) -> Vec<&'a HytaleMod> {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let matches = |item: &HytaleMod| {
            query.is_empty()
                || [
                    Some(&*item.name),
                    Some(&*item.file_name),
                    item.id.as_deref(),
                    item.description.as_deref(),
                ]
                .into_iter()
                .flatten()
                .chain(item.authors.iter().map(|author| &**author))
                .any(|text| text.to_lowercase().contains(&query))
        };
        let mut shown: Vec<_> = list.mods.iter().filter(|item| matches(item)).collect();
        // The backend lists them by name already
        if self.sort == ModSort::Kind {
            let rank = |kind: HytaleModKind| match kind {
                HytaleModKind::Plugin => 0,
                HytaleModKind::PluginWithAssets => 1,
                HytaleModKind::AssetPack => 2,
            };
            shown.sort_by_key(|item| rank(item.kind));
        }
        if self.enabled_first {
            shown.sort_by_key(|item| !item.enabled);
        }
        shown
    }

    fn render_mod(
        &self,
        index: usize,
        item: &HytaleMod,
        locked: bool,
        switches_locked: bool,
        server_version: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let (kind, icon) = match item.kind {
            HytaleModKind::Plugin => (t::hytale::mods::plugin(), PandoraIcon::Puzzle),
            HytaleModKind::PluginWithAssets => (t::hytale::mods::plugin_with_assets(), PandoraIcon::Layers),
            HytaleModKind::AssetPack => (t::hytale::mods::asset_pack(), PandoraIcon::Image),
        };
        // A mod without a readable manifest is already shown by its file name
        let mut details = Vec::new();
        if item.name != item.file_name {
            details.push(item.file_name.to_string());
        }
        if !item.authors.is_empty() {
            details.push(t::hytale::mods::by(&item.authors.join(", ")));
        }
        let problems = item.problems.iter().map(|problem| {
            let skipped =
                !matches!(problem, HytaleModProblem::ServerVersion { .. } | HytaleModProblem::NoServerVersion);
            h_flex()
                .gap_1p5()
                .items_start()
                .text_xs()
                .text_color(if skipped { theme.danger } else { theme.warning })
                .child(Icon::new(PandoraIcon::TriangleAlert).size_3p5().flex_shrink_0().mt_px())
                .child(div().flex_1().min_w_0().child(problem_text(problem, item, server_version)))
        });

        let header = h_flex()
            .gap_2()
            .min_w_0()
            .child(div().min_w_0().font_medium().truncate().child(SharedString::from(item.name.clone())))
            .when_some(item.version.clone(), |row, version| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(SharedString::from(version)),
                )
            })
            .child(Tag::secondary().xsmall().flex_shrink_0().child(kind));
        let info = v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .when(!item.enabled, |info| info.opacity(0.6))
            .child(header)
            .when(!details.is_empty(), |info| {
                info.child(div().text_xs().text_color(theme.muted_foreground).truncate().child(details.join(" · ")))
            })
            .when_some(item.description.clone(), |info, description| {
                info.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .line_clamp(2)
                        .child(SharedString::from(description)),
                )
            })
            .children(problems);

        let file_name = item.file_name.clone();
        let switch = Switch::new(("hytale-mod-switch", index))
            .checked(item.enabled)
            .disabled(locked || switches_locked || item.id.is_none())
            .on_click(cx.listener(move |this, enabled: &bool, window, cx| {
                let change = HytaleModChange::SetEnabled {
                    file_name: file_name.clone(),
                    enabled: *enabled,
                };
                this.change(change, window, cx);
            }));
        let file_name = item.file_name.clone();
        let remove = Button::new(("hytale-mod-remove", index))
            .small()
            .ghost()
            .icon(PandoraIcon::Trash2)
            .tooltip(if item.folder {
                t::hytale::mods::remove_folder()
            } else {
                t::hytale::mods::remove()
            })
            .disabled(locked || item.folder)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.confirm_remove = Some(file_name.clone());
                cx.notify();
            }));

        let confirming = self.confirm_remove.as_deref() == Some(&*item.file_name);
        let file_name = item.file_name.clone();
        v_flex()
            .id(("hytale-mod", index))
            .px_3()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .hover(|row| row.bg(theme.secondary.opacity(0.5)))
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(
                        div()
                            .flex_shrink_0()
                            .size_10()
                            .rounded(theme.radius)
                            .bg(theme.secondary)
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!item.enabled, |icon| icon.opacity(0.6))
                            .child(Icon::new(icon).size_5().text_color(theme.muted_foreground)),
                    )
                    .child(info)
                    .child(h_flex().flex_shrink_0().gap_1().child(switch).child(remove)),
            )
            .when(confirming, |row| {
                row.child(
                    h_flex()
                        .gap_2()
                        .pt_2()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(div().flex_1().min_w_0().text_xs().child(t::hytale::mods::remove_confirm(&file_name)))
                        .child(
                            Button::new(("hytale-mod-keep", index))
                                .small()
                                .ghost()
                                .label(t::common::cancel())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_remove = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new(("hytale-mod-delete", index))
                                .small()
                                .danger()
                                .label(t::hytale::mods::remove())
                                .disabled(locked)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let change = HytaleModChange::Remove {
                                        file_name: file_name.clone(),
                                    };
                                    this.change(change, window, cx);
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_sort_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let current = self.sort;
        Button::new("hytale-mods-sort")
            .outline()
            .small()
            .label(format!("{}{}", t::instance::content::sort_prefix(), current.name()))
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, _| {
                ModSort::ALL.into_iter().fold(menu, |menu, sort| {
                    menu.item(PopupMenuItem::new(sort.name()).checked(sort == current).on_click(window.listener_for(
                        &this,
                        move |page, _, _, cx| {
                            page.sort = sort;
                            cx.notify();
                        },
                    )))
                })
            })
    }

    fn render_empty(&self, text: &'static str, cx: &App) -> AnyElement {
        let theme = cx.theme();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .items_center()
                    .gap_3()
                    .max_w(px(360.0))
                    .child(Icon::new(PandoraIcon::Upload).size_8().text_color(theme.muted_foreground))
                    .child(div().text_sm().text_center().text_color(theme.muted_foreground).child(text)),
            )
            .into_any_element()
    }
}

impl Render for HytaleModsSubpage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(server) = self.server(cx) else {
            return div().into_any_element();
        };
        let busy = server_busy(&server);
        let locked = busy || self.changing;
        if !cx.has_active_drag() {
            self.file_drag_over = false;
        }

        let note = |warning: bool, text: SharedString| {
            h_flex()
                .gap_1p5()
                .items_start()
                .text_xs()
                .text_color(if warning { theme.warning } else { theme.muted_foreground })
                .child(
                    Icon::new(if warning {
                        PandoraIcon::TriangleAlert
                    } else {
                        PandoraIcon::Info
                    })
                    .size_3p5()
                    .flex_shrink_0()
                    .mt_px(),
                )
                .child(div().flex_1().min_w_0().child(text))
        };

        let mut description = t::hytale::mods::desc().to_owned();
        let mut switches_error = None;
        let mut summary = None;
        let rows = match &self.load {
            Load::Loading => div()
                .p_6()
                .text_sm()
                .text_center()
                .text_color(theme.muted_foreground)
                .child(t::hytale::mods::loading())
                .into_any_element(),
            Load::Failed(error) => div().p_4().child(note(true, error.clone())).into_any_element(),
            Load::Loaded(list) => {
                if let Some(version) = &list.server_version {
                    description.push(' ');
                    description.push_str(&t::hytale::mods::checked_against(version));
                }
                switches_error = list.switches_error.clone();
                let enabled = list.mods.iter().filter(|item| item.enabled).count();
                summary = Some(t::hytale::mods::summary(list.mods.len(), enabled));
                let shown = self.shown(list, cx);
                if list.mods.is_empty() {
                    self.render_empty(t::hytale::mods::empty(), cx)
                } else if shown.is_empty() {
                    self.render_empty(t::hytale::mods::no_match(), cx)
                } else {
                    let rows: Vec<_> = shown
                        .into_iter()
                        .enumerate()
                        .map(|(index, item)| {
                            self.render_mod(
                                index,
                                item,
                                locked,
                                list.switches_error.is_some(),
                                list.server_version.as_deref(),
                                cx,
                            )
                        })
                        .collect();
                    v_flex()
                        .id("hytale-mod-rows")
                        .size_full()
                        .overflow_y_scroll()
                        .children(rows)
                        .into_any_element()
                }
            },
        };

        let mods_dir = server.server_dir.join(MODS_DIR);
        let header = h_flex()
            .gap_3()
            .mb_1()
            .ml_1()
            .child(div().text_lg().child(t::hytale::mods::title()))
            .child(
                Button::new("hytale-add-from-file")
                    .success()
                    .compact()
                    .small()
                    .icon(PandoraIcon::Plus)
                    .label(t::instance::content::install::from_file())
                    .loading(self.changing)
                    .disabled(locked)
                    .on_click(cx.listener(|this, _, window, cx| this.add_from_file(window, cx))),
            )
            .child(div().flex_1())
            .when_some(summary, |header, summary| {
                header.child(div().text_sm().text_color(theme.muted_foreground).child(summary))
            })
            .child(
                Button::new("hytale-open-mods-folder")
                    .ghost()
                    .small()
                    .icon(PandoraIcon::FolderOpen)
                    .label(t::hytale::mods::open_folder())
                    .on_click(move |_, window, cx| crate::open_folder(&mods_dir, window, cx)),
            );

        let filter_bar = h_flex()
            .gap_3()
            .p_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div().flex_1().child(
                    Input::new(&self.search)
                        .small()
                        .cleanable(true)
                        .prefix(Icon::new(PandoraIcon::Search).size_4()),
                ),
            )
            .child(self.render_sort_menu(cx))
            .child(
                h_flex()
                    .gap_1()
                    .child(div().text_sm().child(t::instance::content::enabled_first()))
                    .child(Switch::new("hytale-mods-enabled-first").checked(self.enabled_first).on_click(cx.listener(
                        |this, checked: &bool, _, cx| {
                            this.enabled_first = *checked;
                            cx.notify();
                        },
                    ))),
            );

        let drop_hint: SharedString = if busy {
            t::hytale::mods::stop_to_change().into()
        } else {
            t::instance::content::drop::into(&server.name).into()
        };
        let list_area = div()
            .id("hytale-mods-area")
            .relative()
            .flex_1()
            .min_h_0()
            .border_1()
            .rounded(theme.radius)
            .border_color(theme.border)
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, window, cx| {
                let over = event.bounds.contains(&event.event.position);
                crate::component::file_drop::set_over_content(over, window, cx);
                if this.file_drag_over != over {
                    this.file_drag_over = over;
                    cx.notify();
                }
            }))
            // Straight into this server's mods folder, without asking where
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.file_drag_over = false;
                crate::component::file_drop::set_over_content(false, window, cx);
                this.add(paths.paths().to_vec(), window, cx);
            }))
            .child(v_flex().size_full().child(filter_bar).child(div().flex_1().min_h_0().child(rows)))
            .when(self.file_drag_over && cx.has_active_drag(), |area| {
                area.child(crate::component::file_drop::drop_overlay("hytale-mods-drop", drop_hint, cx))
            });

        v_flex()
            .p_4()
            .size_full()
            .gap_2()
            .child(header)
            .child(div().ml_1().text_sm().text_color(theme.muted_foreground).child(description))
            .when(busy, |page| {
                page.child(div().ml_1().child(note(false, t::hytale::mods::stop_to_change().into())))
            })
            .when_some(switches_error, |page, error| {
                page.child(div().ml_1().child(note(true, error.to_string().into())))
            })
            .when_some(self.error.clone(), |page, error| {
                page.child(div().ml_1().text_xs().text_color(theme.danger).child(error))
            })
            .child(list_area)
            .into_any_element()
    }
}

fn problem_text(problem: &HytaleModProblem, item: &HytaleMod, server_version: Option<&str>) -> String {
    match problem {
        HytaleModProblem::Unreadable(reason) => t::hytale::mods::unreadable(reason),
        HytaleModProblem::Duplicate => t::hytale::mods::duplicate(item.id.as_deref().unwrap_or_default()),
        HytaleModProblem::ServerVersion { wanted } => {
            t::hytale::mods::server_version(wanted, server_version.unwrap_or_default())
        },
        HytaleModProblem::NoServerVersion => t::hytale::mods::no_server_version().to_owned(),
        HytaleModProblem::MissingDependency { id } => t::hytale::mods::missing_dependency(id),
        HytaleModProblem::DependencyVersion { id, wanted, installed } => {
            t::hytale::mods::dependency_version(id, wanted, installed)
        },
    }
}
