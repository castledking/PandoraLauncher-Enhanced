//! Everything around the drawing: tools and their options, colours, layers, and the title bar.

use bridge::message::SkinDestination;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Selectable, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    input::Input,
    menu::{DropdownMenu, PopupMenuItem},
    popover::Popover,
    scroll::ScrollableElement,
    slider::{Slider, SliderState},
    tooltip::Tooltip,
    v_flex,
};
use schema::minecraft_profile::SkinVariant;
use t::skins::editor;

use super::{ARMS_OUT, Drag, Hover, SharedBounds, SkinEditorPage, blank_cape, blank_ears};
use crate::{
    icon::PandoraIcon,
    pages::skins_page::DEFAULT_SKIN,
    skin_editor::{
        self, Session, Tool,
        color::{Adjustment, PALETTE, Rgba, shade, to_hex, to_hsla},
        document::{Document, FillArea, Problem},
        ears::SCALES as EAR_SCALES,
        frames::{CAPE, OVERLAY, most_frames},
        layout::{Canvas, Face, Kind, Side},
        shortcuts::Action,
    },
    skin_renderer::{BodyPartType, IdlePose},
    ui::PageType,
};

/// How many of the skin's own colours are offered.
pub const MOST_COLORS: usize = 24;

const SIDE_PANEL_WIDTH: Pixels = px(244.0);
/// The size of a swatch, eight of which fit beside each other.
const SWATCH: Pixels = px(22.0);

struct ToolInfo {
    action: Action,
    icon: PandoraIcon,
    name: fn() -> &'static str,
    hint: fn() -> &'static str,
}

const TOOLS: [ToolInfo; 10] = [
    ToolInfo {
        action: Action::Brush,
        icon: PandoraIcon::Brush,
        name: editor::tools::brush,
        hint: editor::hints::brush,
    },
    ToolInfo {
        action: Action::Noise,
        icon: PandoraIcon::SprayCan,
        name: editor::tools::noise,
        hint: editor::hints::noise,
    },
    ToolInfo {
        action: Action::Fill,
        icon: PandoraIcon::PaintBucket,
        name: editor::tools::fill,
        hint: editor::hints::fill,
    },
    ToolInfo {
        action: Action::Clone,
        icon: PandoraIcon::Copy,
        name: editor::tools::clone,
        hint: editor::hints::clone,
    },
    ToolInfo {
        action: Action::Eraser,
        icon: PandoraIcon::Eraser,
        name: editor::tools::eraser,
        hint: editor::hints::eraser,
    },
    ToolInfo {
        action: Action::Eyedropper,
        icon: PandoraIcon::Pipette,
        name: editor::tools::eyedropper,
        hint: editor::hints::eyedropper,
    },
    ToolInfo {
        action: Action::Line,
        icon: PandoraIcon::Slash,
        name: editor::tools::line,
        hint: editor::hints::line,
    },
    ToolInfo {
        action: Action::Rectangle,
        icon: PandoraIcon::Square,
        name: editor::tools::rectangle,
        hint: editor::hints::rectangle,
    },
    ToolInfo {
        action: Action::Select,
        icon: PandoraIcon::SquareDashed,
        name: editor::tools::select,
        hint: editor::hints::select,
    },
    ToolInfo {
        action: Action::Camera,
        icon: PandoraIcon::Hand,
        name: editor::tools::camera,
        hint: editor::hints::camera,
    },
];

/// The ways to look straight at a side of the player: the yaw and pitch that show it.
pub const VIEWS: [(Side, f64, f64); 6] = [
    (Side::Front, 0.0, 0.0),
    (Side::Right, 90.0, 0.0),
    (Side::Back, 180.0, 0.0),
    (Side::Left, -90.0, 0.0),
    (Side::Top, 0.0, 90.0),
    (Side::Bottom, 0.0, -90.0),
];

fn side_name(side: Side) -> &'static str {
    match side {
        Side::Top => editor::sides::top(),
        Side::Bottom => editor::sides::bottom(),
        Side::Right => editor::sides::right(),
        Side::Front => editor::sides::front(),
        Side::Left => editor::sides::left(),
        Side::Back => editor::sides::back(),
    }
}

/// The name of one of [`BodyPartType::LIMBS`].
fn limb_name(limb: usize) -> &'static str {
    use t::skins::player_model::overlay;

    match limb {
        0 => overlay::head(),
        1 => overlay::body(),
        2 => overlay::right_arm(),
        3 => overlay::left_arm(),
        4 => overlay::right_leg(),
        _ => overlay::left_leg(),
    }
}

/// The name of a side of the cape or of the wings, or of their overlay.
fn cape_face_name(face: &Face, overlay: bool) -> String {
    use t::capes::editor::{parts, sides};

    let part = match (face.part == BodyPartType::Elytra, overlay) {
        (false, false) => parts::cape(),
        (false, true) => parts::cape_overlay(),
        (true, false) => parts::elytra(),
        (true, true) => parts::elytra_overlay(),
    };
    let side = match face.side {
        Side::Back => sides::outside(),
        Side::Front => sides::inside(),
        side => side_name(side),
    };
    editor::status::face(part, side)
}

/// The edges go by the side they're on when the ear is looked at, like the views do.
fn ear_face_name(face: &Face) -> String {
    use t::capes::ears::editor::{edge, part};

    match face.side {
        side @ (Side::Front | Side::Back) => editor::status::face(part(), side_name(side)),
        side => editor::status::face(edge(), side_name(side)),
    }
}

fn face_name(face: &Face) -> String {
    let limb = BodyPartType::LIMBS.iter().position(|(base, over)| [*base, *over].contains(&face.part));
    let part = limb_name(limb.unwrap_or_default());
    if face.part.is_overlay() {
        editor::status::overlay_face(part, side_name(face.side))
    } else {
        editor::status::face(part, side_name(face.side))
    }
}

fn size_name(canvas: Canvas) -> String {
    let (width, height) = canvas.size();
    format!("{width}×{height}")
}

/// Shows see-through colours for what they are.
fn checks(square: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            window.paint_quad(fill(bounds, hsla(0.0, 0.0, 0.85, 1.0)));
            let columns = (bounds.size.width.as_f32() / square).ceil() as i32;
            let rows = (bounds.size.height.as_f32() / square).ceil() as i32;
            for (x, y) in (0..rows).flat_map(|y| (0..columns).map(move |x| (x, y))) {
                if (x + y) % 2 == 0 {
                    let at = bounds.origin + point(px(x as f32 * square), px(y as f32 * square));
                    let area = Bounds::new(at, size(px(square), px(square))).intersect(&bounds);
                    window.paint_quad(fill(area, hsla(0.0, 0.0, 0.6, 1.0)));
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// Notes where an element is, for the mouse to be placed on it later.
fn measured(bounds: &SharedBounds) -> impl IntoElement {
    let bounds = bounds.clone();
    canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
        .absolute()
        .inset_0()
        .size_full()
}

/// Shows clearly whether something small that's turned on and off is on.
pub(super) fn lit(button: Button, on: bool, cx: &App) -> Button {
    let accent = cx.theme().list_active_border;
    button.selected(on).when(on, |this| this.border_color(accent).bg(accent.opacity(0.25)))
}

/// A colour to pick from.
fn color_box(id: impl Into<ElementId>, color: Rgba, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .size(SWATCH)
        .flex_shrink_0()
        .rounded_sm()
        .overflow_hidden()
        .border_1()
        .border_color(cx.theme().border)
        .cursor_pointer()
        .when(color[3] < 255, |this| this.child(checks(5.0)))
        .child(div().absolute().inset_0().bg(to_hsla(color)))
}

impl SkinEditorPage {
    /// A click handler that puts the keyboard shortcuts back within reach.
    pub(super) fn on_click(
        cx: &Context<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _, window, cx| {
            this.focus.focus(window, cx);
            act(this, window, cx);
            cx.notify();
        })
    }

    // Title bar

    pub(super) fn render_file_controls(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let source = self.session.read(cx).source.clone();
        let own_file = self.session.read(cx).file.is_some();
        let in_library = !own_file
            && source.is_some_and(|source| {
                self.data.use_skin_library(cx).is_some_and(|library| library.skins.contains(&source))
            });
        let document = self.document(cx);
        let unsaved = document.has_unsaved_changes();
        let is_skin = self.kind == Kind::Skin;
        let has_default = is_skin && document.variant() == SkinVariant::Classic;
        let page = cx.entity().downgrade();
        let (save_description, save_as, new_blank) = match self.kind {
            Kind::Skin => (editor::save_description(), editor::shortcuts::save_as(), editor::new_blank()),
            Kind::Cape => {
                use t::capes::editor;
                (editor::save_description(), editor::save_as(), editor::new_blank())
            },
            Kind::Ears => {
                use t::capes::ears::editor;
                (editor::save_description(), editor::save_as(), editor::new_blank())
            },
        };

        h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .justify_end()
            .text_sm()
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(cx.theme().muted_foreground)
                    .when(unsaved, |this| this.child(editor::unsaved_changes())),
            )
            .child(div().w(px(168.0)).child(Input::new(&self.name_input).small()))
            .child(
                Button::new("save-skin")
                    .label(editor::save())
                    .small()
                    .success()
                    .loading(self.saving)
                    .disabled(self.saving)
                    .tooltip(self.prefs.shortcuts.hint(save_description, Action::Save))
                    .on_click(Self::on_click(cx, |this, window, cx| this.save(false, window, cx))),
            )
            .when(is_skin, |this| {
                this.child(
                    Button::new("use-skin")
                        .label(editor::use_skin())
                        .small()
                        .disabled(self.saving)
                        .tooltip(editor::use_skin_description())
                        .on_click(Self::on_click(cx, |this, window, cx| this.use_skin(window, cx))),
                )
            })
            .child(
                Button::new("skin-file")
                    .icon(PandoraIcon::Ellipsis)
                    .small()
                    .tooltip(editor::more())
                    .dropdown_menu(move |menu, _, _| {
                        let on = |act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                            let page = page.clone();
                            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                _ = page.update(cx, |page, cx| act(page, window, cx));
                            }
                        };
                        let new_default = on(|this, window, cx| {
                            let variant = this.document(cx).variant();
                            if let Some(skin) = Document::from_png(&DEFAULT_SKIN, variant) {
                                let name = editor::default_name().into();
                                this.load(Session::new(skin, name, None), window, cx);
                            }
                        });
                        menu.when(own_file, |menu| menu.item(PopupMenuItem::new(save_as).on_click(on(Self::save_new))))
                            .item(PopupMenuItem::new(editor::export()).on_click(on(Self::export)))
                            .when(in_library, |menu| {
                                menu.item(PopupMenuItem::new(editor::replace_original()).on_click(on(
                                    |this, window, cx| {
                                        if let Some(skin) = this.session.read(cx).source.clone() {
                                            this.save_as(SkinDestination::Replace { skin }, false, window, cx);
                                        }
                                    },
                                )))
                            })
                            .separator()
                            .item(PopupMenuItem::new(new_blank).on_click(on(|this, window, cx| {
                                let session = match this.kind {
                                    Kind::Skin => {
                                        let blank = Document::blank(this.document(cx).variant());
                                        Session::new(blank, editor::default_name().into(), None)
                                    },
                                    Kind::Cape => blank_cape(),
                                    Kind::Ears => blank_ears(),
                                };
                                this.load(session, window, cx);
                            })))
                            .when(has_default, |menu| {
                                menu.item(PopupMenuItem::new(editor::new_default()).on_click(new_default))
                            })
                            .item(PopupMenuItem::new(editor::open_file()).on_click(on(Self::open_file)))
                    }),
            )
    }

    /// Takes the skin back to the skins page, to be put on.
    fn use_skin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settle(cx);
        let session = self.session.read(cx);
        match &session.source {
            Some(source) if !session.document.has_unsaved_changes() => {
                skin_editor::select_on_skins_page(source.clone(), session.document.variant(), cx);
                crate::root::switch_page(PageType::Skins, &[], window, cx);
            },
            _ => self.save(true, window, cx),
        }
    }

    // Tools

    pub(super) fn render_tools(&self, cx: &Context<Self>) -> impl IntoElement {
        let document = self.document(cx);
        let (can_undo, can_redo) = (document.can_undo() || document.is_changing(), document.can_redo());
        let shortcuts = &self.prefs.shortcuts;
        let accent = cx.theme().list_active_border;
        let color = |second: bool| {
            let (id, color) = if second {
                ("second-color", self.prefs.secondary)
            } else {
                ("first-color", self.prefs.primary)
            };
            color_box(id, color, cx)
                .absolute()
                .when(second == self.second_color, |this| this.border_2().border_color(accent))
                .on_click(Self::on_click(cx, move |this, window, cx| this.use_color(second, window, cx)))
        };
        // The one that's painted with is in front
        let place = |second: bool| match second {
            false => color(false).left_0().top_0(),
            true => color(true).right_0().bottom_0(),
        };

        v_flex()
            .id("skin-tools")
            .w(px(44.0))
            .flex_shrink_0()
            .h_full()
            .py_2()
            .gap_1()
            .items_center()
            .border_r_1()
            .border_color(cx.theme().border)
            .overflow_y_scroll()
            .children(TOOLS.iter().filter_map(|info| {
                let tool = info.action.tool()?;
                let name = (info.name)();
                let button = Button::new(name)
                    .icon(info.icon.clone())
                    .ghost()
                    .selected(self.prefs.tool == tool)
                    .tooltip(self.prefs.shortcuts.hint(name, info.action))
                    .on_click(Self::on_click(cx, move |this, _, cx| this.set_tool(tool, cx)));
                Some(button)
            }))
            .child(div().w_6().h_px().my_1().flex_shrink_0().bg(cx.theme().border))
            .child(
                Button::new("undo")
                    .icon(PandoraIcon::Undo2)
                    .ghost()
                    .disabled(!can_undo)
                    .tooltip(shortcuts.hint(editor::shortcuts::undo(), Action::Undo))
                    .on_click(Self::on_click(cx, |this, _, cx| this.undo(cx))),
            )
            .child(
                Button::new("redo")
                    .icon(PandoraIcon::Redo2)
                    .ghost()
                    .disabled(!can_redo)
                    .tooltip(shortcuts.hint(editor::shortcuts::redo(), Action::Redo))
                    .on_click(Self::on_click(cx, |this, _, cx| this.redo(cx))),
            )
            .child(
                div()
                    .id("compare")
                    .child(Button::new("compare").icon(PandoraIcon::Eye).ghost().selected(self.comparing))
                    .tooltip({
                        let hint = shortcuts.hint(editor::compare(), Action::Compare);
                        move |window, cx| Tooltip::new(hint.clone()).build(window, cx)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.perform(Action::Compare, window, cx)),
                    )
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::stop_comparing))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::stop_comparing)),
            )
            .child(div().flex_1())
            .child(
                Button::new("shortcuts")
                    .icon(PandoraIcon::Keyboard)
                    .ghost()
                    .tooltip(shortcuts.hint(editor::shortcuts::title(), Action::Shortcuts))
                    .on_click(Self::on_click(cx, |this, window, cx| this.perform(Action::Shortcuts, window, cx))),
            )
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .size(px(34.0))
                    .child(place(!self.second_color))
                    .child(place(self.second_color)),
            )
    }

    /// The options of the tool in hand, and what applies to all of them.
    pub(super) fn render_options(&self, cx: &Context<Self>) -> impl IntoElement {
        let prefs = &self.prefs;
        let has_selection = self.selection.is_some();
        let page = cx.entity().downgrade();
        let shortcuts = &prefs.shortcuts;
        let kind = self.kind;

        let labelled = |label: String, slider: &Entity<SliderState>| {
            h_flex()
                .gap_2()
                .child(div().min_w(px(58.0)).whitespace_nowrap().child(label))
                .child(Slider::new(slider).w(px(80.0)))
        };
        let icon = |id: &'static str, icon: PandoraIcon, tooltip: &'static str| {
            Button::new(id).icon(icon).small().tooltip(tooltip)
        };
        let toggle = |id: &'static str, icon: PandoraIcon, tooltip: &'static str, action: Action, on: bool| {
            lit(Button::new(id).icon(icon).small(), on, cx)
                .tooltip(shortcuts.hint(tooltip, action))
                .on_click(Self::on_click(cx, move |this, window, cx| this.perform(action, window, cx)))
        };

        let options = match prefs.tool {
            Tool::Brush | Tool::Noise | Tool::Clone | Tool::Eraser | Tool::Line | Tool::Rectangle => h_flex()
                .gap_3()
                .child(labelled(editor::options::size(prefs.size), &self.sliders.size))
                .child(
                    h_flex().gap_1().children(
                        [
                            (false, "square-brush", PandoraIcon::Square, editor::options::square()),
                            (true, "round-brush", PandoraIcon::Circle, editor::options::round()),
                        ]
                        .map(|(round, id, shape, tooltip)| {
                            lit(icon(id, shape, tooltip), prefs.round == round, cx)
                                .on_click(Self::on_click(cx, move |this, _, cx| {
                                    this.change_prefs(cx, |prefs| prefs.round = round)
                                }))
                        }),
                    ),
                )
                .when(prefs.tool == Tool::Noise, |this| {
                    let noise = (prefs.noise * 100.0).round() as i32;
                    this.child(labelled(editor::options::strength(noise), &self.sliders.noise))
                })
                .when(prefs.tool == Tool::Rectangle, |this| {
                    this.child(
                        Checkbox::new("fill-rectangles")
                            .label(editor::options::filled())
                            .checked(prefs.fill_rectangles)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                let checked = *checked;
                                this.change_prefs(cx, |prefs| prefs.fill_rectangles = checked);
                            })),
                    )
                }),
            Tool::Fill => h_flex().gap_1().children(
                [
                    (FillArea::Connected, "fill-connected", editor::options::fill_connected()),
                    (FillArea::Face, "fill-face", editor::options::fill_face()),
                    (FillArea::Part, "fill-part", editor::options::fill_part()),
                    (FillArea::SameColor, "fill-same", editor::options::fill_same_color()),
                ]
                .map(|(area, id, label)| {
                    lit(Button::new(id).label(label).small(), prefs.fill_area == area, cx)
                        .on_click(Self::on_click(cx, move |this, _, cx| {
                            this.change_prefs(cx, |prefs| prefs.fill_area = area)
                        }))
                }),
            ),
            Tool::Select => h_flex()
                .gap_1()
                .child(
                    icon("copy", PandoraIcon::Copy, editor::options::copy())
                        .disabled(!has_selection)
                        .on_click(Self::on_click(cx, |this, _, cx| this.copy(cx))),
                )
                .child(
                    icon("paste", PandoraIcon::ClipboardPaste, editor::options::paste())
                        .disabled(self.clipboard.is_none())
                        .on_click(Self::on_click(cx, |this, _, cx| this.paste(cx))),
                )
                .child(
                    icon("flip-across", PandoraIcon::FlipHorizontal2, editor::options::flip_across())
                        .disabled(!has_selection)
                        .on_click(Self::on_click(cx, |this, _, cx| this.flip_selection(true, cx))),
                )
                .child(
                    icon("flip-over", PandoraIcon::FlipVertical2, editor::options::flip_over())
                        .disabled(!has_selection)
                        .on_click(Self::on_click(cx, |this, _, cx| this.flip_selection(false, cx))),
                )
                .child(
                    icon("clear-selection", PandoraIcon::Trash2, editor::options::clear())
                        .disabled(!has_selection)
                        .on_click(Self::on_click(cx, |this, _, cx| this.clear_selection(cx))),
                ),
            Tool::Eyedropper | Tool::Camera => h_flex(),
        };

        h_flex()
            .w_full()
            .flex_shrink_0()
            .min_h(px(44.0))
            .px_3()
            .py_1p5()
            .gap_x_3()
            .gap_y_1p5()
            .flex_wrap()
            .text_sm()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(options)
            .child(
                h_flex()
                    .gap_1()
                    .child(toggle(
                        "mirror",
                        PandoraIcon::MoveHorizontal,
                        if kind == Kind::Ears {
                            t::capes::ears::editor::mirror()
                        } else {
                            editor::options::mirror()
                        },
                        Action::Mirror,
                        prefs.mirror,
                    ))
                    .child(toggle(
                        "stay-on-face",
                        PandoraIcon::Lock,
                        editor::options::stay_on_face(),
                        Action::StayOnFace,
                        prefs.stay_on_face,
                    ))
                    .child(toggle("grid", PandoraIcon::Grid2x2, editor::options::grid(), Action::Grid, prefs.grid))
                    .child(toggle(
                        "lighting",
                        PandoraIcon::Lightbulb,
                        editor::options::lighting(),
                        Action::Lighting,
                        prefs.lighting,
                    )),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_1()
                    .child(toggle(
                        "model-panel",
                        PandoraIcon::Box,
                        editor::shortcuts::model(),
                        Action::Model,
                        prefs.show_model,
                    ))
                    .child(toggle(
                        "texture-panel",
                        PandoraIcon::Map,
                        editor::shortcuts::texture(),
                        Action::Texture,
                        prefs.show_texture,
                    ))
                    .child(toggle(
                        "reference-panel",
                        PandoraIcon::Image,
                        editor::shortcuts::reference(),
                        Action::Reference,
                        prefs.show_reference,
                    )),
            )
            .child(self.render_model_checks(cx))
            .child(
                Button::new("whole-skin")
                    .label(editor::edit::title())
                    .small()
                    .dropdown_menu(move |menu, _, _| {
                        let on = |act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                            let page = page.clone();
                            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                _ = page.update(cx, |page, cx| act(page, window, cx));
                            }
                        };
                        let menu =
                            menu.item(PopupMenuItem::new(editor::edit::adjust()).on_click(on(Self::start_adjusting)));
                        if kind == Kind::Ears {
                            return menu.separator().item(
                                PopupMenuItem::new(t::capes::ears::editor::copy_front())
                                    .on_click(on(|this, _, cx| this.act(cx, Document::copy_front_around))),
                            );
                        }
                        if kind == Kind::Cape {
                            use t::capes::editor::edit;

                            return menu
                                .separator()
                                .item(
                                    PopupMenuItem::new(edit::draw_wings())
                                        .on_click(on(|this, _, cx| this.act(cx, |document| document.add_wings(false)))),
                                )
                                .item(
                                    PopupMenuItem::new(editor::edit::clear_overlay())
                                        .on_click(on(|this, _, cx| this.act(cx, Document::remove_overlay))),
                                );
                        }
                        menu.separator()
                            .item(
                                PopupMenuItem::new(editor::edit::copy_right_to_left())
                                    .on_click(on(|this, _, cx| this.act(cx, |document| document.copy_side(true)))),
                            )
                            .item(
                                PopupMenuItem::new(editor::edit::copy_left_to_right())
                                    .on_click(on(|this, _, cx| this.act(cx, |document| document.copy_side(false)))),
                            )
                            .separator()
                            .item(
                                PopupMenuItem::new(editor::edit::clear_overlay())
                                    .on_click(on(|this, _, cx| this.act(cx, |document| document.clear_overlay()))),
                            )
                    }),
            )
    }

    /// The kind of player the skin is for, and what's likely wrong with it.
    fn render_model_checks(&self, cx: &Context<Self>) -> impl IntoElement {
        let canvas = self.document(cx).canvas();
        let kind = self.kind;
        let variant = (kind == Kind::Skin).then(|| self.document(cx).variant());
        let frames: usize = [CAPE, OVERLAY].map(|sheet| self.document(cx).frames_of(sheet).len()).iter().sum();
        let problems = self.shown.problems.clone();
        let needs_converting = self.shown.arms_need_converting;
        let warning = cx.theme().warning;
        let page = cx.entity().downgrade();

        let content = move |cx: &App| {
            let act = |act: fn(&mut Document)| {
                let page = page.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    _ = page.update(cx, |page, cx| page.act(cx, act));
                }
            };
            let title = |title: &'static str| div().font_medium().child(title);
            let model = |choice: SkinVariant, id: &'static str, name: &'static str, act| {
                lit(Button::new(id).label(name).small().flex_1(), variant == Some(choice), cx).on_click(act)
            };
            let rows = problems.iter().map(|problem| {
                let problem = *problem;
                let page = page.clone();
                let (text, fix) = match problem {
                    Problem::HiddenBySlim(count) => (editor::checks::hidden_by_slim(count), editor::checks::remove()),
                    Problem::SeeThroughBody(count) => (editor::checks::see_through_body(count), editor::checks::fill()),
                    Problem::NoWings => (t::capes::editor::checks::no_wings().into(), t::capes::editor::checks::add()),
                    Problem::BoxWings => {
                        (t::capes::editor::checks::box_wings().into(), t::capes::editor::checks::shape())
                    },
                };
                h_flex()
                    .gap_3()
                    .justify_between()
                    .child(div().flex_1().min_w_0().whitespace_normal().text_color(warning).child(text))
                    .child(Button::new(fix).label(fix).small().outline().on_click(move |_, _, cx| {
                        _ = page.update(cx, |page, cx| page.act(cx, |document| document.fix(problem)));
                    }))
            });
            let models = || {
                [
                    title(editor::checks::model()).into_any_element(),
                    h_flex()
                        .gap_1()
                        .child(model(
                            SkinVariant::Classic,
                            "classic",
                            editor::checks::classic(),
                            act(|document| document.set_variant(SkinVariant::Classic)),
                        ))
                        .child(model(
                            SkinVariant::Slim,
                            "slim",
                            editor::checks::slim(),
                            act(|document| document.set_variant(SkinVariant::Slim)),
                        ))
                        .into_any_element(),
                    Button::new("convert-arms")
                        .label(editor::checks::convert_arms())
                        .small()
                        .outline()
                        .disabled(!needs_converting)
                        .tooltip(editor::checks::convert_arms_description())
                        .on_click(act(Document::convert_arms))
                        .into_any_element(),
                ]
            };
            let sizes = || {
                let mut scales = if kind == Kind::Ears {
                    EAR_SCALES.to_vec()
                } else {
                    Canvas::SCALES.to_vec()
                };
                if !scales.contains(&canvas.scale()) {
                    scales.push(canvas.scale());
                    scales.sort_unstable();
                }
                let choices = scales.into_iter().map(|scale| {
                    let fits = kind == Kind::Ears || frames <= most_frames(canvas.with_scale(scale));
                    let page = page.clone();
                    lit(
                        Button::new(("size", scale as usize)).label(size_name(canvas.with_scale(scale))).small(),
                        canvas.scale() == scale,
                        cx,
                    )
                    .flex_1()
                    .disabled(!fits)
                    .on_click(move |_, _, cx| {
                        _ = page.update(cx, |page, cx| page.change_size(scale, cx));
                    })
                });
                [
                    title(t::capes::editor::checks::size()).into_any_element(),
                    h_flex().gap_1().flex_wrap().children(choices).into_any_element(),
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if kind == Kind::Ears {
                            t::capes::ears::editor::size_note().into()
                        } else {
                            t::capes::editor::checks::frames(frames, most_frames(canvas))
                        })
                        .into_any_element(),
                ]
            };
            let content = v_flex()
                .w(px(if kind == Kind::Ears { 340.0 } else { 300.0 }))
                .gap_2()
                .text_sm()
                .children(if variant.is_some() { models() } else { sizes() });
            if kind == Kind::Ears {
                // Whatever's on them is fine
                return content;
            }
            content
                .child(div().h_px().w_full().my_1().bg(cx.theme().border))
                .child(title(editor::checks::title()))
                .when(problems.is_empty(), |this| {
                    this.child(
                        h_flex()
                            .gap_1p5()
                            .text_color(cx.theme().success)
                            .child(Icon::new(PandoraIcon::Check).small())
                            .child(editor::checks::none()),
                    )
                })
                .children(rows)
        };

        let name = match variant {
            Some(SkinVariant::Slim) => t::skins::player_model::slim().to_owned(),
            Some(_) => t::skins::player_model::classic().to_owned(),
            None => size_name(canvas),
        };
        let has_problems = !self.shown.problems.is_empty();
        Popover::new("model-checks")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("model-checks")
                    .icon(if has_problems {
                        Icon::new(PandoraIcon::TriangleAlert).text_color(warning)
                    } else {
                        Icon::new(if variant.is_some() {
                            PandoraIcon::PersonStanding
                        } else {
                            PandoraIcon::Maximize
                        })
                    })
                    .label(name)
                    .small()
                    .tooltip(match kind {
                        Kind::Skin => editor::checks::description(),
                        Kind::Cape => t::capes::editor::checks::description(),
                        Kind::Ears => t::capes::editor::checks::size(),
                    }),
            )
            .content(move |_, _, cx| content(cx))
    }

    /// Gives a cape or ears more or fewer pixels, which are then elsewhere than what's selected.
    fn change_size(&mut self, scale: i32, cx: &mut Context<Self>) {
        self.act(cx, |document| document.set_scale(scale));
        self.selection = None;
        self.last_point = None;
        self.clone_from = None;
        self.hover = None;
        self.fit_texture(cx);
    }

    fn stop_comparing(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.comparing {
            self.comparing = false;
            cx.notify();
        }
    }

    // On the player

    pub(super) fn render_model_controls(&self, cx: &Context<Self>) -> impl IntoElement {
        let arms_out = self.model.read(cx).pose.arm_roll > 0.0;
        let (yaw, pitch) = {
            let model = self.model.read(cx);
            (model.yaw, model.pitch)
        };
        let action = |id: &'static str, icon: PandoraIcon, tooltip: &'static str| {
            Button::new(id).icon(icon).small().tooltip(tooltip)
        };
        let is_skin = self.kind == Kind::Skin;
        let wings = self.model.read(cx).wings;
        let turning = v_flex().gap_1().items_start().when(self.kind == Kind::Cape, |this| {
            use t::capes::editor::parts;

            let worn = [
                (false, "wear-cape", parts::cape()),
                (true, "wear-elytra", parts::elytra()),
            ];
            this.children(worn.map(|(choice, id, label)| {
                lit(Button::new(id).label(label).small().w(px(64.0)), wings == choice, cx).on_click(Self::on_click(
                    cx,
                    move |this, _, cx| {
                        this.hover = None;
                        this.model.update(cx, |model, _| model.wings = choice);
                    },
                ))
            }))
        });
        let turning = turning
            .when(is_skin, |this| {
                this.child(
                    lit(action("arms-out", PandoraIcon::PersonStanding, editor::model::arms_out()), arms_out, cx)
                        .on_click(Self::on_click(cx, move |this, _, cx| {
                            this.hover = None;
                            this.model.update(cx, |model, cx| {
                                model.pose = IdlePose {
                                    arm_roll: if arms_out { 0.0 } else { ARMS_OUT },
                                    ..IdlePose::default()
                                };
                                cx.notify();
                            });
                        })),
                )
            })
            .child(
                action("reset-view", PandoraIcon::RotateCcw, editor::model::reset_view())
                    .on_click(Self::on_click(cx, |this, _, cx| this.reset_model_view(cx))),
            );
        let kinds = [
            (
                false,
                self.show_body,
                "show-body",
                "paint-body",
                if is_skin {
                    editor::model::body()
                } else {
                    t::capes::editor::parts::cape()
                },
                if is_skin {
                    editor::model::paint_body()
                } else {
                    t::capes::editor::parts::paint_cape()
                },
            ),
            (
                true,
                self.show_overlay,
                "show-overlay",
                "paint-overlay",
                editor::model::overlay(),
                editor::model::paint_overlay(),
            ),
        ]
        .map(|(overlay, shown, show_id, paint_id, label, paint)| {
            h_flex()
                .gap_1()
                .child(
                    lit(Button::new(show_id).label(label).small().w(px(72.0)), shown, cx)
                        .tooltip(if shown {
                            editor::layers::hide()
                        } else {
                            editor::layers::show()
                        })
                        .on_click(Self::on_click(cx, move |this, _, cx| this.toggle_layer_kind(overlay, cx))),
                )
                .child(
                    lit(Button::new(paint_id).icon(PandoraIcon::Pencil).small(), self.paint_overlay == overlay, cx)
                        .tooltip(self.prefs.shortcuts.hint(paint, Action::OtherLayer))
                        .on_click(Self::on_click(cx, move |this, _, cx| this.paint_on(overlay, cx))),
                )
        });
        let shown = v_flex().gap_1().when_else(
            is_skin,
            |this| this.items_center().child(self.render_limbs(cx)),
            |this| {
                this.items_start().child(
                    lit(Button::new("show-player").small().w(px(72.0)), self.show_player, cx)
                        .label(t::capes::editor::parts::player())
                        .tooltip(if self.show_player {
                            editor::layers::hide()
                        } else {
                            editor::layers::show()
                        })
                        .on_click(Self::on_click(cx, |this, _, _| {
                            this.show_player ^= true;
                            this.hover = None;
                        })),
                )
            },
        );
        let shown = shown.when(self.kind != Kind::Ears, |this| this.children(kinds));
        let views =
            h_flex()
                .gap_1()
                .flex_wrap()
                .justify_center()
                .children(VIEWS.map(|(side, side_yaw, side_pitch)| {
                    Button::new(side_name(side))
                        .label(side_name(side))
                        .xsmall()
                        .selected((yaw.abs() == 180.0 && side_yaw == 180.0 || yaw == side_yaw) && pitch == side_pitch)
                        .on_click(Self::on_click(cx, move |this, _, cx| {
                            this.hover = None;
                            this.turn_model(side_yaw, side_pitch, cx);
                        }))
                }));

        // Clicks here aren't on the player behind it
        let bar = || h_flex().absolute().left_2().right_2().gap_2().text_sm();
        let solid = |id: &'static str| div().id(id).block_mouse_except_scroll().cursor_default();
        div()
            .absolute()
            .inset_0()
            .child(
                bar()
                    .top_2()
                    .justify_between()
                    .items_start()
                    .child(solid("model-turning").child(turning))
                    .child(solid("model-shown").child(shown)),
            )
            .child(bar().bottom_2().justify_center().child(solid("model-views").child(views)))
    }

    /// A little player whose parts are shown and hidden by clicking them.
    fn render_limbs(&self, cx: &Context<Self>) -> impl IntoElement {
        const GAP: f32 = 1.0;
        // Out of the way when there's little room
        let scale: f32 = if self.model_bounds.get().size.width < px(320.0) {
            2.0
        } else {
            4.0
        };
        let arm = if self.document(cx).variant() == SkinVariant::Slim {
            3.0
        } else {
            4.0
        };
        // Seen from the front, so the right arm is on the left. In the order of the limbs, as
        // left, top, width and height
        let places = [
            (4.0, 0.0, 8.0, 8.0),
            (4.0, 8.0, 8.0, 12.0),
            (4.0 - arm, 8.0, arm, 12.0),
            (12.0, 8.0, arm, 12.0),
            (4.0, 20.0, 4.0, 12.0),
            (8.0, 20.0, 4.0, 12.0),
        ];
        let theme = cx.theme();
        let (color, hover) = (theme.muted_foreground, theme.foreground);
        div().relative().w(px(16.0 * scale)).h(px(32.0 * scale)).mb_1().children(
            places.into_iter().zip(BodyPartType::LIMBS).enumerate().map(
                |(index, ((left, top, width, height), (limb, _)))| {
                    let shown = !self.hidden_limbs.contains(&limb);
                    div()
                        .id(("limb", index))
                        .absolute()
                        .left(px(left * scale + GAP))
                        .top(px(top * scale + GAP))
                        .w(px(width * scale - GAP * 2.0))
                        .h(px(height * scale - GAP * 2.0))
                        .cursor_pointer()
                        .border_1()
                        .border_color(color)
                        .when(shown, |this| this.bg(color.opacity(0.7)))
                        .hover(|style| style.border_color(hover))
                        .tooltip(move |window, cx| Tooltip::new(limb_name(index)).build(window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus.focus(window, cx);
                            this.hover = None;
                            if shown {
                                this.hidden_limbs.push(limb);
                            } else {
                                this.hidden_limbs.retain(|hidden| *hidden != limb);
                            }
                            cx.notify();
                        }))
                },
            ),
        )
    }

    // Status bar

    pub(super) fn render_status(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let document = self.document(cx);
        let pixel = self.hover.as_ref().and_then(Hover::pixel);
        let selecting = self.selection.filter(|_| {
            matches!(self.drag, Some(Drag::Select { .. } | Drag::MoveSelection { .. }))
                || (self.prefs.tool == Tool::Select && pixel.is_none())
        });
        let place = match (selecting, pixel) {
            (Some(selection), _) => editor::status::selection(selection.width, selection.height),
            (None, Some((x, y))) => match document.layout().face_at(x, y) {
                Some(face) => {
                    let name = match self.kind {
                        Kind::Skin => face_name(face),
                        Kind::Cape => cape_face_name(face, self.paint_overlay),
                        Kind::Ears => ear_face_name(face),
                    };
                    format!("{name} · {x}, {y}")
                },
                None => match self.kind {
                    Kind::Skin => editor::status::unused(),
                    Kind::Cape => t::capes::editor::unused(),
                    Kind::Ears => t::capes::ears::editor::unused(),
                }
                .to_owned(),
            },
            (None, None) => match &self.hover {
                Some(Hover::Reference(color)) => to_hex(*color),
                _ => String::new(),
            },
        };
        let hint = TOOLS
            .iter()
            .find(|tool| tool.action.tool() == Some(self.prefs.tool))
            .map_or("", |tool| (tool.hint)());
        let warning = if !document.active_layer().visible {
            Some(editor::status::hidden_layer())
        } else if matches!(self.hover, Some(Hover::Model { covered: true, .. })) {
            Some(editor::status::covered())
        } else {
            None
        };
        let zoom = self.texture_zoom(cx);

        h_flex()
            .w_full()
            .h(px(30.0))
            .flex_shrink_0()
            .px_3()
            .gap_3()
            .text_xs()
            .text_color(muted)
            .border_t_1()
            .border_color(cx.theme().border)
            .child(div().flex_shrink_0().text_color(cx.theme().foreground).child(place))
            .child(div().flex_1().min_w_0().truncate().child(hint))
            .when_some(warning, |this, warning| {
                this.child(
                    h_flex()
                        .flex_shrink_0()
                        .gap_1()
                        .text_color(cx.theme().warning)
                        .child(Icon::new(PandoraIcon::TriangleAlert).xsmall())
                        .child(warning),
                )
            })
            .when(self.prefs.show_texture, |this| {
                this.child(
                    h_flex()
                        .flex_shrink_0()
                        .gap_1()
                        .child(
                            Button::new("zoom-out")
                                .icon(PandoraIcon::Minus)
                                .ghost()
                                .xsmall()
                                .tooltip(self.prefs.shortcuts.hint(editor::shortcuts::zoom_out(), Action::ZoomOut))
                                .on_click(Self::on_click(cx, |this, _, cx| this.zoom_texture(false, None, cx))),
                        )
                        .child(
                            Button::new("zoom-fit")
                                .label(format!("{}×", zoom))
                                .ghost()
                                .xsmall()
                                .tooltip(editor::status::zoom_fit())
                                .on_click(Self::on_click(cx, |this, _, cx| this.fit_texture(cx))),
                        )
                        .child(
                            Button::new("zoom-in")
                                .icon(PandoraIcon::Plus)
                                .ghost()
                                .xsmall()
                                .tooltip(self.prefs.shortcuts.hint(editor::shortcuts::zoom_in(), Action::ZoomIn))
                                .on_click(Self::on_click(cx, |this, _, cx| this.zoom_texture(true, None, cx))),
                        ),
                )
            })
    }

    // Colours and layers

    pub(super) fn render_side_panel(&self, _: &mut Window, cx: &Context<Self>) -> impl IntoElement {
        let section = |title: &'static str| {
            v_flex()
                .w_full()
                .px_3()
                .py_3()
                .gap_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(div().font_medium().child(title))
        };

        let in_drawing = match self.kind {
            Kind::Skin => editor::color::in_skin(),
            Kind::Cape => t::capes::editor::in_cape(),
            Kind::Ears => t::capes::ears::editor::in_ears(),
        };
        let panel =
            v_flex()
                .w_full()
                .when(self.adjusting.is_some(), |this| {
                    this.child(self.render_adjustment(section(editor::adjust::title()), cx))
                })
                .child(section(editor::color::title()).child(self.render_paint_with(cx)).child(
                    if self.prefs.paint_shift {
                        self.render_shift(cx).into_any_element()
                    } else {
                        self.render_color_picker(cx).into_any_element()
                    },
                ))
                .child(
                    section(editor::color::swatches())
                        .child(self.render_swatches("in-skin", in_drawing, &self.shown.colors, cx))
                        .when(!self.prefs.recent.is_empty(), |this| {
                            this.child(self.render_swatches("recent", editor::color::recent(), &self.prefs.recent, cx))
                        })
                        .child(self.render_swatches("palette", editor::color::palette(), &PALETTE, cx)),
                );
        v_flex()
            .w(SIDE_PANEL_WIDTH)
            .flex_shrink_0()
            .h_full()
            .text_sm()
            .border_l_1()
            .border_color(cx.theme().border)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(v_flex().size_full().overflow_y_scrollbar().child(panel)),
            )
            .child(self.render_layers(cx))
    }

    /// How far colours are shifted, by the sliders for hue, saturation and lightness.
    fn render_shift_sliders(&self, by: Adjustment, sliders: &[Entity<SliderState>; 3], cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let percent = |amount: f32| format!("{:+}%", (amount * 100.0).round() as i32);
        let rows = [
            (editor::adjust::hue(), format!("{:+}°", (by.hue * 360.0).round() as i32)),
            (editor::adjust::saturation(), percent(by.saturation)),
            (editor::adjust::lightness(), percent(by.lightness)),
        ];
        v_flex().gap_2().children(rows.into_iter().zip(sliders).map(|((label, value), slider)| {
            v_flex()
                .gap_1()
                .child(h_flex().justify_between().child(label).child(div().text_color(muted).child(value)))
                .child(Slider::new(slider))
        }))
    }

    fn render_adjustment(&self, section: Div, cx: &Context<Self>) -> impl IntoElement {
        let adjustment = self.adjusting.unwrap_or_default();
        section
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if self.selection.is_some() {
                        editor::adjust::to_selection()
                    } else {
                        editor::adjust::to_layer()
                    }),
            )
            .child(self.render_shift_sliders(adjustment, &self.sliders.adjust, cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("cancel-adjusting")
                            .label(t::common::cancel())
                            .small()
                            .flex_1()
                            .on_click(Self::on_click(cx, |this, _, cx| this.cancel_adjusting(cx))),
                    )
                    .child(
                        Button::new("apply-adjusting")
                            .label(editor::adjust::apply())
                            .small()
                            .success()
                            .flex_1()
                            .on_click(Self::on_click(cx, |this, _, cx| this.settle(cx))),
                    ),
            )
    }

    /// Chooses between painting with a colour and shifting the ones that are there.
    fn render_paint_with(&self, cx: &Context<Self>) -> impl IntoElement {
        let hint = self.prefs.shortcuts.hint(editor::color::paint_with(), Action::PaintWith);
        h_flex().gap_1().children(
            [
                (false, "paint-color", editor::color::with_color()),
                (true, "paint-shift", editor::color::with_shift()),
            ]
            .map(|(shift, id, label)| {
                lit(Button::new(id).label(label).small().flex_1(), self.prefs.paint_shift == shift, cx)
                    .tooltip(hint.clone())
                    .on_click(Self::on_click(cx, move |this, _, cx| {
                        this.change_prefs(cx, |prefs| prefs.paint_shift = shift)
                    }))
            }),
        )
    }

    fn render_shift(&self, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_2()
            .child(self.render_shift_sliders(self.prefs.shift, &self.sliders.shift, cx))
            .children(crate::explained(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(editor::color::shift_description()),
                cx,
            ))
    }

    fn start_color_drag(drag: Drag, cx: &Context<Self>) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            this.focus.focus(window, cx);
            this.drag_color(&drag, event.position, window, cx);
            this.drag = Some(drag.clone());
        })
    }

    fn render_color_picker(&self, cx: &Context<Self>) -> impl IntoElement {
        let color = self.color();
        let hsv = self.hsv;
        let hue = hsla(hsv.hue, 1.0, 0.5, 1.0);
        let opaque = to_hsla([color[0], color[1], color[2], 255]);
        let across =
            |from: Hsla, to: Hsla| linear_gradient(90.0, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0));
        // Reaches a little past the bar on both sides, so it can be told from the colours
        let handle = |at: f32| {
            div()
                .absolute()
                .top(px(-2.0))
                .bottom(px(-2.0))
                .left(relative(at))
                .ml(px(-3.0))
                .w(px(6.0))
                .rounded_sm()
                .border_2()
                .border_color(white())
                .shadow_sm()
        };
        let bar = |id: &'static str| div().id(id).relative().w_full().h(px(14.0)).cursor_pointer();

        v_flex()
            .gap_2p5()
            .child(
                div()
                    .id("saturation")
                    .relative()
                    .w_full()
                    .h(px(120.0))
                    .cursor_crosshair()
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded_sm()
                            .overflow_hidden()
                            .bg(hue)
                            .child(div().absolute().inset_0().bg(across(white(), white().opacity(0.0))))
                            .child(div().absolute().inset_0().bg(linear_gradient(
                                180.0,
                                linear_color_stop(black().opacity(0.0), 0.0),
                                linear_color_stop(black(), 1.0),
                            ))),
                    )
                    .child(measured(&self.saturation_bounds))
                    .child(
                        div()
                            .absolute()
                            .left(relative(hsv.saturation))
                            .top(relative(1.0 - hsv.value))
                            .ml(px(-6.0))
                            .mt(px(-6.0))
                            .size(px(12.0))
                            .rounded_full()
                            .border_2()
                            .border_color(white())
                            .bg(opaque)
                            .shadow_sm(),
                    )
                    .on_mouse_down(MouseButton::Left, Self::start_color_drag(Drag::Saturation, cx)),
            )
            .child(
                bar("hue")
                    .child(h_flex().absolute().inset_0().rounded_sm().overflow_hidden().children((0..6).map(|sixth| {
                        let at = |step: i32| hsla(step as f32 / 6.0, 1.0, 0.5, 1.0);
                        div().flex_1().h_full().bg(across(at(sixth), at(sixth + 1)))
                    })))
                    .child(measured(&self.hue_bounds))
                    .child(handle(hsv.hue))
                    .on_mouse_down(MouseButton::Left, Self::start_color_drag(Drag::Hue, cx)),
            )
            .child(
                bar("alpha")
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded_sm()
                            .overflow_hidden()
                            .child(checks(7.0))
                            .child(div().absolute().inset_0().bg(across(opaque.opacity(0.0), opaque))),
                    )
                    .child(measured(&self.alpha_bounds))
                    .child(handle(color[3] as f32 / 255.0))
                    .on_mouse_down(MouseButton::Left, Self::start_color_drag(Drag::Alpha, cx)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(color_box("chosen-color", color, cx).w(px(44.0)).cursor_default())
                    .child(Input::new(&self.hex_input).small().flex_1()),
            )
            .when(color[3] > 0, |this| {
                let shades = [-0.45, -0.3, -0.15, 0.0, 0.15, 0.3, 0.45, 0.6].map(|amount| shade(color, amount));
                this.child(self.render_swatches("shades", editor::color::shades(), &shades, cx))
            })
    }

    fn render_swatches(
        &self,
        id: &'static str,
        title: &'static str,
        colors: &[Rgba],
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let accent = cx.theme().list_active_border;
        let chosen = self.color();
        v_flex()
            .gap_1()
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(title))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(5.0))
                    .children(colors.iter().enumerate().map(|(index, color)| {
                        let color = *color;
                        color_box((id, index), color, cx)
                            .when(color == chosen, |this| this.border_2().border_color(accent))
                            .on_click(Self::on_click(cx, move |this, window, cx| this.take_color(color, window, cx)))
                    })),
            )
    }

    fn render_layers(&self, cx: &Context<Self>) -> impl IntoElement {
        let document = self.document(cx);
        let active = document.active_index();
        let count = document.layers().len();
        let opacity = (document.active_layer().opacity * 100.0).round() as i32;
        let theme = cx.theme();
        let (hover, selected, muted) = (theme.list_hover, theme.list_active, theme.muted_foreground);
        let action = |id: &'static str, icon: PandoraIcon, tooltip: &'static str, enabled: bool| {
            Button::new(id).icon(icon).ghost().small().tooltip(tooltip).disabled(!enabled)
        };
        let act = |act: fn(&mut Document)| Self::on_click(cx, move |this, _, cx| this.act(cx, act));

        let rows = document.layers().iter().enumerate().rev().map(|(index, layer)| {
            let visible = layer.visible;
            let name = layer.name.clone();
            h_flex()
                .id(("layer", index))
                .w_full()
                .h_7()
                .flex_shrink_0()
                .px_1()
                .gap_1()
                .rounded_sm()
                .cursor_pointer()
                .when_else(index == active, |this| this.bg(selected), |this| this.hover(|style| style.bg(hover)))
                .child(
                    Button::new(("layer-visible", index))
                        .icon(if visible { PandoraIcon::Eye } else { PandoraIcon::EyeOff })
                        .ghost()
                        .xsmall()
                        .tooltip(if visible {
                            editor::layers::hide()
                        } else {
                            editor::layers::show()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.act(cx, |document| document.toggle_layer(index));
                        })),
                )
                .child(if self.renaming == Some(index) {
                    Input::new(&self.layer_input).xsmall().flex_1().into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(!visible, |this| this.text_color(muted))
                        .child(name.clone())
                        .into_any_element()
                })
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if this.renaming == Some(index) {
                        return;
                    }
                    this.act(cx, |document| document.select_layer(index));
                    if event.click_count() == 2 {
                        this.renaming = Some(index);
                        let name = name.clone();
                        this.layer_input.update(cx, |input, cx| {
                            input.set_value(name, window, cx);
                            input.focus(window, cx);
                            input.select_all(window, cx);
                        });
                    } else {
                        this.focus.focus(window, cx);
                    }
                }))
        });

        v_flex()
            .w_full()
            .flex_shrink_0()
            .p_3()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .justify_between()
                    .child(div().font_medium().child(editor::layers::title()))
                    .child(
                        h_flex()
                            .child(
                                action("add-layer", PandoraIcon::Plus, editor::layers::add(), true)
                                    .on_click(act(Document::add_layer)),
                            )
                            .child(
                                action("copy-layer", PandoraIcon::Copy, editor::layers::duplicate(), true)
                                    .on_click(act(Document::duplicate_layer)),
                            )
                            .child(
                                action("layer-up", PandoraIcon::ArrowUp, editor::layers::up(), active + 1 < count)
                                    .on_click(act(|document| document.move_layer(true))),
                            )
                            .child(
                                action("layer-down", PandoraIcon::ArrowDown, editor::layers::down(), active > 0)
                                    .on_click(act(|document| document.move_layer(false))),
                            )
                            .child(
                                action(
                                    "merge-layer",
                                    PandoraIcon::ArrowDownToLine,
                                    editor::layers::merge(),
                                    active > 0,
                                )
                                .on_click(act(Document::merge_down)),
                            )
                            .child(
                                action("delete-layer", PandoraIcon::Trash2, editor::layers::delete(), count > 1)
                                    .on_click(act(Document::delete_layer)),
                            ),
                    ),
            )
            .child(v_flex().id("layers").max_h(px(144.0)).overflow_y_scroll().gap_0p5().children(rows))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().min_w(px(92.0)).child(editor::layers::opacity(opacity)))
                    .child(Slider::new(&self.sliders.opacity).flex_1()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::VIEWS;
    use crate::{
        skin_editor::layout::{Canvas, Layout},
        skin_renderer::{IdlePose, SkinProjection},
    };
    use schema::minecraft_profile::SkinVariant;

    #[test]
    fn the_view_buttons_show_their_side() {
        for variant in [SkinVariant::Classic, SkinVariant::Slim] {
            for (side, yaw, pitch) in VIEWS {
                let view = SkinProjection::new(
                    variant,
                    None,
                    None,
                    300.0,
                    400.0,
                    yaw,
                    pitch,
                    0.0,
                    &IdlePose::default(),
                    (0.0, 0.0),
                    1.0,
                    &[],
                );
                // A little off the middle, where the legs meet
                let hit = view.pick(152.0, 198.0).expect("the player is in the middle");
                let face = Layout::of(Canvas::Skin(variant)).face_at(hit.pixel.0 as i32, hit.pixel.1 as i32);
                assert_eq!(face.map(|face| face.side), Some(side), "{side:?} with a yaw of {yaw}");
            }
        }
    }
}
