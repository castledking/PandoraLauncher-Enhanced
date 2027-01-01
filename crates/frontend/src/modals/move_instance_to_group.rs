use gpui::{prelude::*, *};
use gpui_component::{
    WindowExt,
    button::{Button, ButtonVariants},
    dialog::Dialog,
    h_flex,
    input::{Input, InputState},
    notification::NotificationType,
    v_flex,
};

use crate::{
    component::instance_groups::{Member, group_names, put_in_group},
    entity::DataEntities,
    interface_config::GroupsOf,
};

struct MoveToGroupState {
    member: Member,
    title: SharedString,
    data: DataEntities,
    existing_groups: Vec<SharedString>,
    new_group: Entity<InputState>,
}

impl MoveToGroupState {
    fn put(&self, group: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        put_in_group(&self.member, group, &self.data, cx);
        window.close_dialog(cx);
    }

    fn render(&mut self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let content = v_flex()
            .gap_2()
            .children(self.existing_groups.iter().map(|group| {
                let group = group.clone();
                Button::new(group.clone())
                    .label(group.clone())
                    .success()
                    .on_click(cx.listener(move |this, _, window, cx| this.put(Some(&group), window, cx)))
            }))
            .child(
                Button::new("no-group")
                    .label("No Group")
                    .success()
                    .on_click(cx.listener(|this, _, window, cx| this.put(None, window, cx))),
            )
            .child(h_flex().gap_2().child(Input::new(&self.new_group)).child(
                Button::new("create-new").label("Add to New Group").success().on_click(cx.listener(
                    |this, _, window, cx| {
                        let name = this.new_group.read(cx).value();
                        match super::create_group::validate(&name, &this.existing_groups) {
                            Ok(name) => this.put(Some(name), window, cx),
                            Err(message) => {
                                window.push_notification((NotificationType::Error, message), cx);
                            },
                        }
                    },
                )),
            ));

        dialog.overlay_closable(true).title(self.title.clone()).child(content)
    }
}

/// Asks for the group to put something in.
pub(crate) fn open(
    member: Member,
    of: GroupsOf,
    name: SharedString,
    data: DataEntities,
    window: &mut Window,
    cx: &mut App,
) {
    let state = cx.new(|cx| MoveToGroupState {
        member,
        title: format!("Move \"{name}\" to Group").into(),
        existing_groups: group_names(of, &data, cx),
        new_group: cx.new(|cx| InputState::new(window, cx).placeholder("New Group Name")),
        data,
    });
    window.open_dialog(cx, move |modal, _, cx| state.update(cx, |state, cx| state.render(modal, cx)));
}
