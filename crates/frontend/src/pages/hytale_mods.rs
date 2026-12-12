//! A Hytale server's plugins and asset packs: what's in its `mods` folder, what the server will make
//! of each, and a switch to turn each one on or off. Minecraft's content list is built around
//! instance content and its update sources, so Hytale mods get a list of their own.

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
    ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonVariants},
    dialog::Dialog,
    h_flex,
    switch::Switch,
    tag::Tag,
    v_flex,
};

use crate::{entity::DataEntities, icon::PandoraIcon};

/// The server's mods folder, in its working directory.
const MODS_DIR: &str = "mods";

enum Load {
    Loading,
    Loaded(HytaleModList),
    Failed(SharedString),
}

struct ModsState {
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
    _load_task: Task<()>,
    _change_task: Task<()>,
    _pick_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// Whether the server's files can't be changed now: it's running, about to restart, or busy with
/// another change.
fn server_busy(server: &HytaleServerSummary) -> bool {
    server.status != InstanceStatus::NotRunning || server.updating || server.retry_at.is_some()
}

impl ModsState {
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

    fn pick_mods(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            if paths.is_empty() {
                return;
            }
            _ = this.update_in(cx, |this, window, cx| {
                this.change(HytaleModChange::Add { paths: paths.into() }, window, cx);
            });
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
        let kind = match item.kind {
            HytaleModKind::Plugin => t::hytale::mods::plugin(),
            HytaleModKind::PluginWithAssets => t::hytale::mods::plugin_with_assets(),
            HytaleModKind::AssetPack => t::hytale::mods::asset_pack(),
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
            .gap_2()
            .p_2()
            .rounded(theme.radius)
            .bg(theme.secondary)
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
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

    fn render(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) -> Dialog {
        let theme = cx.theme().clone();
        let Some(server) = self.server(cx) else {
            return dialog.title(t::hytale::mods::title());
        };
        let busy = server_busy(&server);
        let locked = busy || self.changing;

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
        let list = match &self.load {
            Load::Loading => div().p_3().text_sm().text_center().child(t::hytale::mods::loading()).into_any_element(),
            Load::Failed(error) => note(true, error.clone()).into_any_element(),
            Load::Loaded(list) => {
                if let Some(version) = &list.server_version {
                    description.push(' ');
                    description.push_str(&t::hytale::mods::checked_against(version));
                }
                switches_error = list.switches_error.clone();
                let rows = list
                    .mods
                    .iter()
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
                    .collect::<Vec<_>>();
                v_flex()
                    .id("hytale-mod-list")
                    .gap_2()
                    .max_h(window.viewport_size().height * 0.45)
                    .overflow_y_scroll()
                    .when(rows.is_empty(), |list| {
                        list.child(div().p_3().text_sm().text_center().child(t::hytale::mods::empty()))
                    })
                    .children(rows)
                    .into_any_element()
            },
        };

        let mods_dir = server.server_dir.join(MODS_DIR);
        dialog
            .title(SharedString::from(t::hytale::mods::title_for(&server.name)))
            .w(px(600.0))
            .child(div().text_sm().text_color(theme.muted_foreground).child(description))
            .when(busy, |dialog| dialog.child(note(false, t::hytale::mods::stop_to_change().into())))
            .when_some(switches_error, |dialog, error| dialog.child(note(true, error.to_string().into())))
            .when_some(self.error.clone(), |dialog, error| {
                dialog.child(div().text_xs().text_color(theme.danger).child(error))
            })
            .child(list)
            .footer(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        Button::new("open-mods-folder")
                            .outline()
                            .icon(PandoraIcon::FolderOpen)
                            .label(t::hytale::mods::open_folder())
                            .on_click(move |_, window, cx| crate::open_folder(&mods_dir, window, cx)),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("add-mods")
                            .success()
                            .icon(PandoraIcon::Plus)
                            .label(t::hytale::mods::add())
                            .loading(self.changing)
                            .disabled(locked)
                            .on_click(cx.listener(|this, _, window, cx| this.pick_mods(window, cx))),
                    ),
            )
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

/// Opens the mods of the server `id`. Changes need the server stopped; the list can be looked at
/// while it runs.
pub fn open_mods_dialog(data: &DataEntities, id: HytaleServerId, window: &mut Window, cx: &mut App) {
    if data.hytale_servers.read(cx).get(id).is_none() {
        return;
    }
    let data = data.clone();
    let state = cx.new(|cx| {
        let subscriptions = vec![
            cx.observe_in(&data.hytale_servers, window, |this: &mut ModsState, _, window, cx| {
                this.on_servers_changed(window, cx)
            }),
        ];
        let mut state = ModsState {
            id,
            data: data.clone(),
            load: Load::Loading,
            read_running: false,
            changing: false,
            error: None,
            confirm_remove: None,
            _load_task: Task::ready(()),
            _change_task: Task::ready(()),
            _pick_task: Task::ready(()),
            _subscriptions: subscriptions,
        };
        state.load(window, cx);
        state
    });

    window.open_dialog(cx, move |dialog, window, cx| {
        cx.update_entity(&state, |state, cx| state.render(dialog, window, cx))
    });
}
