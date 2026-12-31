use gpui::{App, SharedString, Window};

use super::{create_group::validate, rename_instance::open_rename_dialog};
use crate::{
    component::instance_groups::{group_members, group_names, put_in_group},
    entity::DataEntities,
    interface_config::{GroupsOf, InterfaceConfig},
};

/// Gives a group another name, along with everything that's in it.
pub fn open(of: GroupsOf, group: SharedString, data: DataEntities, window: &mut Window, cx: &mut App) {
    open_rename_dialog(group.clone(), window, cx, move |name, window, cx| {
        let mut others = group_names(of, &data, cx);
        others.retain(|other| *other != group);
        let name = validate(name, &others)?;
        for member in group_members(of, &group, &data, cx) {
            put_in_group(&member, Some(name), &data, cx);
        }
        InterfaceConfig::get_mut(cx).rename_group(of, &group, name.to_owned().into());
        window.refresh();
        Ok(())
    });
}
