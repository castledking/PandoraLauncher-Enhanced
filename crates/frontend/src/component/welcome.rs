use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Icon, StyledExt, h_flex, v_flex};

use crate::icon::PandoraIcon;

/// What a page shows while there's nothing on it yet: what it's for, and the way to start.
#[derive(IntoElement)]
pub struct Welcome {
    icon: AnyElement,
    title: SharedString,
    description: SharedString,
    features: Vec<(PandoraIcon, &'static str, &'static str)>,
    actions: Vec<AnyElement>,
}

impl Welcome {
    /// `icon` stands on a tinted tile, so it should be about half of 64px.
    pub fn new(icon: impl IntoElement, title: impl Into<SharedString>, description: impl Into<SharedString>) -> Self {
        Self {
            icon: icon.into_any_element(),
            title: title.into(),
            description: description.into(),
            features: Vec::new(),
            actions: Vec::new(),
        }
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
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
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
                        .child(div().text_xs().text_color(theme.muted_foreground).child(description)),
                )
        });

        div().size_full().flex().items_center().justify_center().p_8().child(
            v_flex()
                .max_w(px(460.0))
                .gap_6()
                .items_center()
                .child(tile(px(64.)).rounded_xl().child(self.icon))
                .child(
                    v_flex()
                        .items_center()
                        .gap_1()
                        .child(div().text_xl().font_semibold().text_center().child(self.title))
                        .child(
                            div().text_sm().text_center().text_color(theme.muted_foreground).child(self.description),
                        ),
                )
                .child(
                    v_flex()
                        .w_full()
                        .gap_3()
                        .p_4()
                        .rounded(theme.radius_lg)
                        .border_1()
                        .border_color(theme.border)
                        .children(features),
                )
                .child(h_flex().gap_3().flex_wrap().justify_center().children(self.actions)),
        )
    }
}
