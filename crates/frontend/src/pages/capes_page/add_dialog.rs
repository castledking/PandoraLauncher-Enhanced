//! Looking at a cape from a file before it's added to the others.

use std::rc::Rc;

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, WindowExt,
    button::Button,
    button::ButtonVariants,
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use schema::unique_bytes::UniqueBytes;

use super::{BACK_YAW, dialogs::buttons};
use crate::{
    cape_library::FoundCape,
    component::player_model::{PlayerModel, PlayerModelState},
    pages::skin_editor_page,
    skin_editor::{self, document::Problem},
};

const MODEL_SIZE: Size<Pixels> = size(px(200.0), px(260.0));

type OnAdd = Rc<dyn Fn(&str, &[u8], &mut Window, &mut App)>;

struct AddDialog {
    found: FoundCape,
    /// Whether to do something about its wings, if there's anything to do.
    with_better_wings: bool,
    name: Entity<InputState>,
    /// The player from behind, with the cape on and with its wings.
    models: [Entity<PlayerModelState>; 2],
    on_add: OnAdd,
}

/// A player in a frame, with what it shows below.
pub(super) fn view(model: &Entity<PlayerModelState>, zoom: f64, label: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .flex_1()
        .gap_1()
        .items_center()
        .child(
            div()
                .w_full()
                .h(MODEL_SIZE.height)
                .min_w(MODEL_SIZE.width)
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted)
                .child(PlayerModel::new(model).fill().zoom(zoom).hidden_parts(Vec::new())),
        )
        .child(div().text_xs().text_color(theme.muted_foreground).child(label))
}

/// Shows what was found in a file, and adds it under the name it's given once that's confirmed.
pub fn show_found(
    found: FoundCape,
    window: &mut Window,
    cx: &mut App,
    on_add: impl Fn(&str, &[u8], &mut Window, &mut App) + 'static,
) {
    let name = cx.new(|cx| InputState::new(window, cx).default_value(found.name.clone()));
    let input = name.clone();
    let (skin, variant) = skin_editor::wearer(cx);
    let models = [false, true].map(|wings| {
        let model = PlayerModelState::new(cx, skin.clone(), variant);
        model.update(cx, |model, _| {
            model.yaw = BACK_YAW;
            model.wings = wings;
        });
        model
    });
    let dialog = cx.new(|cx| {
        let this = AddDialog {
            found,
            with_better_wings: true,
            name,
            models,
            on_add: Rc::new(on_add),
        };
        this.dress(cx);
        this
    });
    window.open_dialog(cx, move |this, _, _| {
        let add = dialog.clone();
        this.title(t::capes::add::title())
            .w(px(520.0))
            .child(dialog.clone())
            .on_ok(move |_, window, cx| {
                add.update(cx, |this, cx| this.add(window, cx));
                false
            })
    });
    // Opening it takes the focus
    input.update(cx, |input, cx| input.focus(window, cx));
}

impl AddDialog {
    fn png(&self) -> &UniqueBytes {
        match &self.found.better_wings {
            Some((_, png)) if self.with_better_wings => png,
            _ => &self.found.png,
        }
    }

    fn dress(&self, cx: &mut App) {
        for model in &self.models {
            model.update(cx, |model, cx| {
                model.cape = Some(self.png().clone());
                cx.notify();
            });
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value();
        let name = match name.trim() {
            "" => &self.found.name,
            name => name,
        };
        window.close_dialog(cx);
        (self.on_add)(name, self.png(), window, cx);
    }
}

impl Render for AddDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let FoundCape { size, frames, .. } = self.found;
        let (width, height) = (size.0 as usize, size.1 as usize);
        let found = if frames > 1 {
            t::capes::add::found_animated(width, height, frames)
        } else {
            t::capes::add::found(width, height)
        };
        let labels = [t::capes::editor::parts::cape(), t::capes::editor::parts::elytra()];
        let models = self.models.iter().zip(labels).map(|(model, label)| view(model, 0.92, label, cx));
        let models = h_flex().gap_3().children(models);
        let better_wings = self.found.better_wings.as_ref().map(|(problem, _)| {
            let label = if *problem == Problem::BoxWings {
                t::capes::add::shape_wings()
            } else {
                t::capes::add::draw_wings()
            };
            Checkbox::new("better-wings")
                .label(label)
                .checked(self.with_better_wings)
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.with_better_wings = *checked;
                    this.dress(cx);
                    cx.notify();
                }))
        });
        let is_picture = (!self.found.is_certain).then(|| {
            Button::new("is-picture")
                .label(t::capes::add::is_picture())
                .tooltip(t::capes::add::is_picture_note())
                .on_click(cx.listener(|this, _, window, cx| {
                    let (name, file) = (this.found.name.clone(), std::mem::take(&mut this.found.file));
                    window.close_dialog(cx);
                    skin_editor_page::make_cape_of(name.into(), file, window, cx);
                }))
        });
        let add = Button::new("add-found-cape")
            .label(t::capes::add::confirm())
            .success()
            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx)));

        v_flex()
            .gap_3()
            .text_sm()
            .child(models)
            .child(div().text_color(muted).child(found))
            .children(better_wings)
            .child(Input::new(&self.name))
            .child(h_flex().justify_between().child(div().children(is_picture)).child(buttons(false, add)))
    }
}
