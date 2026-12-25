//! Choosing which parts of a player model are drawn, and whether that's the body or what's worn
//! over it.

use std::rc::Rc;

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex, v_flex,
};

use crate::{icon::PandoraIcon, skin_renderer::BodyPartType};

/// The width of a column of check boxes.
const COLUMN: Pixels = px(36.0);

type OnChange = Rc<dyn Fn(Vec<BodyPartType>, &mut Window, &mut App)>;

/// A row for each body part, with a check box for the part itself and one for its overlay.
#[derive(IntoElement)]
pub struct LayerToggles {
    hidden: Vec<BodyPartType>,
    /// Whether the cape has an overlay that can be hidden, if there's a row for it at all.
    cape: Option<bool>,
    on_change: OnChange,
}

impl LayerToggles {
    /// `on_change` is given the parts that are hidden from then on.
    pub fn new(
        hidden: Vec<BodyPartType>,
        on_change: impl Fn(Vec<BodyPartType>, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            hidden,
            cape: None,
            on_change: Rc::new(on_change),
        }
    }

    /// Adds a row for the cape. Only capes made with Pandora can have an overlay, so for others
    /// that check box is greyed out.
    pub fn cape(mut self, from_pandora: bool) -> Self {
        self.cape = Some(from_pandora);
        self
    }

    fn shown(&self, part: BodyPartType) -> bool {
        !self.hidden.contains(&part)
    }

    /// Hides these parts when any of them is showing, and otherwise shows them all.
    fn toggle(&self, parts: Vec<BodyPartType>) -> impl Fn(&mut Window, &mut App) + 'static {
        let mut hidden = self.hidden.clone();
        let any_shown = parts.iter().any(|part| self.shown(*part));
        hidden.retain(|part| !parts.contains(part));
        if any_shown {
            hidden.extend(parts);
        }
        let on_change = self.on_change.clone();
        move |window, cx| on_change(hidden.clone(), window, cx)
    }

    /// A check box for a part, greyed out with the reason if there is one.
    fn check(&self, part: BodyPartType, unavailable: Option<&'static str>) -> impl IntoElement {
        let toggle = self.toggle(vec![part]);
        h_flex().w(COLUMN).justify_center().child(
            Checkbox::new(SharedString::from(format!("layer-{part:?}")))
                .checked(unavailable.is_none() && self.shown(part))
                .disabled(unavailable.is_some())
                .when_some(unavailable, |this, reason| this.tooltip(reason))
                .on_click(move |_, window, cx| toggle(window, cx)),
        )
    }

    /// The icon over a column, which toggles all of it.
    fn heading(
        &self,
        id: &'static str,
        icon: PandoraIcon,
        tooltip: &'static str,
        parts: Vec<BodyPartType>,
    ) -> impl IntoElement {
        let toggle = self.toggle(parts);
        h_flex().w(COLUMN).justify_center().child(
            Button::new(id)
                .ghost()
                .compact()
                .small()
                .icon(icon)
                .tooltip(tooltip)
                .on_click(move |_, window, cx| toggle(window, cx)),
        )
    }
}

impl RenderOnce for LayerToggles {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        use t::skins::player_model::overlay;

        let names = [
            overlay::head(),
            overlay::body(),
            overlay::right_arm(),
            overlay::left_arm(),
            overlay::right_leg(),
            overlay::left_leg(),
        ];
        let hover = cx.theme().accent;
        let radius = cx.theme().radius;
        let row = |name: &'static str, base: BodyPartType, overlay: BodyPartType, unavailable: Option<&'static str>| {
            let mut parts = vec![base];
            if unavailable.is_none() {
                parts.push(overlay);
            }
            let toggle = self.toggle(parts);
            h_flex()
                .h_7()
                .child(
                    div()
                        .id(SharedString::from(format!("layer-row-{base:?}")))
                        .flex_1()
                        .min_w(px(104.0))
                        .px_2()
                        .py_0p5()
                        .rounded(radius)
                        .cursor_pointer()
                        .hover(|style| style.bg(hover))
                        .child(name)
                        .on_click(move |_, window, cx| toggle(window, cx)),
                )
                .child(self.check(base, None))
                .child(self.check(overlay, unavailable))
        };

        v_flex()
            .text_sm()
            .child(
                h_flex()
                    .h_8()
                    .mb_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1().px_2().font_medium().child(overlay::toggle()))
                    .child(self.heading(
                        "layers-body",
                        PandoraIcon::Bone,
                        overlay::base_layer(),
                        BodyPartType::LIMBS.iter().map(|limb| limb.0).collect(),
                    ))
                    .child(self.heading(
                        "layers-overlay",
                        PandoraIcon::Layers,
                        overlay::overlay_layer(),
                        BodyPartType::LIMBS.iter().map(|limb| limb.1).collect(),
                    )),
            )
            .children(
                names
                    .into_iter()
                    .zip(BodyPartType::LIMBS)
                    .map(|(name, (base, overlay))| row(name, base, overlay, None)),
            )
            .when_some(self.cape, |this, from_pandora| {
                let unavailable = (!from_pandora).then(overlay::cape_overlay_unavailable);
                this.child(row(overlay::cape(), BodyPartType::Cape, BodyPartType::CapeOverlay, unavailable))
            })
    }
}
