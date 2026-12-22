use std::sync::{Arc, atomic::AtomicBool};

use bridge::{
    instance::InstanceStatus,
    message::{BridgeNotificationType, MessageToFrontend},
    quit::QuitCoordinator,
};
use gpui::{AnyWindowHandle, App, SharedString, Window};
use gpui_component::{
    WindowExt,
    notification::{Notification, NotificationType},
};

use crate::{
    entity::{
        DataEntities,
        account::AccountEntries,
        instance::{ContentStates, InstanceEntries},
        metadata::FrontendMetadata,
    },
    interface_config::InterfaceConfig,
    modals::update_prompt::{self, PendingRestart, PendingUpdate},
};

pub struct Processor {
    data: DataEntities,
    main_window_handle: Option<AnyWindowHandle>,
    main_window_hidden: Arc<AtomicBool>,
    waiting_for_window: Vec<MessageToFrontend>,
    quit_coordinator: QuitCoordinator,
}

impl Processor {
    pub fn new(data: DataEntities, main_window_hidden: Arc<AtomicBool>, quit_coordinator: QuitCoordinator) -> Self {
        Self {
            data,
            main_window_handle: None,
            main_window_hidden,
            waiting_for_window: Vec::new(),
            quit_coordinator,
        }
    }

    pub fn set_main_window_handle(&mut self, window: AnyWindowHandle, cx: &mut App) {
        self.main_window_handle = Some(window);
        self.process_messages_waiting_for_window(cx);
    }

    pub fn process_messages_waiting_for_window(&mut self, cx: &mut App) {
        for message in std::mem::take(&mut self.waiting_for_window) {
            self.process(message, cx);
        }
    }

    #[inline(always)]
    pub fn with_main_window(
        &mut self,
        message: MessageToFrontend,
        cx: &mut App,
        func: impl FnOnce(&mut Processor, MessageToFrontend, &mut Window, &mut App),
    ) {
        let Some(handle) = self.main_window_handle else {
            self.waiting_for_window.push(message);
            return;
        };

        // The user can close the main window while a server keeps the backend alive. In that
        // case the handle is still present but no longer updates, so retain the message for the
        // next main window instead of silently dropping it.
        let mut message = Some(message);
        if handle
            .update(cx, |_, window, cx| {
                if let Some(message) = message.take() {
                    (func)(self, message, window, cx);
                }
            })
            .is_err()
        {
            self.main_window_handle = None;
            if let Some(message) = message {
                self.waiting_for_window.push(message);
            }
        }
    }

    /// Someone opening the launcher while this one runs means to open what's installed now. If
    /// that isn't this version any more, because it was updated or reinstalled underneath us,
    /// they'd otherwise be handed this old one without a word.
    fn offer_restart_if_replaced(&self, cx: &mut App) {
        let install = bridge::launcher::current();
        let Some(handle) = self.main_window_handle else {
            return;
        };
        if !install.has_been_replaced() {
            return;
        }

        let restart = PendingRestart {
            relaunch: install.executable.clone().into(),
            version: None,
        };
        _ = handle.update(cx, |_, window, cx| {
            update_prompt::offer_restart(restart, &self.data, window, cx);
        });
    }

    pub fn process(&mut self, message: MessageToFrontend, cx: &mut App) {
        match message {
            MessageToFrontend::AccountsUpdated {
                accounts,
                selected_account,
            } => {
                AccountEntries::set(&self.data.accounts, accounts, selected_account, cx);
            },
            MessageToFrontend::InstanceAdded {
                id,
                name,
                icon,
                root_path,
                dot_minecraft_folder,
                configuration,
                playtime,
                worlds_state,
                servers_state,
                screenshots_state,
                content_states,
            } => {
                InstanceEntries::add(
                    &self.data.instances,
                    id,
                    name.as_str().into(),
                    icon,
                    root_path,
                    dot_minecraft_folder,
                    configuration,
                    playtime,
                    worlds_state,
                    servers_state,
                    screenshots_state,
                    ContentStates::new(id, content_states, self.data.backend_handle.clone()),
                    cx,
                );
                crate::interface_config::migrate_instance_group(id, &self.data.backend_handle, cx);
            },
            MessageToFrontend::InstanceDeletionStarted { .. } => {
                self.with_main_window(message, cx, |_, message, window, cx| {
                    let MessageToFrontend::InstanceDeletionStarted { name, action } = message else {
                        unreachable!();
                    };
                    let notification = Notification::new()
                        .title(t::instance::deletion::progress(name.as_str()))
                        .placement(gpui::Anchor::BottomRight)
                        .delivery(gpui_component::notification::NotificationDelivery::InApp);
                    crate::modals::generic::show_notification_with_note(
                        window,
                        cx,
                        t::instance::deletion::error().into(),
                        action,
                        notification,
                    );
                });
            },
            MessageToFrontend::InstanceRemoved { id } => {
                InstanceEntries::remove(&self.data.instances, id, false, cx);
            },
            MessageToFrontend::InstanceDeleted { id } => {
                InstanceEntries::remove(&self.data.instances, id, true, cx);
            },
            MessageToFrontend::InstanceModified {
                id,
                name,
                icon,
                root_path,
                dot_minecraft_folder,
                configuration,
                playtime,
                status,
            } => {
                // Hiding the launcher makes sense while playing, but a server is managed from the
                // launcher, so starting one must not take the window away
                let is_server = configuration.server.is_some();
                if status == InstanceStatus::Running && !is_server {
                    if InterfaceConfig::get(cx).hide_main_window_on_launch {
                        if let Some(handle) = self.main_window_handle.take() {
                            self.main_window_hidden.store(true, std::sync::atomic::Ordering::SeqCst);
                            _ = handle.update(cx, |_, window, _| {
                                window.remove_window();
                            });
                        }
                    }
                } else if status == InstanceStatus::NotRunning {
                    if self.main_window_handle.is_none()
                        && self.main_window_hidden.load(std::sync::atomic::Ordering::SeqCst)
                    {
                        self.main_window_handle = Some(crate::open_main_window(&self.data, cx));
                        self.main_window_hidden.store(false, std::sync::atomic::Ordering::SeqCst);
                        self.process_messages_waiting_for_window(cx);

                        // The game being gone is what lets the backend quit, so the window
                        // coming back has to hold the launcher up again before that lands
                        crate::sync_quit_state(&self.quit_coordinator, &self.main_window_hidden, cx);
                    }
                }

                InstanceEntries::modify(
                    &self.data.instances,
                    id,
                    name.as_str().into(),
                    icon,
                    root_path,
                    dot_minecraft_folder,
                    configuration,
                    playtime,
                    status,
                    cx,
                );
            },
            MessageToFrontend::InstancePlaytimeUpdated { id, playtime } => {
                InstanceEntries::set_playtime(&self.data.instances, id, playtime, cx);
            },
            MessageToFrontend::InstanceWorldsUpdated { id, worlds } => {
                InstanceEntries::set_worlds(&self.data.instances, id, worlds, cx);
            },
            MessageToFrontend::InstanceServersUpdated { id, servers } => {
                InstanceEntries::set_servers(&self.data.instances, id, servers, cx);
            },
            MessageToFrontend::InstanceScreenshotsUpdated { id, screenshots } => {
                InstanceEntries::set_screenshots(&self.data.instances, id, screenshots, cx);
            },
            MessageToFrontend::HytaleServersUpdated { servers } => {
                self.data.hytale_servers.update(cx, |entries, cx| {
                    if !InterfaceConfig::get(cx).hytale_server_order.is_empty() {
                        let names = servers
                            .iter()
                            .map(|server| (server.id, &server.name))
                            .collect::<rustc_hash::FxHashMap<_, _>>();
                        for previous in entries.servers.iter() {
                            let current = names.get(&previous.id).copied();
                            if current == Some(&previous.name) {
                                continue;
                            }
                            crate::component::list_order::update_order_key(
                                &mut InterfaceConfig::get_mut(cx).hytale_server_order,
                                &previous.name,
                                current.cloned().map(SharedString::from),
                            );
                        }
                    }
                    entries.servers = servers;
                    cx.notify();
                });
            },
            MessageToFrontend::HytaleAccountUpdated { state } => {
                self.data.hytale_account.update(cx, |account, cx| {
                    account.state = state;
                    cx.notify();
                });
            },
            MessageToFrontend::InstanceContentUpdated {
                id,
                content_folder,
                content,
            } => {
                InstanceEntries::set_content(&self.data.instances, id, content_folder, content, cx);
            },
            MessageToFrontend::ContentTagsUpdated { tags } => {
                // Every content list and the global labels page re-work their labels on render
                cx.set_global(crate::component::content_label::ContentTagsGlobal(tags));
                cx.refresh_windows();
            },
            MessageToFrontend::AddNotification { .. } => {
                self.with_main_window(message, cx, |_, message, window, cx| {
                    let MessageToFrontend::AddNotification {
                        notification_type,
                        message,
                    } = message
                    else {
                        unreachable!();
                    };

                    let notification_type = match notification_type {
                        BridgeNotificationType::Success => NotificationType::Success,
                        BridgeNotificationType::Info => NotificationType::Info,
                        BridgeNotificationType::Error => NotificationType::Error,
                        BridgeNotificationType::Warning => NotificationType::Warning,
                    };
                    let mut notification: Notification = (notification_type, SharedString::from(message)).into();
                    if let NotificationType::Error = notification_type {
                        notification = notification.autohide(false);
                    }
                    window.push_notification(notification, cx);
                });
            },
            MessageToFrontend::Refresh => {
                let Some(handle) = self.main_window_handle else {
                    return;
                };
                _ = handle.update(cx, |_, window, _| {
                    window.refresh();
                });
            },
            MessageToFrontend::Quit => {
                cx.quit();
            },
            MessageToFrontend::CloseModal => {
                let Some(handle) = self.main_window_handle else {
                    return;
                };
                _ = handle.update(cx, |_, window, cx| {
                    window.close_all_dialogs(cx);
                });
            },
            MessageToFrontend::MoveInstanceToTop { id } => {
                InstanceEntries::move_to_top(&self.data.instances, id, cx);
            },
            MessageToFrontend::MetadataResult {
                request,
                result,
                keep_alive_handle,
            } => {
                FrontendMetadata::set(&self.data.metadata, request, result, keep_alive_handle, cx);
            },
            MessageToFrontend::SkinLibraryUpdated { skin_library } => {
                self.data.set_skin_library(skin_library, cx);
            },
            MessageToFrontend::UpdateAvailable { .. } => {
                self.with_main_window(message, cx, |_, message, window, cx| {
                    let MessageToFrontend::UpdateAvailable { update } = message else {
                        unreachable!();
                    };

                    update_prompt::set_pending_update(PendingUpdate::Available(update), window, cx);
                });
            },
            MessageToFrontend::UpdateInstalled { .. } => {
                self.with_main_window(message, cx, |processor, message, window, cx| {
                    let MessageToFrontend::UpdateInstalled { version, relaunch } = message else {
                        unreachable!();
                    };

                    let restart = PendingRestart {
                        relaunch: relaunch.into(),
                        version: Some(version),
                    };
                    update_prompt::update_installed(restart, &processor.data, window, cx);
                });
            },
            MessageToFrontend::ManualCurseforgeDownloadsRequired { request: _ } => {
                self.with_main_window(message, cx, |_processor, message, window, cx| {
                    let MessageToFrontend::ManualCurseforgeDownloadsRequired { request } = message else {
                        unreachable!()
                    };
                    crate::modals::manual_curseforge_downloads::open(request, window, cx);
                });
            },
            MessageToFrontend::OpenOrFocusMainWindow => {
                if let Some(handle) = self.main_window_handle {
                    let res = handle.update(cx, |_, window, _| {
                        window.activate_window();
                    });
                    if res.is_ok() {
                        crate::sync_quit_state(&self.quit_coordinator, &self.main_window_hidden, cx);
                        self.offer_restart_if_replaced(cx);
                        return;
                    }
                }

                self.main_window_handle = Some(crate::open_main_window(&self.data, cx));
                self.main_window_hidden.store(false, std::sync::atomic::Ordering::SeqCst);
                self.process_messages_waiting_for_window(cx);
                crate::sync_quit_state(&self.quit_coordinator, &self.main_window_hidden, cx);
                self.offer_restart_if_replaced(cx);
            },
            MessageToFrontend::OpenUrl { url } => {
                cx.open_url(&url);
            },
            MessageToFrontend::RevealInstalledContent { .. } => {
                self.with_main_window(message, cx, |this, message, window, cx| {
                    let MessageToFrontend::RevealInstalledContent {
                        id,
                        content_folder,
                        filenames,
                    } = message
                    else {
                        unreachable!();
                    };

                    crate::component::file_drop::set_pending_reveal(id, content_folder, filenames, cx);

                    let Some(entry) = this.data.instances.read(cx).entries.get(&id).cloned() else {
                        return;
                    };
                    let (name, is_server) = {
                        let entry = entry.read(cx);
                        (entry.name.clone(), entry.configuration.server.is_some())
                    };

                    if is_server {
                        let target_page = crate::ui::PageType::ServerPage { name };
                        if crate::interface_config::InterfaceConfig::get(cx).main_page != target_page {
                            crate::root::switch_page(target_page, &[crate::ui::PageType::Servers], window, cx);
                        }
                    } else {
                        let subpage = match content_folder {
                            bridge::instance::ContentFolder::Mods | bridge::instance::ContentFolder::Plugins => {
                                crate::pages::instance::instance_page::InstanceSubpageType::Mods
                            },
                            bridge::instance::ContentFolder::ResourcePacks => {
                                crate::pages::instance::instance_page::InstanceSubpageType::ResourcePacks
                            },
                            bridge::instance::ContentFolder::Shaders => {
                                crate::pages::instance::instance_page::InstanceSubpageType::Shaders
                            },
                            bridge::instance::ContentFolder::Datapacks => {
                                crate::pages::instance::instance_page::InstanceSubpageType::Datapacks
                            },
                        };
                        crate::interface_config::InterfaceConfig::get_mut(cx).instance_subpage = subpage;

                        let target_page = crate::ui::PageType::InstancePage { name };
                        if crate::interface_config::InterfaceConfig::get(cx).main_page != target_page {
                            crate::root::switch_page(target_page, &[crate::ui::PageType::Instances], window, cx);
                        }
                    }

                    window.refresh();
                });
            },
            MessageToFrontend::RootFolderChanged { new_path } => {
                crate::init_launcher_dir(cx, new_path);
                InterfaceConfig::apply_theme(cx, false);
            },
        }
    }
}
