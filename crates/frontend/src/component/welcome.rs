use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Icon, StyledExt, h_flex, v_flex};

use crate::{
    component::glass::{glass_pane, has_background},
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
};

/// What a page shows while there's nothing on it yet: what it's for, and the way to start.
#[derive(IntoElement)]
pub struct Welcome {
    icon: AnyElement,
    title: SharedString,
    description: SharedString,
    needed: bool,
    features: Vec<(PandoraIcon, &'static str, &'static str)>,
    actions: Vec<AnyElement>,
}

impl Welcome {
    /// The icon is centered on a 56px tile above the heading.
    pub fn new(icon: impl IntoElement, title: impl Into<SharedString>, description: impl Into<SharedString>) -> Self {
        Self {
            icon: icon.into_any_element(),
            title: title.into(),
            description: description.into(),
            needed: false,
            features: Vec::new(),
            actions: Vec::new(),
        }
    }

    /// Shows the description even with descriptions off, as it says what's to be done first.
    pub fn needed(mut self) -> Self {
        self.needed = true;
        self
    }

    pub fn feature(mut self, icon: PandoraIcon, title: &'static str, description: &'static str) -> Self {
        self.features.push((icon, title, description));
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
}

impl RenderOnce for Welcome {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let explained = InterfaceConfig::get(cx).show_settings_descriptions;
        let compact = window.viewport_size().height < px(640.);
        let theme = cx.theme();
        let over_picture = has_background(cx);
        let secondary = if over_picture {
            theme.muted_foreground.blend(theme.foreground.opacity(0.28))
        } else {
            theme.muted_foreground
        };
        let tile = |size: Pixels| {
            div()
                .flex_shrink_0()
                .size(size)
                .bg(theme.primary.opacity(0.12))
                .text_color(theme.primary)
                .flex()
                .items_center()
                .justify_center()
        };
        let features = self.features.into_iter().map(|(icon, title, description)| {
            h_flex()
                .gap_3()
                .items_start()
                .child(tile(px(32.)).rounded(theme.radius).child(Icon::new(icon).size_4()))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().font_medium().child(title))
                        .child(div().text_xs().text_color(secondary).child(description)),
                )
        });

        // The heading and actions need the same contrast as the feature list. Let the
        // whole panel grow and scroll with the page on smaller windows.
        v_flex()
            .w_full()
            .min_h_full()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .p_4()
            .child(
                v_flex()
                    .relative()
                    .w_full()
                    .max_w(px(460.0))
                    .when(over_picture, |panel| panel.max_w(px(508.)).p_6().child(glass_pane(cx)))
                    .gap_5()
                    .items_center()
                    .when_else(
                        compact,
                        |panel| panel.gap_3().p_4(),
                        |panel| panel.child(tile(px(56.)).rounded_xl().child(self.icon)),
                    )
                    .child(
                        v_flex()
                            .items_center()
                            .gap_1()
                            .child(div().text_xl().font_semibold().text_center().child(self.title))
                            .when(explained || self.needed, |heading| {
                                heading
                                    .child(div().text_sm().text_center().text_color(secondary).child(self.description))
                            }),
                    )
                    .when(explained, |panel| {
                        panel.child(
                            v_flex()
                                .w_full()
                                .gap_3()
                                .p_4()
                                .when(compact, |group| group.p_3().gap_2())
                                .rounded(theme.radius_lg)
                                .border_1()
                                .border_color(theme.border)
                                .when(over_picture, |panel| {
                                    panel
                                        .bg(theme.background.opacity(0.24))
                                        .border_color(theme.foreground.opacity(0.12))
                                })
                                .children(features),
                        )
                    })
                    .child(h_flex().w_full().gap_3().flex_wrap().justify_center().children(self.actions)),
            )
    }
}
