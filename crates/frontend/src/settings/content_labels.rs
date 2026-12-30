use std::{collections::BTreeMap, rc::Rc, sync::Arc};

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Sizable, Size,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt, DropdownMenu},
    v_flex,
};
use schema::content_label::{ContentLabel, ContentLabelEdit, GlobalContentLabel, edit_global_label};

use crate::{
    component::{
        content_label::{self, LabelMenu, LabelTarget},
        installed_in::{self, InstalledIn, ObservedContent},
    },
    entity::DataEntities,
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    settings::{SettingGroup, SettingItem, SettingItemWidget, SettingPage},
};

pub(super) fn create_page(data: &DataEntities, window: &mut Window, cx: &mut App) -> SettingPage {
    SettingPage::new(t::settings::content_labels, vec![SettingGroup::new(None, items(data, window, cx))])
}

pub(super) fn items(data: &DataEntities, window: &mut Window, cx: &mut App) -> [SettingItem; 3] {
    let editor = cx.new(|cx| GlobalLabels::new(data.clone(), window, cx));
    [
        SettingItem {
            title: t::settings::content_labels::automatic,
            description: t::settings::content_labels::automatic_description,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.automatic_content_labels,
                |cfg, val| cfg.automatic_content_labels = val,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::instance::content::categories,
            description: t::instance::content::label::manage::description,
            widget: SettingItemWidget::Any(Rc::new(|_, _| {
                Button::new("manage-content-categories")
                    .label(t::instance::content::label::manage_categories())
                    .icon(PandoraIcon::Tags)
                    .on_click(|_, window, cx| crate::modals::content_label::open_manage_categories(window, cx))
                    .into_any_element()
            })),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::content_labels::global,
            description: t::settings::content_labels::description,
            widget: SettingItemWidget::FullWidth(Rc::new(move |_, _| editor.clone().into_any_element())),
            ..Default::default()
        },
    ]
}

const ROW_HEIGHT: Pixels = px(80.0);

/// Content with the label it has, or could have, and where it's installed.
struct LabelRow {
    label: GlobalContentLabel,
    places: Rc<[InstalledIn]>,
}

struct GlobalLabels {
    data: DataEntities,
    search: Entity<InputState>,
    observed: ObservedContent,
    /// The labels that `rows` were put together with.
    saved: Vec<GlobalContentLabel>,
    rows: Rc<[Rc<LabelRow>]>,
}

impl GlobalLabels {
    fn new(data: DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t::settings::content_labels::search()));
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            data,
            search,
            observed: ObservedContent::default(),
            saved: Vec::new(),
            rows: Rc::new([]),
        }
    }

    /// All content there is a label for or could be one for. Only put together again once something
    /// has changed, as this goes through everything that's installed.
    fn rows(&mut self, cx: &mut Context<Self>) -> Rc<[Rc<LabelRow>]> {
        let changed = self.observed.follow(&self.data.instances, cx);
        let saved = &InterfaceConfig::get(cx).global_content_labels;
        if changed || self.saved != *saved {
            self.saved = saved.clone();
            self.rows = self.candidates(cx).into_iter().map(Rc::new).collect();
        }
        self.rows.clone()
    }

    fn candidates(&self, cx: &App) -> Vec<LabelRow> {
        // Begin with saved assignments so they remain editable even after their last installation
        // is removed. Installed versions are then folded into one row per content identity.
        let mut rows = self.saved.clone();
        let mut identities: BTreeMap<Arc<str>, usize> = rows
            .iter()
            .enumerate()
            .flat_map(|(index, row)| row.keys.iter().cloned().map(move |key| (key, index)))
            .collect();
        let mut places = vec![Vec::<InstalledIn>::new(); rows.len()];
        installed_in::for_each_content(&self.data.instances, cx, |installed| {
            let keys = installed.keys();
            let index = keys.iter().find_map(|key| identities.get(key).copied()).unwrap_or_else(|| {
                rows.push(GlobalContentLabel {
                    keys: Vec::new(),
                    name: installed.summary.and_then(|summary| summary.name.clone()).unwrap_or_else(|| {
                        let filename = installed.filename.strip_suffix(".disabled").unwrap_or(&installed.filename);
                        filename.rsplit('/').next().unwrap_or(filename).into()
                    }),
                    label: ContentLabel::default(),
                });
                places.push(Vec::new());
                rows.len() - 1
            });
            places[index].extend(installed.place());
            for key in keys {
                identities.insert(key.clone(), index);
                if !rows[index].keys.contains(&key) {
                    rows[index].keys.push(key);
                }
            }
        });
        let mut rows = rows
            .into_iter()
            .zip(places)
            .map(|(label, mut places)| {
                installed_in::sort_places(&mut places);
                LabelRow {
                    label,
                    places: places.into(),
                }
            })
            .collect::<Vec<_>>();
        rows.sort_by(|a, b| {
            let (a, b) = (&a.label, &b.label);
            lexical_sort::natural_lexical_cmp(&a.name, &b.name).then_with(|| a.keys.cmp(&b.keys))
        });
        rows
    }

    fn render_row(&self, index: usize, row: &LabelRow, cx: &App) -> impl IntoElement {
        let LabelRow { label: row, places } = row;
        let config = InterfaceConfig::get(cx);
        // Without a category of its own, the content keeps the one its tags give it
        let automatic = content_label::automatic_category_for_global_keys(&row.keys, cx);
        let shown = row.label.resolve(&ContentLabel {
            category: automatic.clone(),
            ..ContentLabel::default()
        });
        let from_tags = automatic.is_some() && row.label.category.is_none() && !row.label.category_override;
        let color = content_label::resolve_color(&shown, &config.content_categories);
        let menu = Rc::new(LabelMenu {
            target: LabelTarget::Global {
                keys: row.keys.clone().into(),
                name: row.name.clone(),
            },
            labels: vec![row.label.clone()],
            automatic_category: automatic,
            preview_name: SharedString::from(row.name.clone()),
            backend_handle: self.data.backend_handle.clone(),
        });
        let keys = row.keys.clone();
        let name = row.name.clone();
        let identity = row.keys.first().map(|key| key.splitn(3, ':').collect::<Vec<_>>()).unwrap_or_default();
        let folder = match identity.first().copied() {
            Some("mods") => t::instance::content::mods(),
            Some("plugins") => t::server::plugins(),
            Some("resourcepacks") => t::instance::content::resourcepacks(),
            Some("datapacks") => t::instance::content::datapacks(),
            _ => t::instance::content::shaders(),
        };
        let kind = match identity.get(1).copied() {
            Some("modrinth") => "Modrinth",
            Some("curseforge") => "CurseForge",
            Some("id") => "ID",
            Some("name") => t::settings::content_labels::name(),
            _ => t::settings::content_labels::filename(),
        };
        let subtitle = format!("{folder} · {kind}: {}", identity.get(2).copied().unwrap_or_default());
        let mut row_element = h_flex()
            .id(("global-label", index))
            .h(ROW_HEIGHT)
            .w_full()
            .gap_2()
            .px_2()
            .rounded(cx.theme().radius)
            .child(content_label::swatch(color, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(SharedString::from(row.name.clone())))
                    .child(div().truncate().text_xs().text_color(cx.theme().muted_foreground).child(subtitle))
                    .child(installed_in::button(
                        ("global-label-installed-in", index),
                        places.clone(),
                        self.data.instances.clone(),
                        Size::XSmall,
                        cx,
                    )),
            )
            .when(from_tags, |this| {
                this.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t::settings::content_labels::from_tags()),
                )
            })
            .when_some(shown.category.as_deref(), |this, category| {
                let target = menu.target.clone();
                let backend_handle = self.data.backend_handle.clone();
                this.child(content_label::removable_category_chip(
                    ("global-label-category", index),
                    category,
                    content_label::category_color(Some(category), &config.content_categories),
                    move |_, cx| target.send(ContentLabelEdit::SetCategory(None), &backend_handle, cx),
                    cx,
                ))
            })
            .child(
                Button::new(("edit-global-label", index))
                    .small()
                    .outline()
                    .label(t::settings::content_labels::edit())
                    .icon(PandoraIcon::ChevronDown)
                    .dropdown_menu({
                        let menu = menu.clone();
                        move |popup, window, cx| menu.build(popup, window, cx)
                    }),
            )
            .when(!row.label.is_empty(), |this| {
                this.child(
                    Button::new(("remove-global-label", index))
                        .small()
                        .danger()
                        .icon(PandoraIcon::Trash2)
                        .tooltip(t::settings::content_labels::remove())
                        .on_click(move |_, _, cx| {
                            edit_global_label(
                                &mut InterfaceConfig::get_mut(cx).global_content_labels,
                                &keys,
                                name.clone(),
                                &ContentLabelEdit::Clear,
                            );
                            cx.refresh_windows();
                        }),
                )
            })
            .context_menu(move |popup, window, cx| menu.build(popup, window, cx));
        if let Some(color) = color {
            let (background, _) = content_label::row_tint(color, false, cx);
            row_element = row_element.bg(background);
        }
        row_element
    }
}

impl Render for GlobalLabels {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let rows: Rc<[_]> = self
            .rows(cx)
            .iter()
            .filter(|row| {
                let LabelRow { label: row, places } = &***row;
                query.is_empty()
                    || places.iter().any(|place| place.name.to_lowercase().contains(&query))
                    || row.name.to_lowercase().contains(&query)
                    || row.keys.iter().any(|key| key.to_lowercase().contains(&query))
                    || (if row.label.category.is_some() || row.label.category_override {
                        row.label.category.clone()
                    } else {
                        content_label::automatic_category_for_global_keys(&row.keys, cx)
                    })
                    .is_some_and(|category| content_label::category_name(&category).to_lowercase().contains(&query))
            })
            .cloned()
            .collect();
        let count = rows.len();
        v_flex()
            .w_full()
            .gap_3()
            .child(Input::new(&self.search).prefix(gpui_component::Icon::new(PandoraIcon::Search)))
            .children(crate::explained(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t::settings::content_labels::fallback_hint()),
                cx,
            ))
            .when(count == 0, |this| {
                this.child(
                    div()
                        .py_4()
                        .text_color(cx.theme().muted_foreground)
                        .child(t::settings::content_labels::empty()),
                )
            })
            .when(count > 0, |this| {
                this.child(
                    uniform_list(
                        "global-content-labels",
                        count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                            range.map(|index| this.render_row(index, &rows[index], cx).into_any_element()).collect()
                        }),
                    )
                    .w_full()
                    .h(ROW_HEIGHT * count.min(7) as f32),
                )
            })
    }
}
