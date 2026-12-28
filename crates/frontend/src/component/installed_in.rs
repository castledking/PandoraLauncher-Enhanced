//! Says which instances and servers have a mod or other content, and leads to it in each of them.

use std::{borrow::Cow, cell::Cell, collections::BTreeMap, rc::Rc, sync::Arc};

use bridge::{
    content_label::{global_content_keys, modpack_file_source},
    instance::{
        ContentFolder, ContentSummary, ContentType, InstanceContentSummary, InstanceID, ModpackFile, ModpackFilePath,
    },
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Sizable, Size,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
};
use schema::content::ContentSource;

use crate::{
    entity::instance::{InstanceAddedEvent, InstanceEntries, InstanceEntry, InstanceRemovedEvent},
    icon::PandoraIcon,
};

/// How many places the menu lists before it scrolls.
const MAX_UNSCROLLED: usize = 10;

/// An instance or server that has the content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledIn {
    pub instance: InstanceID,
    pub name: SharedString,
    pub is_server: bool,
    /// What sets it apart from the content elsewhere, such as its version.
    pub details: SharedString,
    pub folder: ContentFolder,
    /// The content itself, or the modpack that brings it.
    pub filename: Arc<str>,
}

impl InstalledIn {
    /// Goes to the content in this instance or server.
    fn open(&self, instances: &Entity<InstanceEntries>, window: &mut Window, cx: &mut App) {
        let filenames = [self.filename.clone()].into();
        if let Some((page, breadcrumb)) =
            crate::root::installed_content_page(instances, self.instance, self.folder, filenames, cx)
        {
            crate::root::open_page(page, &[breadcrumb], window, cx);
        }
    }
}

/// Content in an instance, on its own or in one of its modpacks.
pub struct Installed<'a> {
    /// What kind of content it is, which for a modpack's file is where the modpack puts it.
    pub folder: ContentFolder,
    pub source: ContentSource,
    /// None for a modpack's file that hasn't been downloaded yet.
    pub summary: Option<&'a ContentSummary>,
    pub filename: Cow<'a, str>,
    instance: &'a InstanceEntry,
    instance_name: &'a SharedString,
    item: &'a InstanceContentSummary,
    modpack_file: Option<&'a ModpackFile>,
    in_modpack: bool,
}

impl Installed<'_> {
    /// None for a modpack's file that was deleted from this instance.
    pub fn place(&self) -> Option<InstalledIn> {
        let item = self.item;
        let mut enabled = item.enabled;
        if let Some(file) = self.modpack_file {
            let children = &item.disabled_children;
            if children.deleted_filenames.contains(file.path.as_str()) {
                return None;
            }
            let id = self.summary.and_then(|summary| summary.id.as_deref());
            let name = self.summary.and_then(|summary| summary.name.as_deref());
            enabled &= children.is_enabled(file.default_disabled, id, name, file.path.as_str());
        }

        let modpack = self.in_modpack.then(|| item.content_summary.name.as_deref().unwrap_or(&item.filename));
        let version = self.summary.map_or("", |summary| &summary.version_str);
        Some(InstalledIn {
            instance: self.instance.id,
            name: self.instance_name.clone(),
            is_server: self.instance.configuration.server.is_some(),
            details: details(version, enabled, modpack).into(),
            folder: item.content_folder,
            filename: item.filename.clone(),
        })
    }

    /// The keys that the same content has in every instance. See [`global_content_keys`].
    pub fn keys(&self) -> Vec<Arc<str>> {
        global_content_keys(self.folder, &self.source, self.summary, &self.filename)
    }
}

/// What sets the content in one instance apart from the same content in the others.
fn details(version: &str, enabled: bool, modpack: Option<&str>) -> String {
    use t::instance::content::installed_in;

    let version = Some(version.trim()).filter(|version| !version.is_empty()).map(str::to_string);
    let modpack = modpack.map(installed_in::from_modpack);
    let disabled = (!enabled).then(|| installed_in::disabled().to_string());
    [version, modpack, disabled].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// Goes through the content of every instance and server, as far as it's loaded. Something that
/// shows it needs an [`ObservedContent`] for the rest to load.
pub fn for_each_content(instances: &Entity<InstanceEntries>, cx: &App, mut visit: impl FnMut(Installed)) {
    for entry in instances.read(cx).entries.values() {
        let instance = entry.read(cx);
        let instance_name = &instance.display_name();
        for (folder, content) in &instance.content {
            for item in content.read(cx).iter().flat_map(|content| content.iter()) {
                let summary = &*item.content_summary;
                let installed = |folder, source, summary, filename| Installed {
                    folder,
                    source,
                    summary,
                    filename,
                    instance,
                    instance_name,
                    item,
                    modpack_file: None,
                    in_modpack: true,
                };
                if let ContentType::CurseforgeModpack { unknown_files, .. } = &summary.extra {
                    for file in unknown_files.iter() {
                        let source = ContentSource::CurseforgeProject {
                            project_id: file.project_id,
                        };
                        let filename = t::instance::content::file_id(file.file_id).into();
                        visit(installed(ContentFolder::Mods, source, None, filename));
                    }
                }
                let Some(files) = summary.extra.modpack_files() else {
                    visit(Installed {
                        in_modpack: false,
                        ..installed(folder, item.content_source.clone(), Some(summary), (&*item.filename).into())
                    });
                    continue;
                };
                for file in files.iter() {
                    let Some(folder) = modpack_file_folder(&file.path) else {
                        continue;
                    };
                    let source = modpack_file_source(summary, file);
                    visit(Installed {
                        modpack_file: Some(file),
                        ..installed(folder, source, file.summary.as_deref(), file.path.as_str().into())
                    });
                }
            }
        }
    }
}

/// None for what isn't content, such as a config.
fn modpack_file_folder(path: &ModpackFilePath) -> Option<ContentFolder> {
    let ModpackFilePath::Path(path) = path else {
        return Some(ContentFolder::Mods);
    };
    match path.as_str().split('/').next().unwrap_or_default() {
        "mods" => Some(ContentFolder::Mods),
        "resourcepacks" => Some(ContentFolder::ResourcePacks),
        "shaderpacks" => Some(ContentFolder::Shaders),
        "plugins" => Some(ContentFolder::Plugins),
        "datapacks" => Some(ContentFolder::Datapacks),
        _ => None,
    }
}

/// Loads the content of every instance, and draws a view again when any of it changes.
#[derive(Default)]
pub struct ObservedContent {
    instances: BTreeMap<InstanceID, Vec<Subscription>>,
    added_or_removed: Option<[Subscription; 2]>,
    changed: Rc<Cell<bool>>,
}

impl ObservedContent {
    /// To be called whenever the view is drawn. Returns whether anything has changed since the last
    /// time, or whether this is the first.
    pub fn follow<V: 'static>(&mut self, instances: &Entity<InstanceEntries>, cx: &mut Context<V>) -> bool {
        let first = self.added_or_removed.is_none();
        if first {
            let (added, removed) = (self.changed.clone(), self.changed.clone());
            self.added_or_removed = Some([
                cx.subscribe(instances, move |_, _, _: &InstanceAddedEvent, cx| {
                    added.set(true);
                    cx.notify();
                }),
                cx.subscribe(instances, move |_, _, _: &InstanceRemovedEvent, cx| {
                    removed.set(true);
                    cx.notify();
                }),
            ]);
        }

        let entries = instances.read(cx).entries.clone();
        self.instances.retain(|id, _| entries.contains_key(id));
        for (id, entry) in entries {
            entry.read(cx).content_states.observe_all();
            if self.instances.contains_key(&id) {
                continue;
            }
            let contents = entry.read(cx).content.clone();
            let changed = self.changed.clone();
            let mut subscriptions = vec![cx.observe(&entry, move |_, _, cx| {
                changed.set(true);
                cx.notify();
            })];
            for content in contents.values() {
                let changed = self.changed.clone();
                subscriptions.push(cx.observe(content, move |_, _, cx| {
                    changed.set(true);
                    cx.notify();
                }));
            }
            self.instances.insert(id, subscriptions);
        }
        self.changed.take() || first
    }
}

/// Where a project from Modrinth or CurseForge is installed, for the project's own page.
#[derive(Default)]
pub struct ProjectPlaces {
    observed: ObservedContent,
    places: Rc<[InstalledIn]>,
}

impl ProjectPlaces {
    /// Says where the project is installed, or nothing if it isn't anywhere.
    pub fn render<V: 'static>(
        &mut self,
        project: &ContentSource,
        instances: &Entity<InstanceEntries>,
        cx: &mut Context<V>,
    ) -> Option<AnyElement> {
        if self.observed.follow(instances, cx) {
            self.places = project_places(project, instances, cx).into();
        }
        if self.places.is_empty() {
            return None;
        }
        Some(
            h_flex()
                .w_full()
                .gap_1()
                .text_sm()
                .child(PandoraIcon::HardDrive)
                .child(button("project-installed-in", self.places.clone(), instances.clone(), Size::Small, cx))
                .into_any_element(),
        )
    }
}

fn project_places(project: &ContentSource, instances: &Entity<InstanceEntries>, cx: &App) -> Vec<InstalledIn> {
    // The same mod may come from the other site elsewhere, or have been added by hand. Its own ID
    // tells, once the project is known to have it.
    let is_own_id = |key: &Arc<str>| key.split(':').nth(1) == Some("id");
    let mut ids = Vec::new();
    for_each_content(instances, cx, |installed| {
        if installed.source == *project {
            ids.extend(installed.keys().into_iter().filter(is_own_id));
        }
    });
    ids.sort_unstable();
    ids.dedup();

    let mut places = Vec::new();
    for_each_content(instances, cx, |installed| {
        if installed.source == *project || (!ids.is_empty() && installed.keys().iter().any(|key| ids.contains(key))) {
            places.extend(installed.place());
        }
    });
    sort_places(&mut places);
    places
}

/// By name, and each place only once.
pub fn sort_places(places: &mut Vec<InstalledIn>) {
    places.sort_by(|a, b| {
        lexical_sort::natural_lexical_cmp(&a.name, &b.name)
            .then_with(|| a.instance.cmp(&b.instance))
            .then_with(|| a.details.cmp(&b.details))
            .then_with(|| a.filename.cmp(&b.filename))
    });
    places.dedup();
}

/// The instances by name, with a count in place of the last ones when there are more than three.
fn summary(places: &[InstalledIn]) -> String {
    use t::instance::content::installed_in;

    let mut names = Vec::<(InstanceID, &str)>::new();
    for place in places {
        // It may be there more than once, on its own and in a modpack
        if !names.iter().any(|(instance, _)| *instance == place.instance) {
            names.push((place.instance, &place.name));
        }
    }
    match names.as_slice() {
        [] => installed_in::none().to_string(),
        [(_, only)] => installed_in::one(only),
        [(_, first), (_, second)] => installed_in::two(first, second),
        [(_, first), (_, second), (_, third)] => installed_in::three(first, second, third),
        [(_, first), (_, second), more @ ..] => installed_in::more(first, second, more.len()),
    }
}

/// Which instances have the content. Clicking it lists all of them, and each opens at the content.
pub fn button(
    id: impl Into<ElementId>,
    places: Rc<[InstalledIn]>,
    instances: Entity<InstanceEntries>,
    size: Size,
    cx: &App,
) -> AnyElement {
    let summary = summary(&places);
    if places.is_empty() {
        return div()
            .truncate()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(summary)
            .into_any_element();
    }

    // The button's own padding would move its text out of line with what's above it
    h_flex()
        .max_w_full()
        .min_w_0()
        .ml(if size == Size::XSmall { px(-4.0) } else { px(-8.0) })
        .child(
            Button::new(id)
                .with_size(size)
                .ghost()
                .max_w_full()
                .label(summary)
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    if places.len() > MAX_UNSCROLLED {
                        menu = menu.max_h(px(320.0)).scrollable(true);
                    }
                    for place in places.iter() {
                        let shown = place.clone();
                        let place = place.clone();
                        let instances = instances.clone();
                        menu = menu.item(
                            PopupMenuItem::element(move |_, cx| {
                                h_flex().gap_2().child(shown.name.clone()).child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(shown.details.clone()),
                                )
                            })
                            .icon(if place.is_server {
                                PandoraIcon::Server
                            } else {
                                PandoraIcon::Box
                            })
                            .on_click(move |_, window, cx| place.open(&instances, window, cx)),
                        );
                    }
                    menu
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use bridge::instance::{ContentFolder, InstanceID};

    use super::{InstalledIn, details, sort_places, summary};

    fn place(index: usize, name: &str) -> InstalledIn {
        InstalledIn {
            instance: InstanceID { index, generation: 0 },
            name: name.to_string().into(),
            is_server: false,
            details: "1.0".into(),
            folder: ContentFolder::Mods,
            filename: "mod.jar".into(),
        }
    }

    #[test]
    fn names_the_instances_and_counts_the_rest() {
        let places = [
            place(0, "Vanilla"),
            place(0, "Vanilla"),
            place(1, "Create"),
            place(2, "SMP"),
            place(3, "Hub"),
            place(4, "Test"),
        ];

        for (shown, expected) in [
            (0, "Not installed"),
            (1, "Installed in Vanilla"),
            (2, "Installed in Vanilla"),
            (3, "Installed in Vanilla and Create"),
            (4, "Installed in Vanilla, Create and SMP"),
            (5, "Installed in Vanilla, Create and 2 more"),
            (6, "Installed in Vanilla, Create and 3 more"),
        ] {
            assert_eq!(summary(&places[..shown]), expected);
        }
    }

    #[test]
    fn details_tell_the_same_content_apart() {
        assert_eq!(details("0.5.8 ", true, None), "0.5.8");
        assert_eq!(details("0.5.8", false, Some("My Pack")), "0.5.8 · from My Pack · disabled");
        assert_eq!(details("", true, None), "");
    }

    #[test]
    fn places_are_listed_once_and_in_order() {
        let mut places = vec![
            place(2, "World 10"),
            place(1, "World 9"),
            place(2, "World 10"),
            place(0, "World 9"),
        ];
        sort_places(&mut places);
        assert_eq!(
            places.iter().map(|place| (place.instance.index, &*place.name)).collect::<Vec<_>>(),
            [(0, "World 9"), (1, "World 9"), (2, "World 10")]
        );
    }

    #[test]
    fn instances_with_the_same_name_both_count() {
        assert_eq!(summary(&[place(0, "SMP"), place(1, "SMP")]), "Installed in SMP and SMP");
    }
}
