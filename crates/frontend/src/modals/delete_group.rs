use bridge::message::MessageToBackend;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, WindowExt,
    button::{Button, ButtonVariants},
    v_flex,
};

use crate::{
    component::instance_groups::{Group, Member},
    interface_config::{GroupsOf, InterfaceConfig},
};

/// Confirms deleting every instance in a group, naming each one so nothing goes by surprise.
pub(crate) fn open_delete_group(group: Group, window: &mut Window, cx: &mut App) {
    let group_name = group.label();
    let Group { of, members, data, .. } = group;
    let title: SharedString = t::instance::group::delete_dialog::title(&group_name).into();
    let confirm: SharedString = t::instance::group::delete_dialog::confirm(members.len()).into();

    window.open_dialog(cx, move |dialog, _, cx| {
        let names = v_flex()
            .gap_1()
            .pl_2()
            .text_color(cx.theme().muted_foreground)
            .children(members.iter().map(|(_, name)| format!("• {name}")));

        let delete = Button::new("delete-group").danger().label(confirm.clone()).on_click({
            let members = members.clone();
            let data = data.clone();
            let group_name = group_name.clone();
            move |_, window, cx| {
                let mut horizon = Vec::new();
                for (member, _) in &members {
                    match member {
                        Member::Minecraft(id) => {
                            data.backend_handle.send(MessageToBackend::DeleteInstance { id: *id });
                        },
                        // Together, as its launcher does one at a time
                        Member::Horizon(_, id) => horizon.push(id.clone()),
                    }
                }
                InterfaceConfig::get_mut(cx).forget_group(of, &group_name);
                window.close_all_dialogs(cx);
                crate::pages::horizon::list::delete_all(horizon, &data, window, cx);
            }
        });

        dialog.title(title.clone()).child(
            v_flex()
                .gap_3()
                .child(match of {
                    GroupsOf::Minecraft(_) => t::instance::group::delete_dialog::warning(),
                    GroupsOf::Horizon(_) => t::horizon::instances::delete_group_desc(),
                })
                .child(names)
                .child(delete),
        )
    });
}
