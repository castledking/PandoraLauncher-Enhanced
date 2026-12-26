use bridge::{handle::BackendHandle, instance::InstanceID, message::MessageToBackend};
use gpui::{prelude::*, *};
use gpui_component::{
    WindowExt,
    button::{Button, ButtonVariants},
    dialog::Dialog,
    h_flex,
    input::{Input, InputState},
    v_flex,
};

use crate::entity::instance::InstanceEntries;

struct MoveInstanceToGroupModalState {
    instance_id: InstanceID,
    title: SharedString,
    backend_handle: BackendHandle,
    existing_groups: Vec<SharedString>,
    new_group_name_input_state: Entity<InputState>,
}

impl MoveInstanceToGroupModalState {
    pub fn new(
        instance_id: InstanceID,
        instance_name: SharedString,
        instances: Entity<InstanceEntries>,
        backend_handle: BackendHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let new_group_name_input_state = cx.new(|cx| InputState::new(window, cx).placeholder("New Group Name"));

        let title = format!("Move \"{}\" to Group", instance_name);

        let entries = instances.read(cx);
        let existing_groups = entries
            .entries
            .get(&instance_id)
            .map(|entry| entries.group_names(entry.read(cx).configuration.kind(), cx))
            .unwrap_or_default();

        Self {
            instance_id,
            title: title.into(),
            backend_handle,
            existing_groups,
            new_group_name_input_state,
        }
    }

    pub fn render(&mut self, dialog: Dialog, _window: &mut Window, cx: &mut Context<Self>) -> Dialog {
        let content =
            v_flex()
                .gap_2()
                .children(self.existing_groups.iter().map(|group| {
                    let group = group.clone();
                    Button::new(group.clone()).label(group.clone()).success().on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.backend_handle.send(MessageToBackend::MoveInstanceToGroup {
                                instance_id: this.instance_id,
                                group: group.clone().into(),
                            });
                            window.close_dialog(cx);
                        },
                    ))
                }))
                .child(Button::new("no-group").label("No Group").success().on_click(cx.listener(
                    |this, _, window, cx| {
                        this.backend_handle.send(MessageToBackend::MoveInstanceToGroup {
                            instance_id: this.instance_id,
                            group: "".into(),
                        });
                        window.close_dialog(cx);
                    },
                )))
                .child(h_flex().gap_2().child(Input::new(&self.new_group_name_input_state)).child(
                    Button::new("create-new").label("Add to New Group").success().on_click(cx.listener(
                        |this, _, window, cx| {
                            let name = this.new_group_name_input_state.read(cx).value();
                            this.backend_handle.send(MessageToBackend::MoveInstanceToGroup {
                                instance_id: this.instance_id,
                                group: name.into(),
                            });
                            window.close_dialog(cx);
                        },
                    )),
                ));

        dialog.overlay_closable(true).title(self.title.clone()).child(content)
    }
}

pub fn open_move_instance_to_group_modal(
    instance_id: InstanceID,
    instance_name: SharedString,
    instances: Entity<InstanceEntries>,
    backend_handle: BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let state = cx.new(|cx| {
        MoveInstanceToGroupModalState::new(instance_id, instance_name, instances, backend_handle, window, cx)
    });

    window.open_dialog(cx, move |modal, window, cx| {
        cx.update_entity(&state, |state, cx| state.render(modal, window, cx))
    });
}
