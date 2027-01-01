use bridge::message::MessageToBackend;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, WindowExt,
    button::{Button, ButtonVariants},
    notification::NotificationType,
    v_flex,
};

use crate::{
    component::instance_groups::{Group, Member},
    entity::DataEntities,
    interface_config::{GroupsOf, InterfaceConfig},
};

fn can_delete(members: &[(Member, SharedString)], group: &str, data: &DataEntities, cx: &App) -> bool {
    members.iter().all(|(member, _)| match member {
        Member::Minecraft(_) => true,
        Member::Horizon(kind, key) => {
            let current = InterfaceConfig::get(cx).horizon_groups(*kind).members.get(key);
            *kind == schema::game::InstanceKind::Client
                && current.is_some_and(|name| name.as_ref() == group)
                && data.horizon.read(cx).deletable_member(key).is_some()
        },
    })
}

/// Confirms deleting every instance in a group, naming each one so nothing goes by surprise.
pub(crate) fn open_delete_group(group: Group, window: &mut Window, cx: &mut App) {
    let group_name = group.label();
    let Group { of, members, data, .. } = group;
    if !can_delete(&members, &group_name, &data, cx) {
        window.push_notification((NotificationType::Warning, t::horizon::instances::group_changed()), cx);
        return;
    }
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
                window.close_all_dialogs(cx);
                if !can_delete(&members, &group_name, &data, cx) {
                    window.push_notification((NotificationType::Warning, t::horizon::instances::group_changed()), cx);
                    return;
                }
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
                match of {
                    GroupsOf::Minecraft(_) => InterfaceConfig::get_mut(cx).forget_group(of, &group_name),
                    GroupsOf::Horizon(_) => {
                        crate::pages::horizon::list::delete_all(horizon, group_name.clone(), &data, window, cx);
                    },
                }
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
