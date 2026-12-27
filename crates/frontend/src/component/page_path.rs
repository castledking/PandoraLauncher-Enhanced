use std::sync::Arc;

use gpui::*;
use gpui_component::{
    ActiveTheme, Icon, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
};

use crate::{entity::DataEntities, icon::PandoraIcon, interface_config::InterfaceConfig, ui::PageType};

#[derive(IntoElement)]
pub struct PagePath {
    data: DataEntities,
    main_page: PageType,
    breadcrumb: Arc<[PageType]>,
}

impl PagePath {
    pub fn new(data: DataEntities, main_page: PageType, breadcrumb: Arc<[PageType]>) -> Self {
        Self {
            data,
            main_page,
            breadcrumb,
        }
    }
}

impl RenderOnce for PagePath {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let current = self.main_page.title(&self.data, cx);
        let config = InterfaceConfig::get(cx);
        // The page's game is named next to it, except in the classic look, which is all Minecraft
        let title = if !config.workspace.classic_look
            && self.breadcrumb.is_empty()
            && let Some((game, page)) = self.main_page.workspace()
            && matches!(
                self.main_page,
                PageType::Quickplay
                    | PageType::Instances
                    | PageType::Servers
                    | PageType::Skins
                    | PageType::Capes
                    | PageType::Modrinth { installing_for: None }
                    | PageType::Curseforge { installing_for: None }
                    | PageType::Horizon { .. }
                    | PageType::Hytale { .. }
            ) {
            let label = format!("{} {}", game.name(), page.title());
            let navigation = config.workspace.clone();
            let show_quickplay = config.show_quickplay_page;
            let show_skins = !config.hide_skins;
            if navigation.games().count() > 1 {
                Button::new("workspace-title")
                    .ghost()
                    .small()
                    .label(label)
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        navigation.games().fold(menu, |menu, choice| {
                            let target = navigation.target(choice, Some(page), show_quickplay, show_skins);
                            let target_page = target.workspace().map_or(page, |(_, page)| page);
                            menu.item(
                                PopupMenuItem::new(format!("{} {}", choice.name(), target_page.title()))
                                    .checked(choice == game)
                                    .on_click(move |_, window, cx| {
                                        if choice != game {
                                            crate::root::switch_page(target.clone(), &[], window, cx);
                                        }
                                    }),
                            )
                        })
                    })
                    .into_any_element()
            } else {
                div().child(label).into_any_element()
            }
        } else {
            div().child(current).into_any_element()
        };

        h_flex()
            .gap_1p5()
            .text_lg()
            .text_color(cx.theme().muted_foreground)
            .children(self.breadcrumb.iter().enumerate().flat_map(|(i, page)| {
                let item = div()
                    .id(i)
                    .child(page.title(&self.data, cx))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |_, window, _| {
                        window.prevent_default();
                    })
                    .on_click({
                        let pages = self.breadcrumb.clone();
                        move |_, window, cx| {
                            let page = pages[i].clone();
                            let rest = &pages[0..i];
                            crate::root::switch_page(page, rest, window, cx);
                        }
                    })
                    .into_any_element();
                [
                    item,
                    Icon::new(PandoraIcon::ChevronRight).size_4().top_px().into_any_element(),
                ]
            }))
            .child(div().text_color(cx.theme().foreground).child(title))
    }
}
