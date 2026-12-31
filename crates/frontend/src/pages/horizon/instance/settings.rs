//! An instance's settings, laid out as a Minecraft instance's are. Horizon keeps all of them, so a
//! change is handed to its launcher, a moment after the last one.
use std::{path::Path, time::Duration};

use bridge::{
    horizon::{Instance, LaunchHooks, LaunchSettings, PlayOptions, Request, Response},
    instance::InstanceStatus,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    scroll::ScrollableElement,
    select::{Select, SelectEvent},
    spinner::Spinner,
    v_flex,
};

use crate::{
    component::{horizontal_sections::HorizontalSections, named_dropdown::NamedDropdown, path_label::PathLabel},
    entity::{DataEntities, horizon},
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    modals::export_instance::open_export_horizon,
    pages::horizon::{
        launcher::{self, VersionSelect},
        list::{self, Item, open_remove_dialog},
        runtime::{RuntimeChanged, RuntimeSettings},
    },
};

/// How long after the last change it's saved. Typing makes many.
const SAVE_AFTER: Duration = Duration::from_millis(700);

/// Keeps what Horizon has no setting for, which Pandora passes on when it's played.
fn keep(home: &Path, options: PlayOptions, cx: &mut App) {
    let saved = &mut InterfaceConfig::get_mut(cx).workspace.horizon_play;
    if options == PlayOptions::default() {
        saved.remove(home);
    } else {
        saved.insert(home.to_owned(), options);
    }
}

/// A command that runs around the game. Turned off it's kept until the page is left.
struct Hook {
    enabled: bool,
    command: Entity<TextareaState>,
}

impl Hook {
    fn new(command: String, window: &mut Window, cx: &mut Context<HorizonSettingsSubpage>) -> Self {
        let enabled = !command.is_empty();
        let command = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 4).default_value(command));
        cx.subscribe_in(&command, window, |page, _, event: &InputEvent, window, cx| {
            if let InputEvent::Change = event {
                page.save_soon(window, cx);
            }
        })
        .detach();
        Self { enabled, command }
    }

    fn value(&self, cx: &App) -> String {
        if self.enabled {
            self.command.read(cx).value().trim().to_owned()
        } else {
            String::new()
        }
    }
}

struct Hooks {
    wrapper: Hook,
    pre_launch: Hook,
    post_exit: Hook,
    gamemode: bool,
    mangohud: bool,
    dedicated_gpu: bool,
}

impl Hooks {
    fn read(&self, cx: &App) -> LaunchHooks {
        LaunchHooks {
            pre_launch: self.pre_launch.value(cx),
            wrapper: self.wrapper.value(cx),
            post_exit: self.post_exit.value(cx),
            gamemode: self.gamemode,
            mangohud: self.mangohud,
            dedicated_gpu: self.dedicated_gpu,
        }
    }
}

pub struct HorizonSettingsSubpage {
    data: DataEntities,
    instance: Instance,
    name: Entity<InputState>,
    version: Option<VersionSelect>,
    folder: PathLabel,
    /// Shown once Horizon has said what they are.
    runtime: Option<Entity<RuntimeSettings>>,
    hooks: Option<Hooks>,
    /// What Horizon last said, to tell when something else has changed them.
    saved: Option<LaunchSettings>,
    sandbox: bool,
    no_network: bool,
    sandbox_available: bool,
    saving: bool,
    /// Something was changed while the last change was being saved.
    save_again: bool,
    /// Something was changed that isn't on its way yet.
    unsaved: bool,
    _save_task: Task<()>,
}

impl HorizonSettingsSubpage {
    pub fn new(instance: &Instance, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&data.horizon, |page: &mut Self, state, cx| {
            if let Some(instance) = state.read(cx).instance(&page.instance.id) {
                page.instance = instance.clone();
            }
            cx.notify();
        })
        .detach();
        // Leaving the page right after a change mustn't lose it
        cx.on_release(Self::save_on_leaving).detach();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(instance.name.clone()));
        cx.subscribe(&name, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        let versions = instance.takes_content() && !data.horizon.read(cx).versions.is_empty();
        let version = versions.then(|| launcher::versions(data, instance.version.clone(), true, window, cx));
        if let Some(version) = &version {
            cx.subscribe_in(version, window, Self::on_version).detach();
        }
        let page = cx.entity();
        // The page may be opened from what's being told about Horizon, which can't be asked just then
        window.defer(cx, move |window, cx| page.update(cx, |page, cx| page.load(window, cx)));
        let shared = instance.id == "horizon" || instance.kind == "default";
        Self {
            data: data.clone(),
            instance: instance.clone(),
            name,
            version,
            folder: PathLabel::new(instance.home.as_path(), true),
            runtime: None,
            hooks: None,
            saved: None,
            sandbox: false,
            no_network: false,
            sandbox_available: cfg!(target_os = "linux") && !shared && command::linux_sandbox_available(),
            saving: false,
            save_again: false,
            unsaved: false,
            _save_task: Task::ready(()),
        }
    }

    fn on_version(
        &mut self,
        _: &VersionSelect,
        event: &SelectEvent<NamedDropdown<Option<String>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(version)) = event else {
            return;
        };
        let request = Request::SetVersion {
            id: self.instance.id.clone(),
            version: version.clone().unwrap_or_else(|| "latest".into()),
        };
        horizon::change(&self.data, request, t::horizon::change_error(), false, window, cx, |_, _, _| {});
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = Request::LaunchSettings {
            id: self.instance.id.clone(),
            home: self.instance.home.clone(),
        };
        let page = cx.weak_entity();
        horizon::change(
            &self.data,
            request,
            t::horizon::change_error(),
            false,
            window,
            cx,
            move |answer, window, cx| {
                if let Response::LaunchSettings(settings) = answer {
                    _ = page.update(cx, |page, cx| page.loaded(settings, window, cx));
                }
            },
        );
    }

    fn loaded(&mut self, settings: LaunchSettings, window: &mut Window, cx: &mut Context<Self>) {
        // After saving there's only what it's now to compare to
        if self.runtime.is_none() {
            let options = InterfaceConfig::get(cx).workspace.horizon_play.get(&self.instance.home).cloned();
            let options = options.unwrap_or_default();
            self.sandbox = settings.sandbox || options.sandbox;
            self.no_network = settings.no_network || options.no_network;
            let runtime = cx.new(|cx| {
                let environment = &settings.environment;
                RuntimeSettings::new(
                    options.arguments,
                    environment,
                    options.memory,
                    options.jvm_flags,
                    &self.instance.id,
                    &self.data,
                    window,
                    cx,
                )
            });
            cx.subscribe_in(&runtime, window, |page, _, RuntimeChanged, window, cx| page.save_soon(window, cx))
                .detach();
            self.runtime = Some(runtime);
            let hooks = &settings.hooks;
            self.hooks = Some(Hooks {
                wrapper: Hook::new(hooks.wrapper.clone(), window, cx),
                pre_launch: Hook::new(hooks.pre_launch.clone(), window, cx),
                post_exit: Hook::new(hooks.post_exit.clone(), window, cx),
                gamemode: hooks.gamemode,
                mangohud: hooks.mangohud,
                dedicated_gpu: hooks.dedicated_gpu,
            });
        }
        self.saved = Some(settings);
        self.saving = false;
        if std::mem::take(&mut self.save_again) {
            self.save(window, cx);
        }
        cx.notify();
    }

    fn save_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unsaved = true;
        self._save_task = cx.spawn_in(window, async |page, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            _ = page.update_in(cx, |page, window, cx| page.save(window, cx));
        });
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            self.save_again = true;
            return;
        }
        let Some((request, options)) = self.saved.clone().and_then(|previous| self.request(previous, cx)) else {
            return;
        };
        self.unsaved = false;
        self.saving = true;
        let home = self.instance.home.clone();
        let page = cx.weak_entity();
        let answer = horizon::send(&self.data, request, cx);
        cx.spawn_in(window, async move |_, cx| {
            let answer = answer.await;
            _ = cx.update(|window, cx| {
                match answer {
                    Ok(_) => keep(&home, options, cx),
                    Err(error) => horizon::show_error(&error, window, cx),
                }
                // Horizon may write it another way than it was typed
                _ = page.update(cx, |page, cx| {
                    page.saving = false;
                    page.load(window, cx);
                });
            });
        })
        .detach();
    }

    fn request(&self, previous: LaunchSettings, cx: &App) -> Option<(Request, PlayOptions)> {
        let runtime = self.runtime.as_ref()?.read(cx);
        let options = runtime.play_options(self.sandbox, self.no_network, cx);
        let request = Request::SaveLaunchSettings {
            id: self.instance.id.clone(),
            home: self.instance.home.clone(),
            previous,
            environment: runtime.whole_environment(cx),
            options: options.clone(),
            hooks: self.hooks.as_ref()?.read(cx),
        };
        Some((request, options))
    }

    fn save_on_leaving(&mut self, cx: &mut App) {
        if !self.unsaved && !self.save_again {
            return;
        }
        let Some(previous) = self.saved.clone() else { return };
        let Some((mut request, options)) = self.request(previous, cx) else {
            return;
        };
        let (data, id, home) = (self.data.clone(), self.instance.id.clone(), self.instance.home.clone());
        cx.spawn(async move |cx| {
            // A change before this one may have been saved meanwhile
            let now = Request::LaunchSettings { id, home: home.clone() };
            let now = cx.update(|cx| horizon::send(&data, now, cx)).await;
            if let (Ok(Response::LaunchSettings(now)), Request::SaveLaunchSettings { previous, .. }) =
                (now, &mut request)
            {
                *previous = now;
            }
            match cx.update(|cx| horizon::send(&data, request, cx)).await {
                Ok(_) => cx.update(|cx| keep(&home, options, cx)),
                Err(error) => log::error!("Unable to save the settings of a Horizon instance: {error}"),
            }
        })
        .detach();
    }

    fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = Request::RenameInstance {
            id: self.instance.id.clone(),
            name: self.name.read(cx).value().trim().to_owned(),
        };
        horizon::change(&self.data, request, t::horizon::change_error(), false, window, cx, |_, _, _| {});
    }
}

impl HorizonSettingsSubpage {
    fn render_hook(
        id: &'static str,
        label: &'static str,
        current: &Hook,
        hook: fn(&mut Hooks) -> &mut Hook,
        cx: &Context<Self>,
    ) -> Div {
        v_flex()
            .gap_1()
            .child(Checkbox::new(id).label(label).checked(current.enabled).on_click(cx.listener(
                move |page, value: &bool, window, cx| {
                    if let Some(hooks) = &mut page.hooks {
                        hook(hooks).enabled = *value;
                        page.save_soon(window, cx);
                        cx.notify();
                    }
                },
            )))
            .child(Textarea::new(&current.command).disabled(!current.enabled))
    }

    fn render_hooks(&self, cx: &Context<Self>) -> Option<Div> {
        let hooks = self.hooks.as_ref()?;
        let (has_gamemode, has_mangohud) = self
            .saved
            .as_ref()
            .map_or((false, false), |saved| (saved.has_gamemode, saved.has_mangohud));
        let toggle = |id: &'static str, label, on: bool, possible: bool, option: fn(&mut Hooks) -> &mut bool| {
            Checkbox::new(id)
                .label(label)
                .checked(on && possible)
                .disabled(!possible)
                .on_click(cx.listener(move |page, value: &bool, window, cx| {
                    if let Some(hooks) = &mut page.hooks {
                        *option(hooks) = *value;
                        page.save_soon(window, cx);
                        cx.notify();
                    }
                }))
        };
        let linux = cfg!(target_os = "linux").then(|| {
            v_flex()
                .gap_1()
                .child(t::instance::linux::label())
                .child(toggle(
                    "use_mangohud",
                    t::instance::linux::use_mangohud(),
                    hooks.mangohud,
                    has_mangohud,
                    |hooks| &mut hooks.mangohud,
                ))
                .child(toggle(
                    "use_gamemode",
                    t::instance::linux::use_gamemode(),
                    hooks.gamemode,
                    has_gamemode,
                    |hooks| &mut hooks.gamemode,
                ))
                .child(toggle(
                    "use_discrete_gpu",
                    t::instance::linux::use_discrete_gpu(),
                    hooks.dedicated_gpu,
                    true,
                    |hooks| &mut hooks.dedicated_gpu,
                ))
        });
        Some(
            v_flex()
                .gap_4()
                .child(Self::render_hook(
                    "wrapper_command",
                    t::instance::wrapper_command(),
                    &hooks.wrapper,
                    |hooks| &mut hooks.wrapper,
                    cx,
                ))
                .child(Self::render_hook(
                    "pre_launch_hook",
                    t::instance::pre_launch_hook(),
                    &hooks.pre_launch,
                    |hooks| &mut hooks.pre_launch,
                    cx,
                ))
                .child(Self::render_hook(
                    "post_exit_hook",
                    t::instance::post_exit_hook(),
                    &hooks.post_exit,
                    |hooks| &mut hooks.post_exit,
                    cx,
                ))
                .children(linux),
        )
    }
}

impl Render for HorizonSettingsSubpage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.data.horizon.read(cx).status(&self.instance.id) != InstanceStatus::NotRunning;
        let theme = cx.theme();
        let (radius, border, muted) = (theme.radius, theme.border, theme.muted_foreground);
        let background = theme.group_box.opacity(InterfaceConfig::get(cx).bg_opacity() * 0.4);

        let name = self.name.read(cx).value();
        let renamed = !name.trim().is_empty() && name.trim() != self.instance.name;
        let basic = v_flex()
            .gap_4()
            .size_full()
            .overflow_y_scrollbar()
            .child(crate::labelled(
                t::instance::instance_name(),
                h_flex().gap_2().child(Input::new(&self.name)).when(renamed, |row| {
                    row.child(
                        Button::new("setname")
                            .label(t::common::update())
                            .on_click(cx.listener(|page, _, window, cx| page.rename(window, cx))),
                    )
                }),
            ))
            .children(self.version.as_ref().map(|version| {
                crate::labelled(t::instance::version(), Select::new(version).w_full().disabled(running))
            }))
            .when(cfg!(target_os = "linux") && self.runtime.is_some(), |basic| {
                basic.child(crate::labelled(
                    t::instance::security::label(),
                    v_flex()
                        .gap_1()
                        .child(
                            Checkbox::new("sandbox")
                                .label(t::instance::security::sandbox())
                                .checked(self.sandbox)
                                .disabled(!self.sandbox && !self.sandbox_available)
                                .tooltip(if self.sandbox_available {
                                    t::horizon::play_sandbox_hint()
                                } else if command::linux_sandbox_available() {
                                    t::horizon::play_shared()
                                } else {
                                    t::horizon::play_unavailable()
                                })
                                .on_click(cx.listener(|page, value, window, cx| {
                                    page.sandbox = *value;
                                    page.save_soon(window, cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Checkbox::new("sandbox-network")
                                .label(t::instance::security::sandbox_network())
                                .disabled(!self.sandbox)
                                .tooltip(t::instance::security::sandbox_network::tooltip())
                                .checked(!self.no_network)
                                .on_click(cx.listener(|page, value: &bool, window, cx| {
                                    page.no_network = !*value;
                                    page.save_soon(window, cx);
                                    cx.notify();
                                })),
                        ),
                ))
            });

        let runtime = v_flex().gap_4().size_full().overflow_y_scrollbar().child(match &self.runtime {
            Some(runtime) => runtime.clone().into_any_element(),
            None => Spinner::new().color(muted).into_any_element(),
        });
        let runtime = runtime.children(self.render_hooks(cx));

        let home = self.instance.home.clone();
        let item = Item::Instance(self.instance.clone());
        let data = self.data.clone();
        let actions = v_flex()
            .gap_4()
            .size_full()
            .overflow_y_scrollbar()
            .child(crate::labelled(
                t::horizon::folder(),
                self.folder
                    .button("open-folder")
                    .on_click(move |_, window, cx| crate::open_folder(&home, window, cx)),
            ))
            .child(
                Button::new("shortcut")
                    .label(t::instance::create_shortcut())
                    .icon(PandoraIcon::ExternalLink)
                    .overflow_x_hidden()
                    .success()
                    .on_click(cx.listener(|page, _, _, cx| list::create_shortcut(&page.instance, &page.data, cx))),
            )
            .child(
                Button::new("duplicate")
                    .label(t::instance::duplicate::action())
                    .icon(PandoraIcon::Copy)
                    .overflow_x_hidden()
                    .disabled(running)
                    .on_click(
                        cx.listener(|page, _, window, cx| list::duplicate(&page.instance, &page.data, window, cx)),
                    ),
            )
            .child(
                Button::new("export")
                    .label(t::instance::export::action())
                    .icon(PandoraIcon::Archive)
                    .overflow_x_hidden()
                    .on_click(cx.listener(|page, _, window, cx| {
                        let (home, name) = (page.instance.home.clone(), page.instance.name.clone().into());
                        open_export_horizon(home, name, page.data.backend_handle.clone(), window, cx);
                    })),
            )
            .when(self.instance.can_delete(), |actions| {
                actions.child(
                    Button::new("delete")
                        .label(t::instance::delete())
                        .icon(PandoraIcon::Trash2)
                        .overflow_x_hidden()
                        .danger()
                        .disabled(running)
                        .on_click(move |_, window, cx| open_remove_dialog(&item, &data, window, cx)),
                )
            });

        let header = h_flex().gap_3().mb_1().ml_1().child(div().text_lg().child(t::settings::title()));
        v_flex().p_4().size_full().child(header).child(
            div().size_full().border_1().rounded(radius).border_color(border).bg(background).child(
                HorizontalSections::new()
                    .size_full()
                    .p_4()
                    .gap_8()
                    .child(basic)
                    .child(runtime)
                    .child(actions),
            ),
        )
    }
}
