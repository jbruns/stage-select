//! The Build stage: the library folders built from the source set, with their status, and a way to make another.
//! Building stays on each library folder's page until #452.

use std::cmp::Ordering;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use stage_select_api::build::LibraryFolder;

use super::{NextAction, SystemContext};
use crate::api;
use crate::app::Loading;
use crate::events::use_live;
use crate::library_model::live_status;
use crate::model::when;
use crate::parts::icon::Glyph;
use crate::parts::legend::{Legend, present};
use crate::parts::list::{Column, List, ListRow, RowAction, Width, last_good_rows};
use crate::parts::message::Problem;
use crate::parts::status::{LibraryStatus, Status, StatusBadge, StatusIcon};
use crate::screens::library_folders::live_jobs;
use crate::screens::source_sets::new_library_href;

#[component]
pub fn Pane(cx: SystemContext) -> impl IntoView {
    let audited = Memo::new(move |_| cx.facts.with(|f| f.as_ref().is_some_and(|f| f.audited())));
    let auditing = Memo::new(move |_| {
        cx.facts
            .with(|f| f.as_ref().is_some_and(|f| f.auditing.is_some()))
    });
    move || {
        if audited.get() {
            view! { <Libraries name=cx.name() /> }.into_any()
        } else {
            view! {
                <NextAction line="A library folder is built from the games your latest audit found, so audit it \
                    first."
                    .to_string()>
                    <button type="button" class="primary" disabled=auditing on:click=move |_| cx.audit()>
                        "Audit"
                    </button>
                </NextAction>
            }
            .into_any()
        }
    }
}

#[derive(Clone, PartialEq)]
struct FolderRow {
    folder: LibraryFolder,
    status: LibraryStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderCol {
    Status,
    Path,
    Profile,
    Built,
}

impl ListRow for FolderRow {
    type Col = FolderCol;
    const COLUMNS: &'static [FolderCol] = &[
        FolderCol::Status,
        FolderCol::Path,
        FolderCol::Profile,
        FolderCol::Built,
    ];

    fn column(col: FolderCol) -> Column {
        match col {
            FolderCol::Status => Column::new("status", "Status", Width::Fixed(3.5)).sortable(),
            FolderCol::Path => Column::new(
                "path",
                "Library folder",
                Width::Flex {
                    min: 14.0,
                    share: 2,
                },
            )
            .sortable(),
            FolderCol::Profile => Column::new("profile", "Profile", Width::Fixed(10.0)).sortable(),
            FolderCol::Built => Column::new("built", "Built", Width::Fixed(11.0)).sortable(),
        }
    }

    fn key(&self) -> String {
        self.folder.id.to_string()
    }

    fn title(&self) -> String {
        format!("{}: {}", self.folder.root, self.folder.path)
    }

    fn search(&self) -> String {
        format!(
            "{} {} {}",
            self.title(),
            self.folder.profile,
            self.status.look().label
        )
    }

    fn href(&self) -> Option<String> {
        Some(format!("/libraries/{}", self.folder.id))
    }

    fn cell(&self, col: FolderCol) -> AnyView {
        match col {
            FolderCol::Status => {
                view! { <StatusIcon status=self.status tab_stop=false /> }.into_any()
            }
            FolderCol::Path => view! { <code class="path">{self.title()}</code> }.into_any(),
            FolderCol::Profile => self.folder.profile.clone().into_any(),
            FolderCol::Built => built(&self.folder).into_any(),
        }
    }

    fn compare(&self, other: &Self, col: FolderCol) -> Ordering {
        match col {
            FolderCol::Status => self.status.rank().cmp(&other.status.rank()),
            FolderCol::Path => self.title().cmp(&other.title()),
            FolderCol::Profile => self.folder.profile.cmp(&other.folder.profile),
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

/// The source set's library folders, with their status.
#[component]
fn Libraries(name: String) -> impl IntoView {
    let live = use_live();
    let name = StoredValue::new(name);
    let folders = LocalResource::new(move || {
        live.settled.track();
        async move { api::get::<Vec<LibraryFolder>>("/libraries").await }
    });
    let jobs = Memo::new(move |_| live_jobs(live));
    // A failed refresh keeps the rows last shown; the problem shows above them.
    let rows = last_good_rows(move || {
        let jobs = jobs.get();
        folders.get().map(|loaded| {
            loaded.map(|folders| {
                folders
                    .into_iter()
                    .filter(|f| f.source_set == name.get_value())
                    .map(|folder| FolderRow {
                        status: live_status(&folder, &jobs),
                        folder,
                    })
                    .collect::<Vec<_>>()
            })
        })
    });
    view! {
        {move || match folders.get() {
            None => view! { <Loading what="its library folders" /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(_)) if rows.with(|r| r.is_empty()) => view! {
                <NextAction line="No library folder is built from it yet. A library folder holds the games a \
                    selection keeps, ready for your player."
                    .to_string()>
                    <A href=new_library_href(&name.get_value()) attr:class="button primary">
                        "New library folder"
                    </A>
                </NextAction>
            }
            .into_any(),
            Some(Ok(_)) => ().into_any(),
        }}
        <Show when=move || rows.with(|r| !r.is_empty())>
        <List
            id="set-libraries"
            label="Library folders"
            rows
            empty="No library folder is built from this source set yet."
            placeholder="Filter by folder, profile or status"
            legend=move || {
                let statuses = Signal::derive(move || present(rows.get().iter().map(|r| r.status)));
                view! { <Legend statuses list="set-libraries" /> }
            }
            row_actions=Callback::new(|row: FolderRow| {
                vec![RowAction::go(Glyph::Library, "Open the library folder", format!("/libraries/{}", row.folder.id))]
            })
            detail=Callback::new(|row: FolderRow| {
                view! {
                    <dl class="facts">
                        <dt>"Status"</dt>
                        <dd><StatusBadge status=row.status /></dd>
                        <dt>"Profile"</dt>
                        <dd>{row.folder.profile.clone()}</dd>
                        <dt>"Built"</dt>
                        <dd>{built(&row.folder)}</dd>
                        <dt>"Files"</dt>
                        <dd>{row.folder.files}</dd>
                    </dl>
                }
                    .into_any()
            })
        />
        <p>
            <A href=new_library_href(&name.get_value())>"Make a new library folder from it"</A>
        </p>
        </Show>
    }
}
