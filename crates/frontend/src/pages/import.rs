use std::{path::Path, sync::Arc};

use bridge::{
    handle::BackendHandle,
    import::{ImportFromOtherLauncherJob, OtherLauncher},
    message::MessageToBackend,
    modal_action::ModalAction,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, WindowExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    scroll::ScrollableElement,
    spinner::Spinner,
    v_flex,
};
use rustc_hash::FxHashSet;
use strum::IntoEnumIterator;

use crate::{
    component::{path_label::PathLabel, responsive_grid::ResponsiveGrid},
    entity::{DataEntities, instance::InstanceEntries},
    icon::PandoraIcon,
    pages::page::Page,
};

pub struct ImportPage {
    backend_handle: BackendHandle,
    instances: Entity<InstanceEntries>,
    import_from: Option<OtherLauncher>,
    import_from_path: Option<PathLabel>,
    import_job: Option<ImportFromOtherLauncherJob>,
    disabled_due_to_name_conflict: FxHashSet<Arc<Path>>,
    disabled_manually: FxHashSet<Arc<Path>>,
    import_accounts: bool,
    import_instances: bool,
    import_servers: bool,
    /// Shown inside the create instance dialog, which has to close once an import starts.
    in_dialog: bool,
    _get_import_job_task: Task<()>,
    _open_file_task: Task<()>,
}

impl ImportPage {
    pub fn new(data: &DataEntities, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self::create(data.backend_handle.clone(), data.instances.clone(), false)
    }

    /// The same importer, for the Import tab of the create instance dialog.
    pub fn in_dialog(backend_handle: BackendHandle, instances: Entity<InstanceEntries>) -> Self {
        Self::create(backend_handle, instances, true)
    }

    fn create(backend_handle: BackendHandle, instances: Entity<InstanceEntries>, in_dialog: bool) -> Self {
        Self {
            backend_handle,
            instances,
            in_dialog,
            import_from: None,
            import_from_path: None,
            import_job: None,
            disabled_due_to_name_conflict: FxHashSet::default(),
            disabled_manually: FxHashSet::default(),
            import_accounts: true,
            import_instances: true,
            import_servers: true,
            _get_import_job_task: Task::ready(()),
            _open_file_task: Task::ready(()),
        }
    }

    pub fn get_import_job(&mut self, launcher: OtherLauncher, path: Arc<Path>, cx: &mut Context<Self>) {
        let (send, recv) = tokio::sync::oneshot::channel();
        self._get_import_job_task = cx.spawn(async move |page, cx| {
            let result: Option<ImportFromOtherLauncherJob> = recv.await.unwrap_or_default();
            let _ = page.update(cx, move |page, cx| {
                page.import_job = result;
                page.disabled_due_to_name_conflict.clear();
                page.disabled_manually.clear();

                if let Some(import_job) = &page.import_job {
                    let instances = page.instances.read(cx);
                    let mut instance_file_names = FxHashSet::default();
                    for entry in instances.entries.values() {
                        let entry = entry.read(cx);
                        if let Some(file_name) = entry.root_path.file_name() {
                            instance_file_names.insert(file_name.to_os_string());
                        }
                    }

                    for path in &import_job.paths {
                        let Some(file_name) = path.file_name() else {
                            continue;
                        };
                        if instance_file_names.contains(file_name) {
                            page.disabled_due_to_name_conflict.insert(path.clone());
                        }
                    }
                }

                cx.notify();
            });
        });

        self.backend_handle.send(MessageToBackend::GetImportFromOtherLauncherJob {
            channel: send,
            launcher,
            path,
        });
    }

    fn selected_paths(&self, paths: &[Arc<Path>], enabled: bool) -> Vec<Arc<Path>> {
        if !enabled {
            return Vec::new();
        }
        paths
            .iter()
            .filter(|path| {
                !self.disabled_due_to_name_conflict.contains(*path) && !self.disabled_manually.contains(*path)
            })
            .cloned()
            .collect()
    }

    fn path_list(&self, key: &'static str, paths: &[Arc<Path>], cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .border_1()
            .p_2()
            .rounded(cx.theme().radius)
            .border_color(cx.theme().border)
            .max_h_64()
            .child(
                v_flex()
                    .overflow_y_scrollbar()
                    .gap_2()
                    .children(paths.iter().enumerate().map(|(index, path)| {
                        let conflict = self.disabled_due_to_name_conflict.contains(path);
                        let checkbox = Checkbox::new((key, index))
                            .checked(!conflict && !self.disabled_manually.contains(path))
                            .disabled(conflict)
                            .label(&*path.to_string_lossy())
                            .on_click({
                                let path = path.clone();
                                cx.listener(move |page, value, _, _| {
                                    if *value {
                                        page.disabled_manually.remove(&path);
                                    } else {
                                        page.disabled_manually.insert(path.clone());
                                    }
                                })
                            });
                        h_flex().gap_4().child(checkbox).when(conflict, |row| {
                            row.child(
                                h_flex()
                                    .gap_2()
                                    .line_height(rems(1.0))
                                    .text_color(cx.theme().button_warning_foreground)
                                    .child(PandoraIcon::TriangleAlert)
                                    .child(t::import::already_exists()),
                            )
                        })
                    })),
            )
    }
}

impl Page for ImportPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for ImportPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = v_flex().size_full().p_3().gap_3().child(
            ResponsiveGrid::new(Size::new(AvailableSpace::MinContent, AvailableSpace::MinContent))
                .gap_2()
                .children({
                    OtherLauncher::iter().map(|launcher| {
                        Button::new(launcher.name()).label(t::import::from(launcher.name())).w_full().on_click(
                            cx.listener(move |page, _, _, cx| {
                                page.import_from = Some(launcher);

                                let Some(base_dirs) = directories::BaseDirs::new() else {
                                    page.import_from_path = None;
                                    page.import_job = None;
                                    page._get_import_job_task = Task::ready(());
                                    return;
                                };

                                let default_path = launcher.default_path(&base_dirs);
                                page.import_from_path = Some(PathLabel::new(default_path.clone(), true));
                                page.import_job = None;
                                page.get_import_job(launcher, default_path, cx);
                            }),
                        )
                    })
                })
                .child(Button::new("mrpack").label(t::import::from::exported()).w_full().on_click(cx.listener(
                    |page, _, window, cx| {
                        let receiver = cx.prompt_for_paths(PathPromptOptions {
                            files: true,
                            directories: false,
                            multiple: false,
                            prompt: Some(t::import::from::exported::select().into()),
                        });
                        let page_entity = cx.entity();
                        page._open_file_task = window.spawn(cx, async move |cx| {
                            let Ok(Ok(Some(result))) = receiver.await else {
                                return;
                            };
                            let Some(path) = result.first() else {
                                return;
                            };
                            _ = page_entity.update_in(cx, |page, window, cx| {
                                if page.in_dialog {
                                    window.close_dialog(cx);
                                }
                                let modal_action = ModalAction::default();

                                page.backend_handle.send(MessageToBackend::CreateInstanceFromFile {
                                    file: path.clone(),
                                    modal_action: modal_action.clone(),
                                });

                                crate::modals::generic::show_notification(
                                    window,
                                    cx,
                                    t::instance::content::install::error().into(),
                                    modal_action,
                                );
                            });
                        })
                    },
                ))),
        );

        if let Some(import_from) = self.import_from {
            let label = t::import::from::label(import_from.name());

            let mut import_box = v_flex()
                .w_full()
                .border_1()
                .gap_2()
                .p_2()
                .rounded(cx.theme().radius_lg)
                .border_color(cx.theme().border);

            let pick_folder = cx.listener(move |_, _: &ClickEvent, _, cx| {
                let receiver = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some(t::import::pick_folder().into()),
                });
                cx.spawn(async move |page, cx| {
                    let Ok(Ok(Some(mut paths))) = receiver.await else {
                        return;
                    };
                    if paths.is_empty() {
                        return;
                    }
                    let path: Arc<Path> = paths.remove(0).into();
                    _ = page.update(cx, |page, cx| {
                        page.import_from_path = Some(PathLabel::new(path.clone(), true));
                        page.import_job = None;
                        page.get_import_job(import_from, path, cx);
                    });
                })
                .detach();
            });

            if let Some(path) = &self.import_from_path {
                import_box = import_box.child(path.button("select-folder").on_click(pick_folder));
            } else {
                import_box = import_box.child(
                    Button::new("select-folder")
                        .success()
                        .label(t::import::select_folder::label())
                        .on_click(pick_folder),
                );
            }

            if let Some(import_job) = &self.import_job {
                import_box = import_box.child(
                    h_flex()
                        .gap_2()
                        .text_color(cx.theme().button_success_foreground)
                        .child(PandoraIcon::Check)
                        .child(t::import::detected_files()),
                );
                if import_job.import_accounts {
                    import_box = import_box.child(
                        Checkbox::new("accounts")
                            .label(t::import::import_accounts())
                            .checked(self.import_accounts)
                            .on_click(cx.listener(|page, checked, _, _| {
                                page.import_accounts = *checked;
                            })),
                    );
                }
                let show_servers = !self.in_dialog && !import_job.server_paths.is_empty();
                import_box = import_box
                    .when(!import_job.paths.is_empty(), |box_| {
                        box_.child(
                            Checkbox::new("instances")
                                .label(t::import::import_instances())
                                .checked(self.import_instances)
                                .on_click(cx.listener(|page, checked, _, _| page.import_instances = *checked)),
                        )
                        .when(self.import_instances, |box_| box_.child(self.path_list("client", &import_job.paths, cx)))
                    })
                    .when(show_servers, |box_| {
                        box_.child(
                            Checkbox::new("servers")
                                .label(t::import::import_servers())
                                .checked(self.import_servers)
                                .on_click(cx.listener(|page, checked, _, _| page.import_servers = *checked)),
                        )
                        .when(self.import_servers, |box_| {
                            box_.child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t::import::stop_source_server()),
                            )
                            .child(self.path_list("server", &import_job.server_paths, cx))
                        })
                    });
                let import_accounts = import_job.import_accounts && self.import_accounts;
                let paths = self.selected_paths(&import_job.paths, self.import_instances);
                let server_paths = self.selected_paths(&import_job.server_paths, show_servers && self.import_servers);
                let can_import = import_accounts || !paths.is_empty() || !server_paths.is_empty();
                import_box = import_box.child(
                    Button::new("doimport")
                        .tooltip(match can_import {
                            true => t::import::enabled(import_from.name()),
                            false => t::import::disabled(import_from.name()),
                        })
                        .disabled(!can_import)
                        .success()
                        .label(label.clone())
                        .on_click(cx.listener(move |page, _, window, cx| {
                            let Some(import_job) = &page.import_job else { return };
                            if page.in_dialog {
                                window.close_dialog(cx);
                            }

                            let modal_action = ModalAction::default();

                            page.backend_handle.send(MessageToBackend::ImportFromOtherLauncher {
                                launcher: import_from,
                                import_job: ImportFromOtherLauncherJob {
                                    import_accounts,
                                    root: import_job.root.clone(),
                                    paths: paths.clone(),
                                    server_paths: server_paths.clone(),
                                },
                                modal_action: modal_action.clone(),
                            });

                            let title = SharedString::new(label.clone());
                            crate::modals::generic::show_modal(
                                window,
                                cx,
                                title,
                                t::import::error_importing().into(),
                                modal_action,
                            );
                        })),
                );
            } else if self._get_import_job_task.is_ready() {
                import_box = import_box.child(
                    h_flex()
                        .gap_2()
                        .text_color(cx.theme().button_danger_foreground)
                        .child(PandoraIcon::TriangleAlert)
                        .child(t::import::no_detected_files()),
                );
            } else {
                import_box =
                    import_box.child(h_flex().gap_2().child(Spinner::new()).child(t::import::loading_launcher_data()));
            }

            content = content.child(import_box);
        }

        content
    }
}
