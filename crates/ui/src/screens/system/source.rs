//! The Source stage: the Source Set itself. Where it is, its DAT, its Evidence and when it was registered; its kept
//! files, a count and a link into Activity's list filtered to this set, and its DAT's additions, a count and a link to
//! the Ingest page's Additions lens filtered to its DAT; what its latest audit read it against; its permissions and
//! its history. Its settings are in the column beside the stage. An unusable folder shows what is wrong and how to
//! recover first.

use std::cmp::Ordering;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::NavigateOptions;
use leptos_router::components::{A, Redirect};
use leptos_router::hooks::use_query_map;
use stage_select_api::additions::AdditionsSet;
use stage_select_api::build::{BuildSummary, LibraryFolder};
use stage_select_api::dat::shown_version;
use stage_select_api::ingest::IngestPlan;
use stage_select_api::repair::{RepairPlan, SourceKeptFile};
use stage_select_api::{AuditSummary, FollowedRevision, StatWalk};

use super::SystemContext;
use crate::api;
use crate::app::Loading;
use crate::build_model::build_state_label;
use crate::events::use_live;
use crate::ingest_model;
use crate::kept_model::KeptPlace;
use crate::model::{audit_evidence_label, when};
use crate::parts::help::Help;
use crate::parts::icon::Glyph;
use crate::parts::list::{Column, List, ListRow, RowAction, Width, last_good_rows};
use crate::parts::message::{Live, Message, MessageKind, Problem};
use crate::parts::status::{StaleCause, Status, StatusIcon};
use crate::screens::kept::KeptFiles;
use crate::screens::permissions::{PermissionsTab, Place};
use crate::source_set_model::{self as model, Happened, Moment};
use crate::system_model::{
    HISTORY_SCOPE, PERMISSIONS_SCOPE, Stage, VIEW, VIEW_ADDITIONS, VIEW_KEPT, count, stage_href,
};

#[component]
pub fn Pane(cx: SystemContext) -> impl IntoView {
    let query = use_query_map();
    let view = Memo::new(move |_| query.read().get(VIEW));
    move || match view.get().as_deref() {
        Some(VIEW_KEPT) => view! { <Kept cx /> }.into_any(),
        Some(VIEW_ADDITIONS) => view! { <OldAdditionsView cx /> }.into_any(),
        _ => view! { <Main cx /> }.into_any(),
    }
}

/// The link back from a second view to the Source stage itself.
fn back(cx: SystemContext) -> impl IntoView {
    view! {
        <p class="crumb-back">
            <A href=stage_href(&cx.name(), Stage::Source)>"Back to the source set"</A>
        </p>
    }
}

#[component]
fn Kept(cx: SystemContext) -> impl IntoView {
    view! {
        {back(cx)}
        <h2>"Kept files"</h2>
        <KeptFiles place=KeptPlace::SourceSet(cx.name()) />
    }
}

/// The additions set of the source set's DAT, if any.
async fn additions_set(system: String) -> Result<Option<AdditionsSet>, String> {
    // Every additions set, rather than the one of the DAT: a DAT without additions has none, which isn't a problem.
    let sets = api::get::<Vec<AdditionsSet>>("/additions-sets").await?;
    Ok(sets.into_iter().find(|s| s.system == system))
}

/// An old link to the Source stage's additions view: the Ingest page's Additions lens, filtered to its DAT, holds them
/// now.
#[component]
fn OldAdditionsView(cx: SystemContext) -> impl IntoView {
    move || {
        let dat = cx
            .facts
            .with(|f| f.as_ref().map(|f| f.summary.set.dat.clone()));
        match dat {
            None => view! { <Loading what="its additions" /> }.into_any(),
            Some(dat) => view! {
                <Redirect
                    path=ingest_model::additions_href(Some(&dat))
                    options=NavigateOptions { replace: true, ..Default::default() }
                />
            }
            .into_any(),
        }
    }
}

#[component]
fn Main(cx: SystemContext) -> impl IntoView {
    let live = use_live();
    let name = StoredValue::new(cx.name());
    // Its DAT, so a change of DAT reads the additions of the new one.
    let dat = Memo::new(move |_| {
        cx.facts
            .with(|f| f.as_ref().map(|f| f.summary.set.dat.clone()))
    });
    // How many kept files and additions, each read as the stage opens, again as jobs settle, and as its DAT changes.
    let counts = LocalResource::new(move || {
        live.settled.track();
        cx.refresh.track();
        let name = name.get_value();
        let system = dat.get();
        async move {
            let kept: Vec<SourceKeptFile> =
                api::get(&model::api_path(&name, Some("kept-files"))).await?;
            let additions = match system {
                Some(system) => additions_set(system)
                    .await?
                    .map_or(0, |s| s.additions.len()),
                None => 0,
            };
            Ok::<_, String>((kept.len(), additions))
        }
    });
    let shown = Memo::new(move |_| {
        cx.facts.with(|f| {
            f.as_ref().map(|f| {
                (
                    f.summary.set.clone(),
                    f.summary.latest.clone(),
                    model::folder_problem_line(&f.summary),
                )
            })
        })
    });
    let facts = move || {
        let (set, latest, _) = shown.get()?;
        Some(view! {
            <dl class="facts source-facts">
                <dt>"Root and path"</dt>
                <dd><code class="path">{format!("{}: {}", set.root, set.path)}</code></dd>
                <dt>"DAT"</dt>
                <dd>{set.dat.clone()}</dd>
                <dt>"Evidence"</dt>
                <dd>{evidence(latest.as_ref())}</dd>
                <dt>"Registered"</dt>
                <dd>{when(&set.added_at)}</dd>
                {latest.clone().map(|a| view! {
                    <dt>"Against"</dt>
                    <dd>
                        <crate::screens::dats::RevisionName
                            sha256=a.dat_revision_sha256.clone()
                            version=a.dat_revision_version.clone()
                        />
                    </dd>
                    {crate::model::warning_counts(&a).map(|said| view! {
                        <dt>"Warnings"</dt>
                        <dd>{said}</dd>
                    })}
                })}
                <dt>"Last verified against"</dt>
                <dd>
                    {set.last_verified_against.clone().map_or("Never".to_string(), |last| {
                        format!("{} ({})", shown_version(&last.version), when(&last.finished_at))
                    })}
                </dd>
                <dt>"Kept files"</dt>
                <dd>
                    {move || match counts.get() {
                        None => "…".into_any(),
                        Some(Err(message)) => view! { <Problem message /> }.into_any(),
                        // Listed, deleted and restored in Activity's kept files, filtered to this source set.
                        Some(Ok((kept, _))) => {
                            let href = KeptPlace::SourceSet(name.get_value()).kept_href();
                            view! { <A href=href>{count(kept, "kept file", "kept files")}</A> }.into_any()
                        }
                    }}
                </dd>
                <dt>"Additions"</dt>
                <dd>
                    {move || match counts.get() {
                        None => "…".into_any(),
                        Some(Err(_)) => "Unknown".into_any(),
                        Some(Ok((_, additions))) => view! {
                            <A href=ingest_model::additions_href(Some(&set.dat))>
                                {count(additions, "addition", "additions")}
                            </A>
                        }
                        .into_any(),
                    }}
                </dd>
            </dl>
        })
    };
    view! {
        <h2 class="visually-hidden">"Source set"</h2>
        {move || shown.get().and_then(|(_, _, problem)| problem).map(|line| view! { <Unusable cx line /> })}
        {facts}
        <h2 class="stage-sub">"Permissions"</h2>
        <PermissionsTab place=Place::SourceSet(name.get_value()) scope=PERMISSIONS_SCOPE />
        <h2 class="stage-sub">"History"</h2>
        <History name=name.get_value() />
    }
}

/// What the latest audit's entries rest on.
fn evidence(latest: Option<&AuditSummary>) -> String {
    match latest {
        None => "Nothing read yet".to_string(),
        Some(a) => format!(
            "{}. {}.",
            audit_evidence_label(a.evidence),
            model::evidence_coverage(a)
        ),
    }
}

/// Why the folder can't be used, and how to recover: fix the folder or its root, then audit again.
#[component]
fn Unusable(cx: SystemContext, line: String) -> impl IntoView {
    view! {
        <Message kind=MessageKind::PROBLEM live=Live::Off>
            <p>{line}</p>
            <p>
                "Nothing was changed. Put the folder back where its root says, or check the root's path, then audit \
                 again."
            </p>
            <div class="actions">
                <button type="button" class="primary" on:click=move |_| cx.audit()>
                    "Audit again"
                </button>
                <A href="/settings/roots">"Check its root under Settings"</A>
            </div>
        </Message>
    }
}

#[derive(Clone, PartialEq)]
struct MomentRow {
    moment: Moment,
    set: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MomentCol {
    When,
    What,
}

impl MomentRow {
    fn what(&self) -> String {
        match &self.moment.what {
            Happened::Audit { id, .. } => format!("Audit #{id}"),
            Happened::Repair { id, .. } => format!("Repair #{id}"),
            Happened::Ingest { repair, .. } => format!("Ingest by repair #{repair}"),
            Happened::Ingested { id, .. } => format!("Ingest plan #{id}"),
            Happened::Build { id, .. } => format!("Build #{id}"),
            Happened::FilesChanged { .. } => StaleCause::FilesChanged.look().label.to_string(),
            Happened::NewerRevision { .. } => StaleCause::NewerRevision.look().label.to_string(),
        }
    }

    /// The icon of a moment that made the source set stale.
    fn cause(&self) -> Option<StaleCause> {
        match &self.moment.what {
            Happened::FilesChanged { .. } => Some(StaleCause::FilesChanged),
            Happened::NewerRevision { .. } => Some(StaleCause::NewerRevision),
            _ => None,
        }
    }

    fn detail(&self) -> String {
        match &self.moment.what {
            Happened::Audit {
                revision,
                needs_review,
                pruned,
                ..
            } => format!(
                "Against {}; {needs_review} {} review{}",
                shown_version(revision),
                if *needs_review == 1 {
                    "entry needs"
                } else {
                    "entries need"
                },
                if *pruned { "; pruned" } else { "" }
            ),
            Happened::Repair {
                changes,
                approved,
                finished,
                ..
            } => format!(
                "{changes} {}; {}",
                if *changes == 1 { "change" } else { "changes" },
                match (approved, finished) {
                    (_, true) => "finished",
                    (true, false) => "approved",
                    (false, false) => "proposed",
                }
            ),
            Happened::Ingest { games, .. } => format!(
                "Filled {games} {} from ingest folders",
                if *games == 1 { "file" } else { "files" }
            ),
            Happened::Ingested {
                root,
                addition,
                items,
                finished,
                ..
            } => format!(
                "{} {items} {} from {root}{}",
                if *addition { "Added" } else { "Imported" },
                match (addition, *items == 1) {
                    (true, true) => "addition",
                    (true, false) => "additions",
                    (false, true) => "DAT",
                    (false, false) => "DATs",
                },
                if *finished { "" } else { "; still running" }
            ),
            Happened::Build { path, state, .. } => {
                format!("{} into {path}", build_state_label(*state))
            }
            Happened::FilesChanged {
                audit,
                changed,
                added,
                removed,
                ..
            } => format!(
                "{} since audit #{audit}",
                model::change_counts(*changed, *added, *removed)
            ),
            Happened::NewerRevision { version, .. } => {
                format!(
                    "Revision {} of its DAT made it stale",
                    shown_version(version)
                )
            }
        }
    }

    fn link(&self) -> String {
        match &self.moment.what {
            Happened::Audit { id, .. } => format!("/audits/{id}"),
            Happened::Repair { id, .. } | Happened::Ingest { repair: id, .. } => {
                format!("{}?plan={id}", stage_href(&self.set, Stage::Repair))
            }
            Happened::Ingested { id, root, .. } => ingest_model::plan_href(root, *id),
            Happened::Build { id, .. } => format!("/builds/{id}"),
            Happened::FilesChanged { audit, .. } => format!("/audits/{audit}"),
            Happened::NewerRevision { sha256, .. } => crate::dats_model::revision_href(sha256),
        }
    }
}

impl ListRow for MomentRow {
    type Col = MomentCol;
    const COLUMNS: &'static [MomentCol] = &[MomentCol::When, MomentCol::What];

    fn column(col: MomentCol) -> Column {
        match col {
            MomentCol::When => Column::new("when", "When", Width::Fixed(15.0)).sortable(),
            MomentCol::What => Column::new(
                "what",
                "What",
                Width::Flex {
                    min: 13.0,
                    share: 1,
                },
            )
            .sortable(),
        }
    }

    fn key(&self) -> String {
        self.moment.key()
    }

    fn title(&self) -> String {
        self.what()
    }

    fn search(&self) -> String {
        let recorded = self.moment.recorded_version().unwrap_or_default();
        format!("{} {} {recorded}", self.what(), self.detail())
    }

    fn href(&self) -> Option<String> {
        Some(self.link())
    }

    fn cell(&self, col: MomentCol) -> AnyView {
        match col {
            MomentCol::When => when(&self.moment.at).into_any(),
            MomentCol::What => match self.cause() {
                Some(cause) => view! {
                    <StatusIcon status=cause tab_stop=false />
                    " "
                    {self.what()}
                }
                .into_any(),
                None => self.what().into_any(),
            },
        }
    }

    fn compare(&self, other: &Self, col: MomentCol) -> Ordering {
        match col {
            MomentCol::When => self.moment.at.cmp(&other.moment.at),
            MomentCol::What => self.what().cmp(&other.what()),
        }
    }
}

async fn history(name: String) -> Result<Vec<Moment>, String> {
    let at = |what: &str| model::api_path(&name, Some(what));
    let audits: Vec<AuditSummary> = api::get(&at("history")).await?;
    let repairs: Vec<RepairPlan> = api::get(&at("repairs")).await?;
    let ingests: Vec<IngestPlan> = api::get(&at("ingests")).await?;
    let walks: Vec<StatWalk> = api::get(&at("stat-walks")).await?;
    let followed: Vec<FollowedRevision> = api::get(&at("followed-revisions")).await?;
    let folders: Vec<LibraryFolder> = api::get("/libraries").await?;
    let mut builds = Vec::new();
    for f in folders.into_iter().filter(|f| f.source_set == name) {
        let path = format!("{}: {}", f.root, f.path);
        let made: Vec<BuildSummary> = api::get(&format!("/libraries/{}/builds", f.id)).await?;
        builds.extend(made.into_iter().map(|b| (path.clone(), b)));
    }
    Ok(model::timeline(
        &audits, &repairs, &ingests, &builds, &walks, &followed,
    ))
}

/// One timeline of the source set's audits, repairs, ingests, builds and what made it stale, newest first.
#[component]
fn History(name: String) -> impl IntoView {
    let live = use_live();
    let name = StoredValue::new(name);
    let moments = LocalResource::new(move || {
        live.settled.track();
        history(name.get_value())
    });
    // A failed refresh keeps the rows last shown; the problem shows above them.
    let rows = last_good_rows(move || {
        moments.get().map(|loaded| {
            loaded.map(|moments| {
                moments
                    .into_iter()
                    .map(|moment| MomentRow {
                        moment,
                        set: name.get_value(),
                    })
                    .collect::<Vec<_>>()
            })
        })
    });
    view! {
        <Help summary="Newest first. Open one to see what it did.">
            <p>"A past audit opens read-only; a pruned audit keeps only its counts."</p>
        </Help>
        {move || match moments.get() {
            None => view! { <Loading what="its history" /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(_)) => ().into_any(),
        }}
        <List
            id="set-history"
            scope=HISTORY_SCOPE
            label="History"
            rows
            empty="Nothing has happened to this source set yet."
            placeholder="Filter by audit, repair, ingest, build, change or detail"
            row_actions=Callback::new(|row: MomentRow| vec![RowAction::go(Glyph::Eye, "Open", row.link())])
            detail=Callback::new(|row: MomentRow| {
                view! { <p>{row.detail()}</p> }.into_any()
            })
        />
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_history_shows_a_mame_build_by_its_version_and_finds_it_by_the_build_as_recorded() {
        let row = |what| MomentRow {
            moment: Moment {
                at: "2026-01-01T00:00:00Z".into(),
                what,
            },
            set: "MAME".into(),
        };
        let audited = row(Happened::Audit {
            id: 1,
            revision: "0.289 (mame0289)".into(),
            needs_review: 0,
            pruned: false,
        });
        assert!(
            audited.detail().starts_with("Against 0.289;"),
            "{}",
            audited.detail()
        );
        assert!(
            audited.search().contains("0.289 (mame0289)"),
            "{}",
            audited.search()
        );
        let newer = row(Happened::NewerRevision {
            sha256: "s".into(),
            version: "0.290 (unknown)".into(),
        });
        assert_eq!(newer.detail(), "Revision 0.290 of its DAT made it stale");
        assert!(
            newer.search().contains("0.290 (unknown)"),
            "{}",
            newer.search()
        );
    }
}
