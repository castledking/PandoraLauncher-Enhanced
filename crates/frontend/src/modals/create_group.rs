use gpui::{prelude::*, *};
use gpui_component::{
    WindowExt,
    button::{Button, ButtonVariants},
    dialog::Confirm,
    h_flex,
    input::{Input, InputState},
    notification::NotificationType,
};
use schema::game::InstanceKind;

use crate::{
    entity::instance::InstanceEntries,
    interface_config::{InterfaceConfig, ViewMode},
};

fn validate<'a>(input: &'a str, existing: &[SharedString]) -> Result<&'a str, &'static str> {
    let name = input.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("No Group") {
        return Err(t::instance::group::invalid());
    }
    if existing.iter().any(|group| group.eq_ignore_ascii_case(name)) {
        return Err(t::instance::group::duplicate());
    }
    Ok(name)
}

pub fn open(kind: InstanceKind, instances: Entity<InstanceEntries>, window: &mut Window, cx: &mut App) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(t::instance::group::name()));
    let focus = input.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let buttons = h_flex()
            .gap_2()
            .justify_end()
            .child(
                Button::new("cancel")
                    .label(t::common::cancel())
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("create-group")
                    .success()
                    .label(t::instance::group::create())
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(Confirm { secondary: false }), cx)),
            );
        let input = input.clone();
        let instances = instances.clone();
        dialog
            .title(t::instance::group::new())
            .child(Input::new(&input))
            .footer(buttons)
            .on_ok(move |_, window, cx| {
                let value = input.read(cx).value();
                let name = match validate(&value, &instances.read(cx).group_names(kind, cx)) {
                    Ok(name) => name,
                    Err(message) => {
                        window.push_notification((NotificationType::Error, message), cx);
                        return false;
                    },
                };
                let config = InterfaceConfig::get_mut(cx);
                config.save_group(kind, name.to_owned().into());
                let view = match kind {
                    InstanceKind::Client => config.instances_view_mode,
                    InstanceKind::DedicatedServer => config.servers_view_mode,
                };
                if view != ViewMode::Cards {
                    window.push_notification((NotificationType::Success, t::instance::group::created()), cx);
                }
                window.refresh();
                true
            })
    });
    focus.update(cx, |input, cx| input.focus(window, cx));
}

#[cfg(test)]
mod tests {
    use super::{SharedString, validate};

    #[test]
    fn trims_names_and_rejects_empty_reserved_and_duplicate_groups() {
        let groups = [SharedString::from("Survival")];
        for name in ["  ", " No Group ", " survival "] {
            assert!(validate(name, &groups).is_err());
        }
        assert_eq!(validate("  Family SMP ", &groups).unwrap(), "Family SMP");
    }
}
