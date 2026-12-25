//! The keys that do things in the skin editor, which can all be changed.

use std::{borrow::Cow, collections::BTreeMap};

use gpui::Keystroke;
use serde::{Deserialize, Serialize};
use t::{
    capes::editor::frames,
    skins::editor::{shortcuts as names, tools},
};

use super::Tool;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Brush,
    Noise,
    Fill,
    Clone,
    Eraser,
    Eyedropper,
    Line,
    Rectangle,
    Select,
    SmallerBrush,
    LargerBrush,
    OtherLayer,
    Mirror,
    StayOnFace,
    PaintWith,
    OtherColor,
    Camera,
    ZoomIn,
    ZoomOut,
    ResetView,
    Grid,
    Lighting,
    Model,
    Texture,
    Reference,
    Fullscreen,
    Compare,
    PreviousFrame,
    NextFrame,
    DuplicateFrame,
    PlayFrames,
    Undo,
    Redo,
    Save,
    SaveAs,
    Shortcuts,
}

pub struct Group {
    /// Whether these do nothing for a skin.
    pub only_capes: bool,
    pub name: fn() -> &'static str,
    /// What each of them is called, and the key it has unless that's been changed.
    pub actions: &'static [(Action, fn() -> &'static str, &'static str)],
}

pub const GROUPS: [Group; 5] = [
    Group {
        only_capes: false,
        name: names::tools,
        actions: &[
            (Action::Brush, tools::brush, "b"),
            (Action::Noise, tools::noise, "n"),
            (Action::Fill, tools::fill, "g"),
            (Action::Clone, tools::clone, "c"),
            (Action::Eraser, tools::eraser, "e"),
            (Action::Eyedropper, tools::eyedropper, "i"),
            (Action::Line, tools::line, "j"),
            (Action::Rectangle, tools::rectangle, "k"),
            (Action::Select, tools::select, "a"),
        ],
    },
    Group {
        only_capes: false,
        name: names::painting,
        actions: &[
            (Action::SmallerBrush, names::smaller_brush, "["),
            (Action::LargerBrush, names::larger_brush, "]"),
            (Action::OtherLayer, names::other_layer, "x"),
            (Action::Mirror, names::mirror, "m"),
            (Action::StayOnFace, names::stay_on_face, "l"),
            (Action::PaintWith, names::paint_with, "s"),
            (Action::OtherColor, names::other_color, "w"),
        ],
    },
    Group {
        only_capes: false,
        name: names::view,
        actions: &[
            (Action::Camera, tools::camera, "v"),
            (Action::ZoomIn, names::zoom_in, "+"),
            (Action::ZoomOut, names::zoom_out, "-"),
            (Action::ResetView, names::reset_view, "0"),
            (Action::Grid, names::grid, "h"),
            (Action::Lighting, names::lighting, "t"),
            (Action::Model, names::model, "d"),
            (Action::Texture, names::texture, "u"),
            (Action::Reference, names::reference, "r"),
            (Action::Fullscreen, names::fullscreen, "f"),
            (Action::Compare, names::compare, "o"),
        ],
    },
    Group {
        only_capes: true,
        name: frames::title,
        actions: &[
            (Action::PreviousFrame, frames::previous, ","),
            (Action::NextFrame, frames::next, "."),
            (Action::DuplicateFrame, frames::duplicate, "q"),
            (Action::PlayFrames, frames::play, "p"),
        ],
    },
    Group {
        only_capes: false,
        name: names::edit,
        actions: &[
            (Action::Undo, names::undo, "ctrl-z"),
            (Action::Redo, names::redo, "ctrl-y"),
            (Action::Save, names::save, "ctrl-s"),
            (Action::SaveAs, names::save_as, "ctrl-shift-s"),
            (Action::Shortcuts, names::title, "?"),
        ],
    },
];

/// Keys that work as well, for as long as nothing else has them.
const ALSO: [(&str, Action); 2] = [("ctrl-shift-z", Action::Redo), ("=", Action::ZoomIn)];

impl Action {
    pub fn tool(self) -> Option<Tool> {
        Some(match self {
            Self::Brush => Tool::Brush,
            Self::Noise => Tool::Noise,
            Self::Fill => Tool::Fill,
            Self::Clone => Tool::Clone,
            Self::Eraser => Tool::Eraser,
            Self::Eyedropper => Tool::Eyedropper,
            Self::Line => Tool::Line,
            Self::Rectangle => Tool::Rectangle,
            Self::Select => Tool::Select,
            Self::Camera => Tool::Camera,
            _ => return None,
        })
    }

    fn default_key(self) -> &'static str {
        let mut actions = GROUPS.iter().flat_map(|group| group.actions);
        actions.find(|(action, ..)| *action == self).map_or("", |(.., key)| key)
    }
}

/// The keys that were changed. An action whose key was taken away has an empty one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Shortcuts {
    changed: BTreeMap<Action, String>,
}

impl Shortcuts {
    /// The key for something, or nothing when it has none.
    pub fn key(&self, action: Action) -> &str {
        self.changed.get(&action).map_or(action.default_key(), String::as_str)
    }

    pub fn action(&self, keystroke: &Keystroke) -> Option<Action> {
        let pressed = key_name(keystroke);
        let mut actions = GROUPS.iter().flat_map(|group| group.actions).map(|(action, ..)| *action);
        actions
            .find(|action| self.key(*action) == pressed)
            .or_else(|| ALSO.iter().find(|(key, _)| *key == pressed).map(|(_, action)| *action))
    }

    /// Gives something another key, which whatever had it before goes without.
    pub fn set(&mut self, action: Action, key: String) {
        if !key.is_empty() {
            let actions = GROUPS.iter().flat_map(|group| group.actions).map(|(action, ..)| *action);
            for other in actions.filter(|other| *other != action) {
                if self.key(other) == key {
                    self.changed.insert(other, String::new());
                }
            }
        }
        if key == action.default_key() {
            self.changed.remove(&action);
        } else {
            self.changed.insert(action, key);
        }
    }

    pub fn are_default(&self) -> bool {
        self.changed.is_empty()
    }

    /// A tooltip's text with the key that does the same.
    pub fn hint(&self, text: &str, action: Action) -> String {
        match keycaps(self.key(action)) {
            keys if keys.is_empty() => text.to_owned(),
            keys => format!("{text} ({})", keys.join("+")),
        }
    }
}

/// What a key is saved as. Symbols go by what they type, as where they are and whether they need
/// Shift differs between keyboards.
pub fn key_name(keystroke: &Keystroke) -> String {
    let modifiers = &keystroke.modifiers;
    let held = modifiers.secondary() || modifiers.alt;
    let typed = keystroke.key_char.as_deref().unwrap_or(&keystroke.key);
    let is_symbol = typed.chars().count() == 1 && typed.chars().all(|typed| typed.is_ascii_punctuation());

    let mut name = String::new();
    if modifiers.secondary() {
        name.push_str("ctrl-");
    }
    if modifiers.alt {
        name.push_str("alt-");
    }
    if is_symbol && !held {
        return name + typed;
    }
    if modifiers.shift {
        name.push_str("shift-");
    }
    name + &keystroke.key.to_lowercase()
}

/// A key as the names on the keyboard.
pub fn keycaps(mut key: &str) -> Vec<Cow<'static, str>> {
    let mut caps = Vec::new();
    let control = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };
    for (prefix, cap) in [("ctrl-", control), ("alt-", "Alt"), ("shift-", "Shift")] {
        if let Some(rest) = key.strip_prefix(prefix) {
            key = rest;
            caps.push(cap.into());
        }
    }
    let mut letters = key.chars();
    if let Some(first) = letters.next() {
        caps.push(format!("{}{}", first.to_uppercase(), letters.as_str()).into());
    }
    caps
}

#[cfg(test)]
mod tests {
    use super::{Action, GROUPS, Shortcuts, key_name, keycaps};
    use gpui::{Keystroke, Modifiers};

    fn press(key: &str, typed: Option<&str>, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: typed.map(str::to_owned),
        }
    }

    #[test]
    fn no_two_actions_share_a_key() {
        let shortcuts = Shortcuts::default();
        let actions: Vec<_> = GROUPS.iter().flat_map(|group| group.actions).map(|action| action.0).collect();
        for (at, action) in actions.iter().enumerate() {
            assert!(!shortcuts.key(*action).is_empty());
            for other in &actions[..at] {
                assert_ne!(shortcuts.key(*action), shortcuts.key(*other), "{action:?} and {other:?}");
            }
        }
    }

    #[test]
    fn symbols_go_by_what_they_type() {
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        let control = Modifiers::secondary_key();
        let control_shift = Modifiers { shift: true, ..control };
        for (key, typed, modifiers, name, action) in [
            ("b", Some("b"), Modifiers::default(), "b", Some(Action::Brush)),
            ("b", Some("B"), shift, "shift-b", None),
            ("/", Some("?"), shift, "?", Some(Action::Shortcuts)),
            ("=", Some("+"), shift, "+", Some(Action::ZoomIn)),
            ("=", Some("="), Modifiers::default(), "=", Some(Action::ZoomIn)),
            ("ß", Some("?"), shift, "?", Some(Action::Shortcuts)),
            ("z", None, control, "ctrl-z", Some(Action::Undo)),
            ("z", None, control_shift, "ctrl-shift-z", Some(Action::Redo)),
            ("s", None, control_shift, "ctrl-shift-s", Some(Action::SaveAs)),
            ("space", Some(" "), Modifiers::default(), "space", None),
        ] {
            let keystroke = press(key, typed, modifiers);
            assert_eq!(key_name(&keystroke), name);
            assert_eq!(Shortcuts::default().action(&keystroke), action, "{name}");
        }
    }

    #[test]
    fn a_key_moves_to_what_it_is_given_to() {
        let mut shortcuts = Shortcuts::default();
        shortcuts.set(Action::Line, "b".to_owned());
        assert_eq!((shortcuts.key(Action::Line), shortcuts.key(Action::Brush)), ("b", ""));
        let b = press("b", Some("b"), Modifiers::default());
        assert_eq!(shortcuts.action(&b), Some(Action::Line));

        let saved = serde_json::to_string(&shortcuts).unwrap();
        assert_eq!(saved, r#"{"brush":"","line":"b"}"#);
        assert_eq!(serde_json::from_str::<Shortcuts>(&saved).unwrap(), shortcuts);

        shortcuts.set(Action::Brush, "b".to_owned());
        shortcuts.set(Action::Line, "j".to_owned());
        assert!(shortcuts.are_default());
        assert_eq!(shortcuts.hint("Undo", Action::Undo).contains('Z'), true);
    }

    #[test]
    fn keys_are_shown_as_on_the_keyboard() {
        assert_eq!(keycaps("alt-shift-f5"), ["Alt", "Shift", "F5"]);
        assert_eq!(keycaps("-"), ["-"]);
        assert_eq!(keycaps("delete"), ["Delete"]);
        assert!(keycaps("").is_empty());
    }
}
