//! The list of keys that do something, for changing them.

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable, StyledExt, WindowExt, button::Button, h_flex, scroll::ScrollableElement, v_flex,
};
use t::skins::editor::shortcuts as names;

use super::SkinEditorPage;
use crate::skin_editor::{
    layout::Kind,
    shortcuts::{Action, GROUPS, Shortcuts, key_name, keycaps},
};

struct ShortcutsDialog {
    page: WeakEntity<SkinEditorPage>,
    shortcuts: Shortcuts,
    /// What the next key pressed is for.
    changing: Option<Action>,
    focus: FocusHandle,
}

impl ShortcutsDialog {
    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.changing.take() else {
            return;
        };
        cx.stop_propagation();
        let key = match event.keystroke.key.as_str() {
            "backspace" | "delete" => String::new(),
            _ => key_name(&event.keystroke),
        };
        self.shortcuts.set(action, key);
        self.apply(cx);
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let shortcuts = self.shortcuts.clone();
        _ = self
            .page
            .update(cx, |page, cx| page.change_prefs(cx, |prefs| prefs.shortcuts = shortcuts));
        cx.notify();
    }
}

fn keys(caps: impl IntoIterator<Item = impl Into<SharedString>>, cx: &App) -> Div {
    let theme = cx.theme();
    let (background, color, border) = (theme.muted, theme.foreground, theme.border);
    h_flex().gap_1().children(caps.into_iter().map(move |cap| {
        div()
            .min_w(px(24.0))
            .px_1p5()
            .rounded_sm()
            .border_1()
            .border_color(border)
            .bg(background)
            .text_color(color)
            .text_center()
            .child(cap.into())
    }))
}

impl Render for ShortcutsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (border, muted, accent) = (cx.theme().border, cx.theme().muted_foreground, cx.theme().list_active_border);
        let heading = |name: &'static str| div().mt_3().mb_1().font_medium().text_color(muted).child(name);
        let row = || h_flex().h_8().justify_between().border_b_1().border_color(border);

        let mouse = [
            (names::rotate(), vec![vec!["Ctrl", names::drag()], vec![names::drag_background()]]),
            (names::pan(), vec![vec!["Shift", names::drag()], vec![names::right_drag()]]),
            (names::zoom(), vec![vec![names::wheel()]]),
            (names::pick_color(), vec![vec!["Alt", names::click()]]),
            (names::straight_line(), vec![vec!["Shift", names::click()]]),
        ];
        let mouse = mouse.into_iter().map(|(name, ways)| {
            row()
                .child(name)
                .child(h_flex().gap_2().children(ways.into_iter().map(|way| keys(way, cx))))
        });

        let capes = self.page.read_with(cx, |page, _| page.kind == Kind::Cape).unwrap_or_default();
        let groups = GROUPS.iter().filter(|group| capes || !group.only_capes).map(|group| {
            v_flex()
                .child(heading((group.name)()))
                .children(group.actions.iter().map(|(action, name, _)| {
                    let action = *action;
                    let changing = self.changing == Some(action);
                    let caps = keycaps(self.shortcuts.key(action));
                    row().child(name()).child(
                        div()
                            .id(name())
                            .min_w(px(32.0))
                            .px_1()
                            .py_0p5()
                            .rounded_sm()
                            .border_1()
                            .border_color(if changing { accent } else { transparent_black() })
                            .cursor_pointer()
                            .hover(|style| style.border_color(accent))
                            .map(|this| match (changing, caps.is_empty()) {
                                (true, _) => this.text_color(muted).child(names::press_a_key()),
                                (false, true) => this.text_color(muted).text_center().child(names::none()),
                                (false, false) => this.child(keys(caps, cx)),
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.changing = (!changing).then_some(action);
                                this.focus.focus(window, cx);
                                cx.notify();
                            })),
                    )
                }))
        });

        v_flex()
            .id("skin-editor-shortcuts")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .gap_2()
            .text_sm()
            .child(
                h_flex()
                    .gap_4()
                    .justify_between()
                    .child(div().flex_1().min_w_0().text_color(muted).child(names::description()))
                    .child(
                        Button::new("reset-shortcuts")
                            .label(names::reset())
                            .small()
                            .outline()
                            .disabled(self.shortcuts.are_default())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.changing = None;
                                this.shortcuts = Shortcuts::default();
                                this.apply(cx);
                            })),
                    ),
            )
            .child(
                v_flex().h(px(440.0)).child(
                    v_flex()
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(v_flex().pr_4().child(heading(names::mouse())).children(mouse).children(groups)),
                ),
            )
    }
}

impl SkinEditorPage {
    pub(super) fn open_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let shortcuts = self.prefs.shortcuts.clone();
        let dialog = cx.new(|cx| ShortcutsDialog {
            page,
            shortcuts,
            changing: None,
            focus: cx.focus_handle(),
        });
        window.open_dialog(cx, move |this, _, _| this.title(names::title()).w(px(520.0)).child(dialog.clone()));
    }
}
