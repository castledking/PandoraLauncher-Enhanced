use gpui::{prelude::*, *};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};

use crate::{
    component::generic_title_bar::TitleBar, entity::DataEntities, icon::PandoraIcon,
    modals::update_prompt::PendingUpdate,
};

#[derive(IntoElement)]
pub struct MainTitleBar {
    pub content: Vec<AnyElement>,
    /// Whether there's little room, so that what's next to the window's buttons should be small.
    pub compact: bool,
    pub update: Option<PendingUpdate>,
    pub data: DataEntities,
}

impl RenderOnce for MainTitleBar {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let update_button = self.update.map(|update| {
            let label = match update {
                PendingUpdate::Available(_) => t::system::update::available(),
                PendingUpdate::Restart(_) => t::system::update::restart::button(),
            };
            Button::new("update")
                .success()
                .compact()
                .small()
                .ml_2()
                .map(|button| {
                    if self.compact {
                        button.tooltip(label)
                    } else {
                        button.label(label)
                    }
                })
                .icon(PandoraIcon::Download)
                .on_click({
                    let data = self.data.clone();
                    move |_, window, cx| {
                        crate::modals::update_prompt::open_update_dialog(update.clone(), &data, window, cx);
                    }
                })
                .into_any_element()
        });

        TitleBar {
            left_content: self.content,
            right_content: update_button.into_iter().collect(),
            content_only: !crate::root::should_render_custom_titlebar(),
        }
    }
}
