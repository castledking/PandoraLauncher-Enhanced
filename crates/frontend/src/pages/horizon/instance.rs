//! A Horizon instance's own page, opened from its card or row, with tabs a Minecraft instance has.
//! What's in its folder is read and changed by Pandora itself. What Horizon's browser installed goes
//! through its launcher.
pub mod content;
mod quickplay;
mod settings;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use bridge::{
    horizon::{Instance, Kind, is_server},
    message::LogSource,
};
use gpui::{prelude::*, *};
use gpui_component::{
    button::{Button, ButtonVariants},
    h_flex,
    tab::{Tab, TabBar},
    v_flex,
};

use crate::{
    entity::{DataEntities, horizon::Connection},
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    pages::{
        instance::{
            content_subpage::ContentType, instance_page::InstanceSubpageType, logs_subpage::InstanceLogsSubpage,
            screenshots_subpage::InstanceScreenshotsSubpage,
        },
        page::Page,
    },
    root,
    ui::PageType,
    workspace::{DiscoverProvider, WorkspacePage},
};

use super::list::{Item, menu_button, power_button};

const INSTANCES: PageType = PageType::Horizon {
    page: WorkspacePage::Instances,
};

/// The tabs, in the order a Minecraft instance has them.
const TABS: [InstanceSubpageType; 8] = [
    InstanceSubpageType::Quickplay,
    InstanceSubpageType::Logs,
    InstanceSubpageType::Mods,
    InstanceSubpageType::ResourcePacks,
    InstanceSubpageType::Screenshots,
    InstanceSubpageType::Shaders,
    InstanceSubpageType::Datapacks,
    InstanceSubpageType::Settings,
];

/// Opens an instance's page.
pub fn open(instance: &str, window: &mut Window, cx: &mut App) {
    let page = PageType::HorizonInstance {
        id: instance.to_owned().into(),
    };
    root::switch_page(page, &[INSTANCES], window, cx);
}

/// Opens the settings on an instance's page.
pub fn open_settings(instance: &str, window: &mut Window, cx: &mut App) {
    InterfaceConfig::get_mut(cx).instance_subpage = InstanceSubpageType::Settings;
    open(instance, window, cx);
}

/// Opens Discover to add something to an instance, coming back to its page afterwards.
pub fn discover_for(
    data: &DataEntities,
    instance: &Instance,
    kind: Kind,
    provider: DiscoverProvider,
    window: &mut Window,
    cx: &mut App,
) {
    let workspace = &mut InterfaceConfig::get_mut(cx).workspace;
    workspace.horizon_target = Some(instance.id.clone());
    workspace.set_provider(schema::game::GameId::Horizon, provider);
    data.horizon.update(cx, |state, _| state.discover_kind = kind);
    let path = if is_server(&instance.id) {
        let servers = PageType::Horizon {
            page: WorkspacePage::Servers,
        };
        [servers, super::server::route(&instance.home)]
    } else {
        let page = PageType::HorizonInstance {
            id: instance.id.clone().into(),
        };
        [INSTANCES, page]
    };
    let discover = PageType::Horizon {
        page: WorkspacePage::Discover,
    };
    root::switch_page(discover, &path, window, cx);
}

pub struct HorizonInstancePage {
    data: DataEntities,
    id: SharedString,
    subpage: Option<(InstanceSubpageType, PathBuf, AnyView)>,
    _subscriptions: Vec<Subscription>,
}

impl HorizonInstancePage {
    pub fn new(id: SharedString, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = super::keep_fresh(data, window, cx);
        // The content tabs need this, and it takes a while
        data.horizon.update(cx, |state, cx| state.load_installed(&id, cx));
        // One that's deleted takes its page with it
        subscriptions.push(cx.observe_in(&data.horizon, window, |page, state, window, cx| {
            let state = state.read(cx);
            let gone = state.connection == Connection::Ready && state.instance(&page.id).is_none();
            let shown =
                matches!(&InterfaceConfig::get(cx).main_page, PageType::HorizonInstance { id } if *id == page.id);
            if gone && shown && page.subpage.take().is_some() {
                window.defer(cx, |window, cx| root::switch_page(INSTANCES, &[], window, cx));
            }
        }));
        Self {
            data: data.clone(),
            id,
            subpage: None,
            _subscriptions: subscriptions,
        }
    }

    fn instance(&self, cx: &App) -> Option<Instance> {
        self.data.horizon.read(cx).instance(&self.id).cloned()
    }

    fn create_subpage(
        &self,
        tab: InstanceSubpageType,
        instance: &Instance,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyView {
        let data = &self.data;
        let home: Arc<Path> = instance.home.as_path().into();
        let content = |content_type, window: &mut Window, cx: &mut App| {
            cx.new(|cx| content::HorizonContentSubpage::new(instance, content_type, data, window, cx))
                .into()
        };
        match tab {
            InstanceSubpageType::Mods => content(ContentType::Mods, window, cx),
            InstanceSubpageType::ResourcePacks => content(ContentType::ResourcePacks, window, cx),
            InstanceSubpageType::Datapacks => content(ContentType::Datapacks, window, cx),
            InstanceSubpageType::Shaders => content(ContentType::Shaders, window, cx),
            InstanceSubpageType::Settings => {
                cx.new(|cx| settings::HorizonSettingsSubpage::new(instance, data, window, cx)).into()
            },
            InstanceSubpageType::Quickplay => {
                cx.new(|cx| quickplay::HorizonQuickplaySubpage::new(instance, data, window, cx)).into()
            },
            InstanceSubpageType::Screenshots => {
                cx.new(|cx| InstanceScreenshotsSubpage::for_horizon(home, data, window, cx)).into()
            },
            _ => {
                let backend = data.backend_handle.clone();
                cx.new(|cx| InstanceLogsSubpage::new(LogSource::Folder(home), backend, window, cx)).into()
            },
        }
    }
}

impl Page for HorizonInstancePage {
    fn controls(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let instance = self.instance(cx)?;
        let folder = instance.home.clone();
        let open_folder = Button::new("horizon-open-folder")
            .info()
            .icon(PandoraIcon::FolderOpen)
            .label(t::horizon::open_folder())
            .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx));
        let add_mods = instance.takes_content().then(|| {
            let (data, instance) = (self.data.clone(), instance.clone());
            Button::new("horizon-page-add-mods")
                .info()
                .icon(PandoraIcon::Puzzle)
                .label(t::horizon::instances::add_mods())
                .on_click(move |_, window, cx| {
                    let provider = InterfaceConfig::get(cx).workspace.provider(schema::game::GameId::Horizon);
                    discover_for(&data, &instance, Kind::Mod, provider, window, cx);
                })
        });
        let item = Item::Instance(instance);
        Some(
            h_flex()
                .gap_3()
                .child(power_button(0, &item, &self.data, cx))
                .child(open_folder)
                .children(add_mods)
                .child(menu_button(0, &item, &self.data, gpui_component::Size::Medium))
                .into_any_element(),
        )
    }

    fn scrollable(&self, _: &App) -> bool {
        false
    }
}

/// The tab to show: the one last open in any instance, when this kind has it.
fn shown_tab(last: InstanceSubpageType, quickplay: bool) -> InstanceSubpageType {
    let shown = |tab| TABS.contains(&tab) && (quickplay || tab != InstanceSubpageType::Quickplay);
    [last, InstanceSubpageType::Quickplay]
        .into_iter()
        .find(|tab| shown(*tab))
        .unwrap_or(InstanceSubpageType::Logs)
}

impl Render for HorizonInstancePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(instance) = self.instance(cx) else {
            if let Some(welcome) = super::not_connected(&self.data, cx) {
                return welcome;
            }
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .child(t::instance::unable_to_find())
                .child(
                    Button::new("horizon-back")
                        .label(t::instance::title())
                        .on_click(|_, window, cx| root::switch_page(INSTANCES, &[], window, cx)),
                )
                .into_any_element();
        };
        let config = InterfaceConfig::get(cx);
        let quickplay = config.show_instance_quickplay;
        let tab = shown_tab(config.instance_subpage, quickplay);
        // Horizon can update the folder for the same ID. Each tab owns its folder and actions.
        let subpage = match &self.subpage {
            Some((current, home, subpage)) if *current == tab && *home == instance.home => subpage.clone(),
            _ => {
                let subpage = self.create_subpage(tab, &instance, window, cx);
                self.subpage = Some((tab, instance.home.clone(), subpage.clone()));
                subpage
            },
        };
        let tabs: Vec<_> = TABS
            .into_iter()
            .filter(|tab| quickplay || *tab != InstanceSubpageType::Quickplay)
            .collect();
        let selected = tabs.iter().position(|shown| *shown == tab).unwrap_or(0);
        v_flex()
            .size_full()
            .child(
                TabBar::new("horizon-tabs")
                    .prefix(div().w_4())
                    .selected_index(selected)
                    .underline()
                    .children(tabs.iter().map(|tab| Tab::new().label(tab.label())))
                    .on_click(cx.listener(move |_, index: &usize, _, cx| {
                        if let Some(tab) = tabs.get(*index) {
                            InterfaceConfig::get_mut(cx).instance_subpage = *tab;
                            cx.notify();
                        }
                    })),
            )
            .child(v_flex().flex_1().min_h_0().size_full().child(subpage))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{InstanceSubpageType::*, shown_tab};

    #[test]
    fn remembered_tab_respects_horizon_and_quickplay_availability() {
        assert_eq!(shown_tab(LiveGameOutput, true), Quickplay);
        assert_eq!(shown_tab(LiveGameOutput, false), Logs);
        assert_eq!(shown_tab(Quickplay, false), Logs);
        assert_eq!(shown_tab(Screenshots, false), Screenshots);
    }
}
