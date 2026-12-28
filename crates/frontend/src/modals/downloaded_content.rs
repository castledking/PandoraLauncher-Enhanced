//! The mods, packs and other content that was downloaded, which instances use each, and a way to
//! delete the ones that none do.

use std::{cmp::Reverse, ops::Range, rc::Rc, sync::Arc};

use bridge::{
    instance::{ContentSummary, ContentType},
    message::MessageToBackend,
    storage::{Download, format_size},
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable, Size, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    notification::Notification,
    scroll::ScrollableElement,
    spinner::Spinner,
    tab::{Tab, TabBar},
    v_flex,
};

use crate::{
    component::installed_in::{self, InstalledIn},
    entity::DataEntities,
    icon::PandoraIcon,
    png_render_cache,
};

const ROW_HEIGHT: Pixels = px(72.0);

/// Which downloads to show, by how many instances use them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    All,
    UsedOnce,
    Shared,
    Unused,
}

impl Shown {
    const ALL: [Self; 4] = [Self::All, Self::UsedOnce, Self::Shared, Self::Unused];

    fn title(self) -> &'static str {
        match self {
            Self::All => t::settings::resources::downloads_list::all(),
            Self::UsedOnce => t::settings::resources::unique(),
            Self::Shared => t::settings::resources::shared(),
            Self::Unused => t::settings::resources::unused(),
        }
    }

    fn includes(self, download: &Download) -> bool {
        match self {
            Self::All => true,
            Self::UsedOnce => download.used_by.len() == 1,
            Self::Shared => download.used_by.len() > 1,
            Self::Unused => download.used_by.is_empty(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SortBy {
    Size,
    Newest,
    Name,
}

impl SortBy {
    const ALL: [Self; 3] = [Self::Size, Self::Newest, Self::Name];

    fn title(self) -> &'static str {
        use t::settings::resources::downloads_list;
        match self {
            Self::Size => downloads_list::largest(),
            Self::Newest => downloads_list::newest(),
            Self::Name => downloads_list::name(),
        }
    }
}

/// A download with what its row says about it.
struct Row {
    download: Download,
    name: SharedString,
    /// What kind of content it is, its version, its size, when it was downloaded and who made it.
    details: SharedString,
    places: Rc<[InstalledIn]>,
    /// What a search looks through, in lowercase.
    search_text: String,
}

struct DownloadsList {
    data: DataEntities,
    shown: Shown,
    sort: SortBy,
    search: Entity<InputState>,
    /// None until the first look through the library is done.
    rows: Option<Rc<[Row]>>,
    /// The rows that are shown, in order.
    listed: Rc<[usize]>,
    /// Looking through the library or deleting from it. Only one of these runs at a time.
    task: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    on_deleted: Rc<dyn Fn(&mut App)>,
}

/// Lists the downloads. `on_deleted` runs whenever one of them was deleted.
pub fn open(
    data: DataEntities,
    shown: Shown,
    on_deleted: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let list = cx.new(|cx| {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(t::settings::resources::downloads_list::search()));
        cx.subscribe(&search, |this: &mut DownloadsList, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.update_listed(cx);
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
        })
        .detach();
        let mut list = DownloadsList {
            data,
            shown,
            sort: SortBy::Size,
            search,
            rows: None,
            listed: Rc::new([]),
            task: None,
            scroll: UniformListScrollHandle::new(),
            on_deleted: Rc::new(on_deleted),
        };
        list.load(cx);
        list
    });
    window.open_dialog(cx, move |dialog, window, _| {
        dialog
            .title(t::settings::resources::downloads_list::title())
            .width(px(760.0).min(window.viewport_size().width - px(32.0)))
            // Enter in the search isn't there to close the list
            .on_ok(|_, _, _| false)
            .child(list.clone())
    });
}

impl DownloadsList {
    fn load(&mut self, cx: &mut Context<Self>) {
        let (channel, downloads) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetDownloads { channel });
        self.task = Some(cx.spawn(async move |this, cx| {
            let downloads = downloads.await.unwrap_or_default();
            _ = this.update(cx, |this, cx| {
                this.task = None;
                let rows = downloads.iter().map(|download| this.row(download, cx)).collect::<Vec<_>>();
                this.rows = Some(rows.into());
                this.update_listed(cx);
            });
        }));
        cx.notify();
    }

    fn row(&self, download: &Download, cx: &App) -> Row {
        let instances = &self.data.instances.read(cx).entries;
        let mut places = download
            .used_by
            .iter()
            .filter_map(|used| {
                let details = if used.in_modpack {
                    t::instance::content::installed_in::from_modpack(&used.filename)
                } else {
                    used.filename.to_string()
                };
                let instance = instances.get(&used.instance)?.read(cx);
                Some(InstalledIn {
                    instance: instance.id,
                    name: instance.display_name(),
                    is_server: instance.configuration.server.is_some(),
                    details: details.into(),
                    folder: used.folder,
                    filename: used.filename.clone(),
                })
            })
            .collect::<Vec<_>>();
        installed_in::sort_places(&mut places);

        let summary = &download.summary;
        let name = display_name(download);
        let downloaded = chrono::DateTime::<chrono::Local>::from(download.downloaded);
        // Last what can be too long to fit
        let details = [
            kind(summary).to_string(),
            summary.version_str.trim().to_string(),
            format_size(download.size),
            downloaded.format("%Y-%m-%d").to_string(),
            summary.authors.trim().to_string(),
        ];
        let details = details.into_iter().filter(|detail| !detail.is_empty()).collect::<Vec<_>>();
        let details = details.join(" · ");

        let mut search_text = format!("{name}\n{details}\n{}", summary.id.as_deref().unwrap_or_default());
        for place in places.iter() {
            search_text.push('\n');
            search_text.push_str(&place.name);
        }
        Row {
            download: download.clone(),
            name,
            details: details.into(),
            places: places.into(),
            search_text: search_text.to_lowercase(),
        }
    }

    fn update_listed(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        self.listed = list_rows(self.rows.as_deref().unwrap_or_default(), self.shown, self.sort, &query).into();
        cx.notify();
    }

    fn delete(&mut self, hash: [u8; 20], window: &mut Window, cx: &mut Context<Self>) {
        let (channel, freed) = tokio::sync::oneshot::channel::<Result<u64, Arc<str>>>();
        self.data.backend_handle.send(MessageToBackend::DeleteDownload { hash, channel });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let freed = freed.await;
            _ = this.update_in(cx, |this, window, cx| {
                match freed {
                    // Nothing was deleted if an instance has started using it since the list was made
                    Ok(Ok(0)) | Err(_) => {},
                    Ok(Ok(bytes)) => {
                        window.push_notification(
                            Notification::success(t::settings::resources::freed(&format_size(bytes))),
                            cx,
                        );
                        (this.on_deleted.clone())(cx);
                    },
                    Ok(Err(error)) => window.push_notification(Notification::error(error.to_string()), cx),
                }
                this.load(cx);
            });
        }));
        cx.notify();
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.as_deref().and_then(|rows| rows.get(index)) else {
            return div().h(ROW_HEIGHT).into_any_element();
        };
        let hash = row.download.hash;
        let icon = match &row.download.summary.png_icon {
            Some(icon) => png_render_cache::render(icon.clone(), cx),
            None => png_render_cache::embedded_image("images/default_mod.png"),
        };
        h_flex()
            .id(("download", index))
            .h(ROW_HEIGHT)
            .w_full()
            .gap_3()
            .pr_4()
            .child(icon.size(px(48.0)).flex_none().rounded(cx.theme().radius))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(row.name.clone()))
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(row.details.clone()),
                    )
                    .child(installed_in::button(
                        ("download-used-by", index),
                        row.places.clone(),
                        self.data.instances.clone(),
                        Size::XSmall,
                        cx,
                    )),
            )
            .when(row.download.used_by.is_empty(), |this| {
                this.child(
                    Button::new(("delete-download", index))
                        .small()
                        .danger()
                        .icon(PandoraIcon::Trash2)
                        .tooltip(t::settings::resources::downloads_list::delete())
                        .disabled(self.task.is_some())
                        .on_click(cx.listener(move |this, _, window, cx| this.delete(hash, window, cx))),
                )
            })
            .into_any_element()
    }
}

/// What to call a download: files that don't say go by what they're called where they're installed,
/// and packs that aren't installed by how they describe themselves.
fn display_name(download: &Download) -> SharedString {
    if let Some(name) = download.summary.name.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
        return SharedString::from(name.to_string());
    }
    if let Some(filename) = &download.filename {
        return SharedString::from(filename.strip_suffix(".disabled").unwrap_or(filename).to_string());
    }
    let description = download.summary.rich_description.as_deref().map(|text| &*text.content);
    if let Some(line) = description.and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty())) {
        return SharedString::from(line.to_string());
    }
    let [a, b, c, d, ..] = download.hash;
    t::settings::resources::downloads_list::unnamed(&format!("{a:02x}{b:02x}{c:02x}{d:02x}")).into()
}

fn kind(summary: &ContentSummary) -> &'static str {
    use t::settings::resources::downloads_list;
    match summary.extra {
        ContentType::Unknown => "",
        ContentType::Fabric
        | ContentType::LegacyForge
        | ContentType::Forge
        | ContentType::NeoForge
        | ContentType::JavaModule => downloads_list::kind_mod(),
        ContentType::BukkitPlugin | ContentType::PaperPlugin => downloads_list::kind_plugin(),
        ContentType::ModrinthModpack { .. } | ContentType::CurseforgeModpack { .. } => downloads_list::kind_modpack(),
        ContentType::ResourcePack => downloads_list::kind_resourcepack(),
        ContentType::ShaderPack => downloads_list::kind_shader(),
        ContentType::Datapack => downloads_list::kind_datapack(),
    }
}

/// Which of `rows` to show, in order.
fn list_rows(rows: &[Row], shown: Shown, sort: SortBy, query: &str) -> Vec<usize> {
    let mut listed = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| shown.includes(&row.download) && row.search_text.contains(query))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    listed.sort_by(|a, b| {
        let (a, b) = (&rows[*a], &rows[*b]);
        let order = match sort {
            SortBy::Size => Reverse(a.download.size).cmp(&Reverse(b.download.size)),
            SortBy::Newest => Reverse(a.download.downloaded).cmp(&Reverse(b.download.downloaded)),
            SortBy::Name => std::cmp::Ordering::Equal,
        };
        // The library is read in no particular order, so this settles what's left as well
        order
            .then_with(|| lexical_sort::natural_lexical_cmp(&a.name, &b.name))
            .then_with(|| a.download.hash.cmp(&b.download.hash))
    });
    listed
}

impl Render for DownloadsList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use t::settings::resources::downloads_list;

        let Some(rows) = self.rows.clone() else {
            return h_flex()
                .gap_2()
                .py_8()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child(Spinner::new())
                .child(downloads_list::loading())
                .into_any_element();
        };

        let size = self.listed.iter().map(|index| rows[*index].download.size).sum::<u64>();
        let count = self.listed.len();
        let this = cx.entity();
        let sort = self.sort;
        let height = (window.viewport_size().height * 0.55).max(ROW_HEIGHT * 3.0);

        v_flex()
            .w_full()
            .pt_1()
            .gap_3()
            .child(
                TabBar::new("downloads-shown")
                    .segmented()
                    .small()
                    .selected_index(Shown::ALL.iter().position(|shown| *shown == self.shown).unwrap_or(0))
                    .children(Shown::ALL.map(|shown| Tab::new().label(shown.title())))
                    .on_click(cx.listener(|this, index: &usize, _, cx| {
                        this.shown = Shown::ALL[*index];
                        this.update_listed(cx);
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    })),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.search).prefix(Icon::new(PandoraIcon::Search))),
                    )
                    .child(
                        Button::new("sort-downloads")
                            .icon(PandoraIcon::SortDescending)
                            .label(sort.title())
                            .dropdown_caret(true)
                            .dropdown_menu(move |mut menu, _, _| {
                                for by in SortBy::ALL {
                                    let this = this.clone();
                                    menu = menu.item(PopupMenuItem::new(by.title()).checked(by == sort).on_click(
                                        move |_, _, cx| {
                                            this.update(cx, |this, cx| {
                                                this.sort = by;
                                                this.update_listed(cx);
                                                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                                            });
                                        },
                                    ));
                                }
                                menu
                            }),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(downloads_list::count(count, &format_size(size))),
            )
            .child(if count == 0 {
                h_flex()
                    .h(height)
                    .justify_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(downloads_list::empty())
                    .into_any_element()
            } else {
                let listed = self.listed.clone();
                div()
                    .relative()
                    .h(height)
                    .child(
                        uniform_list(
                            "downloads",
                            count,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                listed[range].iter().map(|index| this.render_row(*index, cx)).collect()
                            }),
                        )
                        .size_full()
                        .track_scroll(&self.scroll),
                    )
                    .vertical_scrollbar(&self.scroll)
                    .into_any_element()
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        rc::Rc,
        sync::Arc,
        time::{Duration, SystemTime},
    };

    use bridge::{
        instance::{ContentFolder, ContentSummary, InstanceID, UNKNOWN_CONTENT_SUMMARY},
        storage::{Download, DownloadUse},
    };
    use schema::text_component::FlatTextComponent;

    use super::{Row, Shown, SortBy, display_name, list_rows};

    fn download(name: Option<&str>, size: u64, day: u64, instances: usize) -> Download {
        Download {
            hash: [size as u8; 20],
            size,
            downloaded: SystemTime::UNIX_EPOCH + Duration::from_secs(day * 86400),
            summary: Arc::new(ContentSummary {
                name: name.map(Arc::from),
                ..(**UNKNOWN_CONTENT_SUMMARY).clone()
            }),
            source: Default::default(),
            filename: None,
            used_by: (0..instances)
                .map(|index| DownloadUse {
                    instance: InstanceID { index, generation: 0 },
                    folder: ContentFolder::Mods,
                    filename: "mod.jar".into(),
                    in_modpack: false,
                })
                .collect(),
        }
    }

    fn row(name: &str, size: u64, day: u64, instances: usize) -> Row {
        Row {
            download: download(Some(name), size, day, instances),
            name: name.to_string().into(),
            details: "".into(),
            places: Rc::new([]),
            search_text: name.to_lowercase(),
        }
    }

    #[test]
    fn downloads_are_sorted_by_who_uses_them_and_searched() {
        let rows = [
            row("Sodium", 20, 3, 2),
            row("Create", 90, 1, 1),
            row("Lithium", 10, 2, 0),
            row("Mod 10", 10, 1, 0),
            row("Mod 9", 10, 1, 0),
        ];
        let names = |shown, sort, query| {
            list_rows(&rows, shown, sort, query)
                .into_iter()
                .map(|index| rows[index].name.to_string())
                .collect::<Vec<_>>()
        };

        assert_eq!(names(Shown::All, SortBy::Size, ""), ["Create", "Sodium", "Lithium", "Mod 9", "Mod 10"]);
        assert_eq!(names(Shown::All, SortBy::Newest, ""), ["Sodium", "Lithium", "Create", "Mod 9", "Mod 10"]);
        assert_eq!(names(Shown::All, SortBy::Name, "ium"), ["Lithium", "Sodium"]);
        assert_eq!(names(Shown::UsedOnce, SortBy::Size, ""), ["Create"]);
        assert_eq!(names(Shown::Shared, SortBy::Size, ""), ["Sodium"]);
        assert_eq!(names(Shown::Unused, SortBy::Name, ""), ["Lithium", "Mod 9", "Mod 10"]);
    }

    #[test]
    fn files_without_a_name_go_by_their_filename() {
        assert_eq!(display_name(&download(Some("Sodium"), 1, 0, 0)), "Sodium");

        let mut nameless = download(None, 171, 0, 1);
        nameless.filename = Some("Better Leaves.zip.disabled".into());
        assert_eq!(display_name(&nameless), "Better Leaves.zip");

        nameless.filename = None;
        assert_eq!(display_name(&nameless), "Unnamed file abababab");

        nameless.summary = Arc::new(ContentSummary {
            rich_description: Some(Arc::new(FlatTextComponent {
                content: "\n Better Leaves 9.4\nBushier leaves".into(),
                runs: Default::default(),
            })),
            ..(**UNKNOWN_CONTENT_SUMMARY).clone()
        });
        assert_eq!(display_name(&nameless), "Better Leaves 9.4");
    }
}
