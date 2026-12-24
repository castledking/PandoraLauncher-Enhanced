use bridge::{handle::BackendHandle, java_runtime::JavaRuntimeEntry, message::MessageToBackend};
use gpui::{PathPromptOptions, prelude::*};
use gpui_component::select::SelectState;
use ustr::Ustr;

use super::named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem};

/// The runtime to run on, where `None` means "whatever the Minecraft version asks for".
/// This is deliberately the same shape as the field it fills in, so no conversion is
/// needed at the three places offering the override.
pub type JavaRuntimeChoice = Option<Ustr>;

pub type JavaRuntimeSelect = SelectState<NamedDropdown<JavaRuntimeChoice>>;

/// How to ask the user for a Java of their own. A Flatpak is only handed what was picked, and
/// `bin/java` can't run without the folder it's in, so there it has to be the whole folder.
pub fn jvm_binary_prompt(select_binary: &'static str) -> PathPromptOptions {
    let whole_folder = bridge::launcher::flatpak_id().is_some();
    let message = if whole_folder {
        t::instance::select_java_folder()
    } else {
        select_binary
    };
    PathPromptOptions {
        files: !whole_folder,
        directories: whole_folder,
        multiple: false,
        prompt: Some(message.into()),
    }
}

pub fn default_choice_item() -> NamedDropdownItem<JavaRuntimeChoice> {
    NamedDropdownItem {
        name: DropdownName::translated(t::settings::java::runtime::use_version_default),
        item: None,
    }
}

/// What a picker offers until the runtimes arrive: the version's default, and the saved choice if
/// there is one. A choice missing from the items can't be selected, so without it here the picker
/// would forget the choice before there was anything to match it against.
pub fn initial_items(selected: JavaRuntimeChoice) -> Vec<NamedDropdownItem<JavaRuntimeChoice>> {
    let mut items = vec![default_choice_item()];
    if let Some(component) = selected {
        items.push(NamedDropdownItem {
            name: DropdownName::new(component.as_str()),
            item: selected,
        });
    }
    items
}

/// Turns the backend's list of runtimes into dropdown entries, marking the ones already on
/// disk so it's clear which choice would need a download first.
pub fn runtime_items(runtimes: &[JavaRuntimeEntry]) -> Vec<NamedDropdownItem<JavaRuntimeChoice>> {
    runtimes
        .iter()
        .map(|runtime| {
            let mut name = format!("{} (Java {})", runtime.component, runtime.version);
            if runtime.downloaded {
                name.push_str(" · ");
                name.push_str(t::settings::java::runtime::downloaded());
            }

            NamedDropdownItem {
                name: DropdownName::new(name),
                item: Some(Ustr::from(runtime.component.as_ref())),
            }
        })
        .collect()
}

/// A picker with only the saved choice in it, to be filled once the runtimes arrive. `use_keyed_state` wants the
/// state itself rather than an entity of it, since it does the wrapping.
pub fn empty_select(
    selected: JavaRuntimeChoice,
    window: &mut gpui::Window,
    cx: &mut Context<JavaRuntimeSelect>,
) -> JavaRuntimeSelect {
    let mut state = SelectState::new(NamedDropdown::new(initial_items(selected)), None, window, cx);
    state.set_selected_value(&selected, window, cx);
    state
}

/// Fills a picker, keeping whatever is selected if it's still on offer. A selection that has
/// gone leaves it on the version's default rather than on a runtime that can't be launched,
/// which is also what happens to an instance still pointing at a runtime Mojang retired. An empty
/// list means the runtimes couldn't be fetched, which says nothing about the selection.
pub fn fill_select(
    state: &gpui::Entity<JavaRuntimeSelect>,
    runtimes: &[JavaRuntimeEntry],
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    if runtimes.is_empty() {
        return;
    }

    let mut items = vec![default_choice_item()];
    items.extend(runtime_items(runtimes));

    let selected = state.read(cx).selected_value().copied();
    let selected = match selected {
        Some(selected) if items.iter().any(|item| item.item == selected) => selected,
        _ => None,
    };

    state.update(cx, |state, cx| {
        state.set_items(NamedDropdown::new(items), window, cx);
        state.set_selected_value(&selected, window, cx);
        cx.notify();
    });
}

/// Asks the backend which runtimes it has to offer. Nothing on offer isn't worth an error,
/// so a failed request resolves to an empty list for the caller to render.
pub fn request_runtimes(backend_handle: &BackendHandle) -> tokio::sync::oneshot::Receiver<Vec<JavaRuntimeEntry>> {
    let (send, recv) = tokio::sync::oneshot::channel();
    backend_handle.send(MessageToBackend::GetJavaRuntimes { channel: send });
    recv
}

#[cfg(test)]
mod tests {
    use gpui_component::{IndexPath, select::SelectDelegate};

    use super::*;

    /// Selecting a value that isn't among the items selects nothing, which is how the page used to
    /// lose the saved runtime before the list of them arrived.
    #[test]
    fn saved_runtime_can_be_selected_before_the_list_arrives() {
        let saved = Some(Ustr::from("java-runtime-epsilon"));
        let items = NamedDropdown::new(initial_items(saved));
        assert_eq!(items.position(&saved), Some(IndexPath::default().row(1)));
        assert_eq!(items.position(&None), Some(IndexPath::default().row(0)));
    }

    #[test]
    fn only_the_default_is_offered_without_a_saved_runtime() {
        assert_eq!(initial_items(None).len(), 1);
    }
}
