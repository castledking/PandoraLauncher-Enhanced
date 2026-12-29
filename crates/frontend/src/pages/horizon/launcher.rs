//! Installation, sign-in and game versions for the selected Horizon launcher.
use std::path::PathBuf;

use bridge::horizon::{Instance, Request, Response};
use gpui::{prelude::*, *};
use gpui_component::{
    WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    notification::NotificationType,
    select::{Select, SelectState},
    v_flex,
};

use crate::{
    component::named_dropdown::{NamedDropdown, NamedDropdownItem},
    entity::{
        DataEntities,
        horizon::{self, Connection},
    },
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
};

// Skyline's wrapper sets the game and launcher homes. Starting the binary beside it
// directly would use the stock installation's instances and accounts.
fn skyline() -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let home = std::env::var_os("SKYLINE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(directories::BaseDirs::new()?.home_dir().join(".local/share/skyline")))?;
    let wrapper = home.join("skyline");
    wrapper.is_file().then_some(wrapper)
}

pub(super) fn menu(data: &DataEntities, cx: &App) -> impl IntoElement {
    let data = data.clone();
    let chosen = InterfaceConfig::get(cx).workspace.horizon_launcher.clone();
    let label = if chosen.as_ref().is_some_and(|p| p.ends_with("skyline")) {
        "Skyline"
    } else {
        t::horizon::launcher()
    };
    Button::new("horizon-launcher")
        .label(label)
        .icon(PandoraIcon::ChevronDown)
        .tooltip(
            chosen
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| t::horizon::automatic().into()),
        )
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, cx| {
            let state = data.horizon.read(cx);
            let busy = !state.can_switch();
            let menu = if matches!(state.connection, Connection::Ready) {
                let open = data.clone();
                let sign = data.clone();
                let import = data.clone();
                menu.item(
                    PopupMenuItem::new(t::horizon::open())
                        .icon(PandoraIcon::ExternalLink)
                        .on_click(move |_, window, cx| horizon::open_launcher(&open, window, cx)),
                )
                .item(
                    PopupMenuItem::new(t::horizon::sign_in())
                        .disabled(busy)
                        .on_click(move |_, window, cx| sign_in(&sign, window, cx)),
                )
                .item(
                    PopupMenuItem::new(t::horizon::import_build())
                        .disabled(busy)
                        .on_click(move |_, window, cx| pick_build(&import, window, cx)),
                )
                .separator()
            } else {
                menu
            };
            let automatic = data.horizon.clone();
            let choose = data.clone();
            menu.item(
                PopupMenuItem::new(t::horizon::automatic())
                    .checked(chosen.is_none())
                    .disabled(busy)
                    .on_click(move |_, _, cx| automatic.update(cx, |state, cx| state.use_launcher(None, cx))),
            )
            .when_some(skyline(), |menu, wrapper| {
                let state = data.horizon.clone();
                menu.item(
                    PopupMenuItem::new(t::horizon::skyline())
                        .checked(chosen.as_ref() == Some(&wrapper))
                        .disabled(busy)
                        .on_click(move |_, _, cx| {
                            state.update(cx, |state, cx| state.use_launcher(Some(wrapper.clone()), cx))
                        }),
                )
            })
            .item(
                PopupMenuItem::new(t::horizon::welcome::choose())
                    .icon(PandoraIcon::FolderOpen)
                    .disabled(busy)
                    .on_click(move |_, window, cx| super::choose_launcher(&choose, window, cx)),
            )
        })
}

fn sign_in(data: &DataEntities, window: &mut Window, cx: &mut App) {
    let account = data.accounts.read(cx).selected_account.as_ref();
    if account.is_some_and(|a| a.offline) {
        window.push_notification((NotificationType::Error, SharedString::from(t::horizon::needs_microsoft())), cx);
        return;
    }
    let request = Request::SignIn(account.map(|a| a.uuid));
    horizon::change(data, request, t::login::error(), true, window, cx, |_, window, cx| {
        window.push_notification((NotificationType::Success, SharedString::from(t::horizon::signed_in())), cx);
    });
}

pub(super) type VersionSelect = Entity<SelectState<NamedDropdown<Option<String>>>>;

pub(super) fn versions(
    data: &DataEntities,
    current: Option<String>,
    follow_latest: bool,
    window: &mut Window,
    cx: &mut App,
) -> VersionSelect {
    let installed = &data.horizon.read(cx).versions;
    let mut items = Vec::new();
    if follow_latest {
        items.push(NamedDropdownItem {
            name: SharedString::from(t::horizon::instances::newest_version()).into(),
            item: None,
        });
    }
    items.extend(installed.iter().map(|tag| NamedDropdownItem {
        name: SharedString::from(tag.clone()).into(),
        item: Some(tag.clone()),
    }));
    let selected = current.filter(|v| installed.contains(v)).or_else(|| items.first()?.item.clone());
    NamedDropdown::create_and_select(items, selected, window, cx)
}

pub(super) fn change_version(data: &DataEntities, instance: &Instance, window: &mut Window, cx: &mut App) {
    version_dialog(data, VersionTarget::Instance(instance.clone()), window, cx);
}

fn pick_build(data: &DataEntities, window: &mut Window, cx: &mut App) {
    if data.horizon.read(cx).versions.is_empty() {
        window.push_notification((NotificationType::Error, SharedString::from(t::horizon::no_base())), cx);
        return;
    }
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(t::horizon::import_build().into()),
    });
    let data = data.clone();
    let launcher = InterfaceConfig::get(cx).workspace.horizon_launcher.clone();
    window
        .spawn(cx, async move |cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.into_iter().next()
            {
                _ = cx.update(|window, cx| {
                    if InterfaceConfig::get(cx).workspace.horizon_launcher != launcher
                        || data.horizon.read(cx).versions.is_empty()
                    {
                        return;
                    }
                    version_dialog(&data, VersionTarget::Import(path), window, cx);
                });
            }
        })
        .detach();
}

#[derive(Clone)]
enum VersionTarget {
    Instance(Instance),
    Import(PathBuf),
}

fn version_dialog(data: &DataEntities, target: VersionTarget, window: &mut Window, cx: &mut App) {
    let (title, description, current) = match &target {
        VersionTarget::Instance(instance) => {
            (t::horizon::change_version(), instance.name.clone(), instance.version.clone())
        },
        VersionTarget::Import(path) => (t::horizon::import_build(), path.display().to_string(), None),
    };
    let import = matches!(target, VersionTarget::Import(_));
    let select = versions(data, current, !import, window, cx);
    let data = data.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let select = select.clone();
        let data = data.clone();
        let target = target.clone();
        dialog
            .title(title)
            .child(
                v_flex()
                    .gap_3()
                    .child(div().text_sm().child(description.clone()))
                    .child(if import {
                        t::horizon::base_version()
                    } else {
                        t::horizon::version()
                    })
                    .child(Select::new(&select).w_full())
                    .when(import, |body| body.child(div().text_sm().child(t::horizon::trust_build()))),
            )
            .footer(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        Button::new("cancel")
                            .flex_1()
                            .label(t::common::cancel())
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("version-confirm")
                            .flex_1()
                            .when_else(
                                import,
                                |b| b.danger().label(t::horizon::trust_import()),
                                |b| b.success().label(t::common::save()),
                            )
                            .on_click(move |_, window, cx| {
                                let Some(version) = select.read(cx).selected_value().cloned() else {
                                    return;
                                };
                                let request = match &target {
                                    VersionTarget::Instance(instance) => Request::SetVersion {
                                        id: instance.id.clone(),
                                        version: version.unwrap_or_else(|| "latest".into()),
                                    },
                                    VersionTarget::Import(path) => {
                                        let Some(base) = version else {
                                            return;
                                        };
                                        Request::ImportBuild {
                                            path: path.clone(),
                                            base,
                                            trust_unsigned: true,
                                        }
                                    },
                                };
                                window.close_dialog(cx);
                                horizon::change(
                                    &data,
                                    request,
                                    t::horizon::change_error(),
                                    true,
                                    window,
                                    cx,
                                    |response, window, cx| {
                                        if let Response::Imported(tag) = response {
                                            window.push_notification(
                                                (
                                                    NotificationType::Success,
                                                    SharedString::from(t::horizon::imported(&tag)),
                                                ),
                                                cx,
                                            );
                                        }
                                    },
                                );
                            }),
                    ),
            )
    });
}
