use bridge::message::MessageToBackend;
use gpui::{App, SharedString, Window};
use schema::game::InstanceKind;

use super::{create_group::validate, rename_instance::open_rename_dialog};
use crate::{entity::DataEntities, interface_config::InterfaceConfig};

/// Gives a group another name, along with everything that's in it.
pub fn open(kind: InstanceKind, group: SharedString, data: DataEntities, window: &mut Window, cx: &mut App) {
    open_rename_dialog(group.clone(), window, cx, move |name, window, cx| {
        let instances = data.instances.read(cx);
        let mut others = instances.group_names(kind, cx);
        others.retain(|other| *other != group);
        let name = validate(name, &others)?;
        for instance in instances.group_members(kind, &group, cx) {
            data.backend_handle.send(MessageToBackend::MoveInstanceToGroup {
                instance_id: instance,
                group: name.into(),
            });
        }
        InterfaceConfig::get_mut(cx).rename_group(kind, &group, name.into());
        window.refresh();
        Ok(())
    });
}
