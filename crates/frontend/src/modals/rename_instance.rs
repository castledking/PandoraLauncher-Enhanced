use bridge::{
    handle::BackendHandle,
    hytale::{HytaleServerId, HytaleServerSettings},
    instance::InstanceID,
    message::MessageToBackend,
    modal_action::ModalAction,
};
use gpui::{prelude::*, *};
use gpui_component::{
    WindowExt,
    button::{Button, ButtonVariants},
    dialog::Confirm,
    h_flex,
    input::{Input, InputState},
    notification::NotificationType,
    v_flex,
};

use crate::{entity::DataEntities, pages::hytale_servers_page::server_busy};

pub fn open_rename_instance(
    instance: InstanceID,
    instance_name: SharedString,
    backend_handle: BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    open_rename_dialog(instance_name, window, cx, move |name, _, _| {
        if name.is_empty() {
            return Err("Name cannot be empty");
        }
        if name.contains('/') || name.contains('\\') {
            return Err("Name must not contain path separators");
        }
        backend_handle.send(MessageToBackend::RenameInstance {
            id: instance,
            name: name.into(),
        });
        Ok(())
    });
}

pub fn open_rename_hytale_server(id: HytaleServerId, data: DataEntities, window: &mut Window, cx: &mut App) {
    let Some(server) = data.hytale_servers.read(cx).get(id) else {
        return;
    };
    if server_busy(server) {
        window
            .push_notification((NotificationType::Error, SharedString::from(t::hytale::server::rename_stopped())), cx);
        return;
    }

    let current_name = SharedString::new(server.name.clone());
    open_rename_dialog(current_name, window, cx, move |name, window, cx| {
        // The server may have started or acquired new settings while the dialog was open.
        let servers = data.hytale_servers.read(cx);
        let server = servers.get(id).ok_or_else(t::hytale::browse::server_missing)?;
        if server_busy(server) {
            return Err(t::hytale::server::rename_stopped());
        }
        if !crate::is_valid_instance_name(name) || name.starts_with('.') {
            return Err(t::hytale::server::name_invalid());
        }
        if servers
            .servers
            .iter()
            .any(|other| other.id != id && other.name.eq_ignore_ascii_case(name))
        {
            return Err(t::hytale::server::name_taken());
        }

        let settings = HytaleServerSettings::of(name.into(), &server.configuration);
        let modal_action = ModalAction::default();
        data.backend_handle.send(MessageToBackend::SaveHytaleServerSettings {
            id,
            settings,
            modal_action: modal_action.clone(),
        });
        super::generic::show_notification(window, cx, t::common::rename().into(), modal_action);
        Ok(())
    });
}

pub fn open_rename_dialog(
    current_name: SharedString,
    window: &mut Window,
    cx: &mut App,
    rename: impl Fn(&str, &mut Window, &mut App) -> Result<(), &'static str> + Clone + 'static,
) {
    let label = t::common::rename();
    let current = current_name.clone();
    open_name_dialog(label, label, current_name, window, cx, move |name, window, cx| {
        if name == current.as_ref() {
            return Ok(());
        }
        rename(name, window, cx)
    });
}

/// Asks for a name, starting with a suggested one.
pub fn open_name_dialog(
    title: &'static str,
    confirm: &'static str,
    suggested: SharedString,
    window: &mut Window,
    cx: &mut App,
    accept: impl Fn(&str, &mut Window, &mut App) -> Result<(), &'static str> + Clone + 'static,
) {
    let input_state = cx.new(|cx| InputState::new(window, cx));
    input_state.update(cx, |state, cx| {
        state.set_value(suggested, window, cx);
    });

    let focus_input = input_state.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let content = v_flex().gap_4().child(Input::new(&input_state)).child(
            h_flex()
                .gap_2()
                .justify_end()
                .child(Button::new("cancel").label(t::common::cancel()).on_click({
                    move |_, window, cx| {
                        window.close_dialog(cx);
                    }
                }))
                .child(
                    Button::new("rename")
                        .label(confirm)
                        .success()
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(Confirm { secondary: false }), cx)),
                ),
        );

        let accept = accept.clone();
        let input_state = input_state.clone();
        dialog.title(title).child(content).on_ok(move |_, window, cx| {
            let input = input_state.read(cx).value();
            if let Err(message) = accept(input.trim(), window, cx) {
                window.push_notification((NotificationType::Error, SharedString::from(message)), cx);
                return false;
            }
            true
        })
    });
    focus_input.update(cx, |state, cx| {
        state.focus(window, cx);
        state.select_all(window, cx);
    });
}
