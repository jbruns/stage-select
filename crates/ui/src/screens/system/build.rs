//! The Build stage: the library folders built from the source set as a managed list, and the open folder beneath it,
//! named by the URL's `folder`, with its plan, builds, drift and everything else of it. New library folders are made
//! here, in a drawer the URL's `new` opens.

use std::cmp::Ordering;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use leptos_router::hooks::use_query_map;
use stage_select_api::build::{LibraryFolder, PlanChoices};

use super::{NextAction, SystemContext};
use crate::api;
use crate::app::Loading;
use crate::events::use_live;
use crate::library_model::location;
use crate::model::when;
use crate::parts::icon::Glyph;
use crate::parts::legend::{Legend, present};
use crate::parts::list::{
    Clip, Column, List, ListRow, RowAction, Selected, ToolAction, Width, last_good_rows,
};
use crate::parts::message::{Message, MessageKind, Problem};
use crate::parts::outcome::{Reports, ShowReports};
use crate::parts::overlay::Drawer;
use crate::parts::status::{LibraryStatus, Status, StatusIcon};
use crate::parts::url_state::use_query_edit;
use crate::screens::library_folders::{
    LibraryFolderForm, OpenFolder, check, live_jobs, provide_now, use_planner,
};
use crate::screens::library_plan::provide_staging;
use crate::system_model::build::{
    FOLDER, FOLDERS_SCOPE, NEW, OF_THE_OPEN_FOLDER, Open, SELECTION, empty_line, folder_link,
    folder_rows, open_folder, plan_started,
};

#[component]
pub fn Pane(cx: SystemContext) -> impl IntoView {
    // The folders' ages tick while the stage is open, and your choices on their plans are kept until you plan again.
    provide_now();
    let refresh = RwSignal::new(0u64);
    provide_staging(refresh, cx.name());
    view! { <Folders cx refresh /> }
}

#[derive(Clone, PartialEq)]
struct FolderRow {
    folder: LibraryFolder,
    status: LibraryStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderCol {
    Status,
    Folder,
    Profile,
    Files,
    Built,
}

impl ListRow for FolderRow {
    type Col = FolderCol;
    const COLUMNS: &'static [FolderCol] = &[
        FolderCol::Status,
        FolderCol::Folder,
        FolderCol::Profile,
        FolderCol::Files,
        FolderCol::Built,
    ];

    fn column(col: FolderCol) -> Column {
        match col {
            FolderCol::Status => Column::new("status", "Status", Width::Fixed(4.0))
                .sortable()
                .hint("Where the folder stands"),
            FolderCol::Folder => Column::new(
                "folder",
                "Library folder",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
            FolderCol::Profile => Column::new(
                "profile",
                "Selection profile",
                Width::Flex { min: 8.0, share: 1 },
            )
            .sortable(),
            FolderCol::Files => Column::new("files", "Files", Width::Fixed(5.0))
                .sortable()
                .numeric(),
            FolderCol::Built => Column::new("built", "Built", Width::Fixed(11.0)).sortable(),
        }
    }

    /// Its ID: the same folder after a reload, wherever the list's order puts it.
    fn key(&self) -> String {
        self.folder.id.to_string()
    }

    fn title(&self) -> String {
        location(&self.folder)
    }

    fn search(&self) -> String {
        format!(
            "{} {} {}",
            self.title(),
            self.folder.profile,
            self.status.look().label
        )
    }

    fn cell(&self, col: FolderCol) -> AnyView {
        match col {
            FolderCol::Status => {
                view! { <StatusIcon status=self.status tab_stop=false /> }.into_any()
            }
            FolderCol::Folder => view! { <Clip text=self.title() /> }.into_any(),
            FolderCol::Profile => view! { <Clip text=self.folder.profile.clone() /> }.into_any(),
            FolderCol::Files => self.folder.files.to_string().into_any(),
            FolderCol::Built => built(&self.folder).into_any(),
        }
    }

    fn compare(&self, other: &Self, col: FolderCol) -> Ordering {
        match col {
            FolderCol::Status => self.status.rank().cmp(&other.status.rank()),
            FolderCol::Folder => self.title().cmp(&other.title()),
            FolderCol::Profile => self.folder.profile.cmp(&other.folder.profile),
            FolderCol::Files => self.folder.files.cmp(&other.folder.files),
            FolderCol::Built => built_at(&self.folder).cmp(&built_at(&other.folder)),
        }
    }
}

fn built_at(folder: &LibraryFolder) -> Option<String> {
    folder.build.as_ref().map(|b| {
        b.finished_at
            .clone()
            .unwrap_or_else(|| b.started_at.clone())
    })
}

fn built(folder: &LibraryFolder) -> String {
    built_at(folder).map_or("Never".to_string(), |at| when(&at))
}

/// The system's library folders, the open one beneath them, and the drawer that makes another.
#[component]
fn Folders(cx: SystemContext, refresh: RwSignal<u64>) -> impl IntoView {
    let live = use_live();
    let writes = api::writes();
    let planner = use_planner();
    let query = use_query_map();
    let edit = use_query_edit();
    let name = StoredValue::new(cx.name());
    let folders = LocalResource::new(move || {
        live.settled.track();
        writes.track();
        planner.track();
        refresh.track();
        api::get::<Vec<LibraryFolder>>("/libraries")
    });
    let jobs = Memo::new(move |_| live_jobs(live));
    // A failed refresh keeps the rows last shown; the problem shows above them.
    let rows = last_good_rows(move || {
        let jobs = jobs.get();
        folders.get().map(|loaded| {
            loaded.map(|folders| {
                folder_rows(&folders, &name.get_value(), &jobs)
                    .into_iter()
                    .map(|(status, folder)| FolderRow { folder, status })
                    .collect::<Vec<_>>()
            })
        })
    });
    let loaded = move || folders.get().is_some_and(|f| f.is_ok());
    let open = Memo::new(move |_| {
        let ids: Vec<i64> = rows.with(|r| r.iter().map(|r| r.folder.id).collect());
        open_folder(&ids, query.with(|q| q.get(FOLDER)).as_deref())
    });
    // With none named, the first folder opens, and the URL names it, so the list marks it and a reload keeps it.
    Effect::new(move || {
        if let Open::First(id) = open.get()
            && loaded()
        {
            edit.run(vec![(FOLDER, Some(id.to_string()))]);
        }
    });
    let shown = Memo::new(move |_| match open.get() {
        Open::Shown(id) => Some(id),
        _ => None,
    });

    // Making a folder: the drawer follows the URL's `new`, and closing it drops `new` and the selection it was for.
    let creating = RwSignal::new(query.with_untracked(|q| q.get(NEW).is_some()));
    Effect::new(move || {
        let asked = query.with(|q| q.get(NEW).is_some());
        if asked != creating.get_untracked() {
            creating.set(asked);
        }
    });
    Effect::watch(
        move || creating.get(),
        move |now, before, _| {
            if !*now && before == Some(&true) && query.with_untracked(|q| q.get(NEW).is_some()) {
                edit.run(vec![(NEW, None), (SELECTION, None)]);
            }
        },
        false,
    );
    let from_selection =
        Memo::new(move |_| query.with(|q| q.get(SELECTION).and_then(|s| s.parse::<i64>().ok())));

    let said = Reports::new();
    let actions = vec![ToolAction::checked(
        Glyph::FileCheck,
        "Check",
        move |chosen: Selected<FolderRow>| {
            said.clear();
            for row in chosen.rows {
                check(row.folder.id, location(&row.folder), said);
            }
        },
    )];
    let row_actions = Callback::new(move |row: FolderRow| {
        let (id, what) = (row.folder.id, location(&row.folder));
        let mut shown = plan_started();
        shown.push((FOLDER, Some(id.to_string())));
        vec![
            RowAction::run(Glyph::ClipboardList, "Plan build", move || {
                planner.start(id, None, PlanChoices::default());
                edit.run(shown.clone());
            }),
            RowAction::run(Glyph::FileCheck, "Check", move || {
                said.clear();
                check(id, what.clone(), said)
            }),
        ]
    });
    let new_folder = move |_| edit.run(vec![(NEW, Some("1".to_string()))]);

    view! {
        <div class="pane-head">
            <h2>"Library folders"</h2>
            <div class="actions">
                <button type="button" on:click=new_folder>"New library folder"</button>
            </div>
        </div>
        {move || match folders.get() {
            None => view! { <Loading what="its library folders" /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(_)) if rows.with(|r| r.is_empty()) => view! {
                <NextAction line=cx.facts.with(|f| f.as_ref().map(empty_line)).unwrap_or_default().to_string()>
                    <button type="button" class="primary" on:click=new_folder>"New library folder"</button>
                </NextAction>
            }
            .into_any(),
            Some(Ok(_)) => ().into_any(),
        }}
        <ShowReports reports=said />
        <Show when=move || rows.with(|r| !r.is_empty())>
            <List
                id="build-folders"
                label="Library folders"
                rows
                empty="No library folder is built from this system yet."
                placeholder="Filter by folder, profile or status"
                scope=FOLDERS_SCOPE
                opens=FOLDER
                belongs=OF_THE_OPEN_FOLDER
                checks="library folders"
                actions=actions.clone()
                row_actions
                quick=2
                legend=move || {
                    let statuses = Signal::derive(move || present(rows.get().iter().map(|r| r.status)));
                    view! { <Legend statuses list="build-folders" /> }
                }
                detail=Callback::new(|_: FolderRow| ().into_any())
            />
        </Show>
        {move || match open.get() {
            Open::Unknown(asked) => Some(view! {
                <Message kind=MessageKind::NOTICE>
                    <p>
                        {format!("Library folder {asked} isn't built from this system. ")}
                        {asked.parse::<i64>().ok().map(|id| view! {
                            <A href=folder_link(id)>"Open it in its own system"</A>
                        })}
                    </p>
                </Message>
            }),
            _ => None,
        }}
        // Mounted again only when another folder opens: a reload of the list keeps it, and what it holds.
        {move || shown.get().map(|id| view! { <OpenFolder id set=name.get_value() refresh /> })}
        <Drawer open=creating title="New library folder">
            {move || creating.get().then(|| view! {
                <LibraryFolderForm source_set=Some(name.get_value()) selection=from_selection.get_untracked() />
            })}
        </Drawer>
    }
}
