//! The Audit stage: the one games list that replaces the old Overview, Games and Entries tabs. Counts by game status
//! (and the Entries of no Game) and by finding filter it in place; each row is a Game, its Finding column the worst
//! Finding of its Entries and how many it has, and the open row lists each Entry. Above it, which audit the counts are
//! from, and after a failed audit what failed; the other facts of the old Overview follow the list.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::Arc;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use leptos_router::hooks::use_query_map;
use stage_select_api::build::LibraryFolder;
use stage_select_api::repair::LeftIncomplete;
use stage_select_api::{ExportGames, Finding, GameStatus, HeaderRule};

use super::{NextAction, SystemContext};
use crate::api;
use crate::app::Loading;
use crate::coverage_model::outside_line;
use crate::model::{AuditEntries, Derived, FINDING, STATE};
use crate::parts::icon::Glyph;
use crate::parts::legend::{LegendStrip, present_looks};
use crate::parts::list::{CellTip, Clip, Column, Keep, List, ListRow, ToolAction, Width};
use crate::parts::message::{Live, Message, MessageKind, Problem};
use crate::parts::meter::GamesMeter;
use crate::parts::plan::KindCounts;
use crate::parts::status::{FindingStatus, GameCount, GameFlag, Status, StatusCount, StatusIcon};
use crate::parts::url_state::use_query_edit;
use crate::placement_model::FlagsNow;
use crate::screens::audit::{
    EntryItem, GameItem, Loaded, entry_detail, flags_notice, flags_now, game_detail, load,
    placements_now,
};
use crate::screens::coverage::{ByRegion, UNAVAILABLE};
use crate::screens::repair::LeftIncompleteGames;
use crate::screens::source_sets::stale_lines;
use crate::source_set_model as set_model;
use crate::summary_model;
use crate::system_model::audit::{
    GameEntries, GamesFilter, attachment_name, counts, from_line, game_key, old_row, pick_count,
};
use crate::system_model::{OLD_ENTRY, OLD_GAME};
use crate::system_model::{Stage, stage_href};

#[component]
pub fn Pane(cx: SystemContext) -> impl IntoView {
    // What the stage shows of the facts, so a reload that changes nothing here redraws nothing.
    let shown = Memo::new(move |_| {
        cx.facts.with(|f| {
            f.as_ref().map(|f| {
                (
                    f.summary.clone(),
                    from_line(f),
                    f.failed_audit.is_some(),
                    f.auditing.is_some(),
                )
            })
        })
    });
    move || {
        let (summary, from, failed, auditing) = shown.get()?;
        let name = cx.name();
        let Some(latest) = summary.latest.clone() else {
            let line = match (&summary.folder_problem, failed, from) {
                (Some(_), _, _) => {
                    return Some(
                        view! {
                            <NextAction line="Its folder can't be used, so no audit can run. See why under Source."
                                .to_string()>
                                <A href=stage_href(&name, Stage::Source) attr:class="button primary">
                                    "See why"
                                </A>
                            </NextAction>
                        }
                        .into_any(),
                    );
                }
                (None, true, Some(from)) => from,
                _ => "Not audited yet. An audit reads every file and checks it against the DAT; it never changes \
                      your files."
                    .to_string(),
            };
            return Some(
                view! {
                    <NextAction line>
                        <button type="button" class="primary" disabled=auditing on:click=move |_| cx.audit()>
                            {if failed { "Audit again" } else { "Audit" }}
                        </button>
                    </NextAction>
                }
                .into_any(),
            );
        };
        let covered = summary.set.coverage.is_some() && !summary.coverage_unavailable;
        let unavailable = (summary.set.coverage.is_some() && summary.coverage_unavailable)
            .then(|| view! { <p class="note">{UNAVAILABLE}</p> });
        let outside = summary
            .outside_coverage
            .clone()
            .filter(|_| covered)
            .map(|o| view! { <p class="note">{outside_line(&o)}</p> });
        let from = from.map(|line| {
            if failed {
                view! {
                    <Message kind=MessageKind::PROBLEM live=Live::Off>
                        <p>{line}</p>
                        <div class="actions">
                            <button type="button" class="primary" disabled=auditing on:click=move |_| cx.audit()>
                                "Audit again"
                            </button>
                        </div>
                    </Message>
                }
                .into_any()
            } else {
                view! {
                    <p class="note small from-audit">
                        {line} " "
                        <A href=format!("/audits/{}", latest.id)>{format!("Open audit #{}", latest.id)}</A>
                    </p>
                }
                .into_any()
            }
        });
        let unfillable = summary_model::may_be_unfillable(&latest)
            .then(|| view! { <Unfillable name=name.clone() /> });
        Some(
            view! {
                <h2 class="visually-hidden">"Games"</h2>
                {from}
                {stale_lines(&summary.set)}
                <Games cx latest=latest.clone() covered />
                {unavailable}
                {outside}
                {unfillable}
                <ByRegion name=name.clone() />
            }
            .into_any(),
        )
    }
}

/// The games of the latest audit, as one managed list under its counts.
#[component]
fn Games(
    cx: SystemContext,
    latest: stage_select_api::AuditSummary,
    covered: bool,
) -> impl IntoView {
    let id = latest.id;
    if latest.pruned {
        return view! {
            <GameCounts latest no_game=Signal::stored(None) covered />
            <p class="note">"The latest audit is pruned: only its counts are kept. Audit again to list its games."</p>
        }
        .into_any();
    }
    if latest.earlier_report {
        return view! {
            <GameCounts latest no_game=Signal::stored(None) covered />
            <p class="note">{crate::screens::audit::EARLIER_AUDIT_NOTE}</p>
        }
        .into_any();
    }
    let rule = latest.header_rule.as_ref().and_then(|r| r.rule);
    let data = LocalResource::new(move || load(id));
    let index = Memo::new(move |_| data.get().and_then(Result::ok).map(Indexed::new));
    let no_game =
        Signal::derive(move || index.with(|i| i.as_ref().map(|i| i.entries.no_game().len())));
    view! {
        <GameCounts latest no_game covered />
        {move || match data.get() {
            None => view! { <Loading what="its games" /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(_)) => ().into_any(),
        }}
        {move || index.get().map(|indexed| view! { <GamesList cx indexed rule /> })}
    }
    .into_any()
}

/// An audit loaded, with its Entries by Game.
#[derive(Clone)]
struct Indexed {
    loaded: Loaded,
    entries: Arc<GameEntries>,
}

impl PartialEq for Indexed {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.entries, &other.entries)
    }
}

impl Indexed {
    fn new(loaded: Loaded) -> Self {
        let entries = Arc::new(GameEntries::new(&loaded.games.rows, &loaded.entries.rows));
        Indexed { loaded, entries }
    }
}

/// The counts above the list: its games by status (in your coverage, with one) beside their meter, then the entries
/// of no game, and the entries by finding. Each filters the list in place; picking it again shows every game.
#[component]
fn GameCounts(
    latest: stage_select_api::AuditSummary,
    #[prop(into)] no_game: Signal<Option<usize>>,
    covered: bool,
) -> impl IntoView {
    let query = use_query_map();
    let edit = use_query_edit();
    let filter = Memo::new(move |_| query.with(|q| GamesFilter::from_query(|k| q.get_str(k))));
    let games = latest.games.clone();
    let game_counts = Signal::derive(move || counts(&games, no_game.get().unwrap_or(0)));
    let findings = Signal::stored(summary_model::finding_counts(&latest.findings));
    let none_found = latest.findings.values().all(|n| *n == 0);
    view! {
        <div class="audit-counts">
            <div class="summary-strip">
                <h3 class="strip-label">{if covered { "In your coverage" } else { "Games" }}</h3>
                <KindCounts
                    counts=game_counts
                    active=Signal::derive(move || filter.with(|f| f.count))
                    on_filter=Callback::new(move |k: Option<GameCount>| edit.run(pick_count(k, covered)))
                    label="Games by status"
                />
                <GamesMeter games=latest.games.clone() />
            </div>
            <div class="summary-strip">
                <h3 class="strip-label">"Findings"</h3>
                {if none_found {
                    view! { <p class="note">"No entries."</p> }.into_any()
                } else {
                    view! {
                        <KindCounts
                            counts=findings
                            active=Signal::derive(move || filter.with(|f| f.finding.map(FindingStatus::from)))
                            on_filter=Callback::new(move |k: Option<FindingStatus>| {
                                edit.run(vec![
                                    (FINDING, k.map(|k| summary_model::finding_of(k).as_str().to_string())),
                                    ("row", None),
                                    ("sel", None),
                                    ("all", None),
                                ])
                            })
                            label="Entries by finding: each shows the games with such an entry"
                        />
                    }
                    .into_any()
                }}
            </div>
        </div>
    }
}

/// A Game in the games list: its row of the Audit's game statuses, and its Entries.
#[derive(Clone)]
struct GameLine {
    game: GameItem,
    entries: Arc<AuditEntries>,
    index: Arc<GameEntries>,
}

impl PartialEq for GameLine {
    fn eq(&self, other: &Self) -> bool {
        self.game == other.game && Arc::ptr_eq(&self.index, &other.index)
    }
}

impl GameLine {
    fn i(&self) -> usize {
        self.game.index()
    }

    fn finding(&self) -> Option<(FindingStatus, usize)> {
        self.index.summary(self.i())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GameCol {
    Status,
    Name,
    Finding,
    Placement,
    Absent,
}

impl ListRow for GameLine {
    type Col = GameCol;
    const COLUMNS: &'static [GameCol] = &[
        GameCol::Status,
        GameCol::Name,
        GameCol::Finding,
        GameCol::Placement,
        GameCol::Absent,
    ];

    fn column(col: GameCol) -> Column {
        match col {
            GameCol::Status => Column::new("status", "Status", Width::Fixed(5.5))
                .sortable()
                .hint("The game's status in the latest audit, and whether a build flagged it"),
            GameCol::Name => Column::new(
                "name",
                "Game",
                Width::Flex {
                    min: 16.0,
                    share: 1,
                },
            )
            .sortable(),
            GameCol::Finding => Column::new("finding", "Finding", Width::Fixed(6.5))
                .sortable()
                .hint("The worst finding among the game's entries, and how many entries it has"),
            GameCol::Placement => Column::new("placement", "Placement", Width::Fixed(6.5))
                .sortable()
                .hint("Where the audit found the game's files"),
            GameCol::Absent => Column::new("absent", "Absent", Width::Fixed(6.0))
                .sortable()
                .numeric()
                .hint("How many of its ROMs are absent"),
        }
    }

    fn key(&self) -> String {
        game_key(self.game.row())
    }

    fn title(&self) -> String {
        self.game.title()
    }

    fn search(&self) -> String {
        format!("{}{}", self.game.search(), self.index.search(self.i()))
    }

    fn cell(&self, col: GameCol) -> AnyView {
        match col {
            GameCol::Finding => match self.finding() {
                None => ().into_any(),
                Some((worst, n)) => {
                    let label = format!(
                        "{}: the worst of its {}",
                        worst.look().label,
                        crate::system_model::count(n, "entry", "entries")
                    );
                    view! {
                        <CellTip label>
                            <StatusIcon status=worst tab_stop=false />
                            " "
                            <span class="n">{n}</span>
                        </CellTip>
                    }
                    .into_any()
                }
            },
            GameCol::Status => self.game.cell(crate::screens::audit::GameCol::Status),
            GameCol::Name => view! { <Clip text=self.game.title() /> }.into_any(),
            GameCol::Placement => self.game.cell(crate::screens::audit::GameCol::Placement),
            GameCol::Absent => self.game.cell(crate::screens::audit::GameCol::Absent),
        }
    }

    fn compare(&self, other: &Self, col: GameCol) -> Ordering {
        use crate::screens::audit::GameCol as Old;
        match col {
            GameCol::Finding => {
                let key = |l: &GameLine| l.finding().map(|(w, n)| (w.rank(), n));
                key(self).cmp(&key(other))
            }
            GameCol::Status => self.game.compare(&other.game, Old::Status),
            GameCol::Name => self.game.compare(&other.game, Old::Name),
            GameCol::Placement => self.game.compare(&other.game, Old::Placement),
            GameCol::Absent => self.game.compare(&other.game, Old::Absent),
        }
    }
}

/// The games list, or the entries of no game while that count is picked.
#[component]
fn GamesList(cx: SystemContext, indexed: Indexed, rule: Option<HeaderRule>) -> impl IntoView {
    let now = placements_now(cx.name());
    let flags = flags_now(Some(now));
    let folders = Memo::new(move |_| {
        now.get()
            .and_then(|(_, read)| read.ok())
            .map(|(_, f)| f)
            .unwrap_or_default()
    });
    let query = use_query_map();
    let filter = Memo::new(move |_| query.with(|q| GamesFilter::from_query(|k| q.get_str(k))));
    let no_game = Memo::new(move |_| filter.with(GamesFilter::no_game));
    let beside = Memo::new(move |_| filter.with(GamesFilter::no_game_beside));
    // An old link's open entry or game, by its number, opens its game by name once the audit is here.
    let edit = use_query_edit();
    let old = {
        let indexed = indexed.clone();
        move || {
            let (entry, game) = query.with_untracked(|q| (q.get(OLD_ENTRY), q.get(OLD_GAME)));
            let Indexed { loaded, entries } = &indexed;
            old_row(
                entry.as_deref(),
                game.as_deref(),
                &loaded.games.rows,
                &loaded.entries.rows,
                entries,
            )
        }
    };
    Effect::new(move || {
        let change = old();
        if !change.is_empty() {
            edit.run(change);
        }
    });
    let indexed = StoredValue::new(indexed);
    view! {
        {flags_notice(flags)}
        {move || {
            let indexed = indexed.get_value();
            if no_game.get() {
                view! { <NoGameList indexed flags filter /> }.into_any()
            } else {
                view! {
                    <GameRows cx indexed=indexed.clone() flags folders filter rule />
                    {move || beside.get().then(|| view! { <NoGameBeside indexed=indexed.clone() flags filter /> })}
                }
                .into_any()
            }
        }}
    }
}

/// The finding and state filters of the games list, and of the entries of no game, in the URL.
fn finding_and_state() -> impl IntoView {
    view! {
        {crate::screens::audit::url_select(
            "Finding",
            FINDING,
            Finding::ALL.iter().map(|f| (f.as_str(), crate::model::finding_label(*f))).collect(),
            false,
        )}
        {crate::screens::audit::url_select(
            "State",
            STATE,
            [Derived::Verified, Derived::NeedsReview].map(|d| (d.slug(), d.label())).to_vec(),
            false,
        )}
    }
}

#[component]
fn GameRows(
    cx: SystemContext,
    indexed: Indexed,
    flags: Memo<FlagsNow>,
    folders: Memo<Vec<LibraryFolder>>,
    filter: Memo<GamesFilter>,
    rule: Option<HeaderRule>,
) -> impl IntoView {
    let Indexed { loaded, entries } = indexed;
    let games = loaded.games.clone();
    let audit_entries = loaded.entries.clone();
    let n = games.len();
    let rows = Memo::new_with_compare(
        {
            let (games, audit_entries, entries) =
                (games.clone(), audit_entries.clone(), entries.clone());
            move |_| {
                let flags = flags.get();
                Arc::new(
                    (0..n as u32)
                        .map(|i| GameLine {
                            game: GameItem::new(games.clone(), flags.clone(), i),
                            entries: audit_entries.clone(),
                            index: entries.clone(),
                        })
                        .collect::<Vec<_>>(),
                )
            }
        },
        |_, _| true,
    );
    let covered = Memo::new(move |_| filter.with(|f| f.covered));
    let audit = loaded_audit(&cx);
    let outside = LocalResource::new(move || {
        let wanted = covered.get();
        async move {
            match (wanted, audit) {
                (true, Some(audit)) => {
                    api::get::<Vec<String>>(&format!("/audits/{audit}/outside-coverage"))
                        .await
                        .map(|names| Some(Arc::new(names.into_iter().collect::<HashSet<_>>())))
                }
                _ => Ok(None),
            }
        }
    });
    let outside_now = Memo::new(move |_| outside.get().and_then(Result::ok).flatten());
    let keep: Signal<Keep<GameLine>> = Signal::derive(move || {
        let filter = filter.get();
        let outside = outside_now.get();
        (filter != GamesFilter::default()).then(|| {
            Arc::new(move |row: &GameLine| {
                let game = row.game.game();
                filter.keeps(game.status, row.i(), &row.index)
                    && (!filter.covered
                        || outside.as_deref().is_some_and(|o| !o.contains(&game.name)))
            }) as Arc<dyn Fn(&GameLine) -> bool + Send + Sync>
        })
    });
    let coverage_problem = move || {
        outside.get().and_then(Result::err).map(|message| {
            let message = format!("Couldn't read which games are in your coverage: {message}");
            view! { <Problem message /> }
        })
    };
    let looks = Memo::new(move |_| {
        rows.with(|r| {
            let mut looks = present_looks(r.iter().map(|l| l.game.status()));
            if r.iter().any(|l| l.game.flag().is_some()) {
                looks.push(GameFlag::NeedsReview.look());
            }
            looks.extend(present_looks(
                r.iter().filter_map(|l| l.finding().map(|(w, _)| w)),
            ));
            looks.extend(present_looks(r.iter().filter_map(|l| l.game.placement())));
            looks
        })
    });
    let exporting = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let export = move |file: &'static str| {
        let name = cx.name();
        move |chosen: crate::parts::list::Selected<GameLine>| {
            let games: Vec<String> = chosen.rows.iter().map(|r| r.game.title()).collect();
            let path = set_model::api_path(&name, Some(file));
            exporting.set(true);
            problem.set(None);
            leptos::task::spawn_local(async move {
                let saved = api::download(&path, &ExportGames { games }, attachment_name).await;
                exporting.set(false);
                if let Err(message) = saved {
                    problem.set(Some(format!(
                        "Couldn't export the games you checked: {message}"
                    )));
                }
            });
        }
    };
    let held = Signal::derive(move || exporting.get());
    let actions = vec![
        ToolAction::checked(Glyph::Download, "Export as a fixdat", export("fixdat"))
            .held_while(held),
        ToolAction::checked(Glyph::Download, "Export as CSV", export("have-miss.csv"))
            .held_while(held),
    ];
    view! {
        {coverage_problem}
        {move || problem.get().map(|message| view! { <Problem message /> })}
        <List
            id="games"
            label="Games"
            rows
            empty="The latest audit has no games."
            placeholder="Filter by game, file or absent ROM"
            keep
            actions
            checks="games"
            filters=finding_and_state
            legend=move || view! { <LegendStrip looks list="games" /> }
            detail=Callback::new(move |row: GameLine| game_line_detail(&row, rule, folders, flags))
        />
    }
}

/// The audit the games list shows, by id.
fn loaded_audit(cx: &SystemContext) -> Option<i64> {
    cx.facts.with_untracked(|f| {
        f.as_ref()
            .and_then(|f| f.summary.latest.as_ref().map(|a| a.id))
    })
}

/// The open game: its status and what the audit found of it, then each of its entries with its finding, reason,
/// evidence, algorithms and header.
fn game_line_detail(
    row: &GameLine,
    rule: Option<HeaderRule>,
    folders: Memo<Vec<LibraryFolder>>,
    flags: Memo<FlagsNow>,
) -> AnyView {
    let entries = row
        .index
        .of(row.i())
        .iter()
        .map(|&e| {
            let item = EntryItem::new(row.entries.clone(), flags.get_untracked(), e);
            view! {
                <li class="game-entry">
                    <h5><code class="path">{item.title()}</code></h5>
                    {entry_detail(&item)}
                </li>
            }
        })
        .collect_view();
    let heading = match row.finding() {
        None => "No entry of your source set belongs to it.".to_string(),
        Some((_, n)) => crate::system_model::count(n, "entry", "entries"),
    };
    view! {
        {game_detail(&row.game, rule, folders)}
        <h4>"Entries"</h4>
        <p class="note">{heading}</p>
        <ul class="plain game-entries">{entries}</ul>
    }
    .into_any()
}

/// The entries that belong to no game, as rows.
fn no_game_rows(indexed: Indexed, flags: Memo<FlagsNow>) -> Memo<Arc<Vec<EntryItem>>> {
    let Indexed { loaded, entries } = indexed;
    let all = loaded.entries.clone();
    Memo::new_with_compare(
        move |_| {
            let flags = flags.get();
            Arc::new(
                entries
                    .no_game()
                    .iter()
                    .map(|&i| EntryItem::new(all.clone(), flags.clone(), i))
                    .collect::<Vec<_>>(),
            )
        },
        |_, _| true,
    )
}

/// What a finding and state filter keep of the entries of no game.
fn no_game_keep(filter: Memo<GamesFilter>) -> Signal<Keep<EntryItem>> {
    Signal::derive(move || {
        let filter = filter.get();
        (filter.finding.is_some() || filter.state.is_some()).then(|| {
            Arc::new(move |row: &EntryItem| filter.keeps_no_game(row.row()))
                as Arc<dyn Fn(&EntryItem) -> bool + Send + Sync>
        })
    })
}

/// The entries that belong to no game, one row each, narrowed by the finding and state filters too.
#[component]
fn NoGameList(indexed: Indexed, flags: Memo<FlagsNow>, filter: Memo<GamesFilter>) -> impl IntoView {
    let rows = no_game_rows(indexed, flags);
    let looks =
        Memo::new(move |_| rows.with(|r| present_looks(r.iter().map(EntryItem::finding_status))));
    view! {
        <List
            id="no-game"
            label="Entries of no game"
            rows
            empty="Every entry belongs to a game."
            placeholder="Filter by entry name"
            keep=no_game_keep(filter)
            filters=finding_and_state
            legend=move || view! { <LegendStrip looks list="no-game" /> }
            detail=Callback::new(|row: EntryItem| entry_detail(&row))
        />
    }
}

/// Under the games while a finding or state narrows them: the entries of no game it matches, in a list of their own
/// URL keys, so a finding counted only among them (an unmatched file, say) shows where it is. Nothing shows while none
/// matches.
#[component]
fn NoGameBeside(
    indexed: Indexed,
    flags: Memo<FlagsNow>,
    filter: Memo<GamesFilter>,
) -> impl IntoView {
    let rows = no_game_rows(indexed, flags);
    let matching = Memo::new(move |_| {
        let filter = filter.get();
        rows.with(|r| r.iter().filter(|e| filter.keeps_no_game(e.row())).count())
    });
    let looks =
        Memo::new(move |_| rows.with(|r| present_looks(r.iter().map(EntryItem::finding_status))));
    move || {
        (matching.get() > 0).then(|| {
            view! {
                <h3 class="stage-sub">"Entries of no game"</h3>
                <p class="note">
                    {crate::system_model::count(
                        matching.get(),
                        "entry that belongs to no game matches the filter.",
                        "entries that belong to no game match the filter.",
                    )}
                </p>
                <List
                    id="no-game-beside"
                    label="Entries of no game"
                    scope="no-game"
                    rows
                    empty="No entry of no game matches."
                    placeholder="Filter by entry name"
                    keep=no_game_keep(filter)
                    legend=move || view! { <LegendStrip looks list="no-game-beside" /> }
                    detail=Callback::new(|row: EntryItem| entry_detail(&row))
                />
            }
        })
    }
}

/// The games of source set `name` no repair can fill now, worked out from its latest audit as the stage opens: their
/// count in a strip of its own, and the list of them, each one's detail saying what it lacks and what would fill it.
/// Nothing shows while it has none.
#[component]
fn Unfillable(name: String) -> impl IntoView {
    let games = LocalResource::new(move || {
        let url = set_model::api_path(&name, Some("unfillable"));
        async move { api::get::<Vec<LeftIncomplete>>(&url).await }
    });
    move || match games.get() {
        None => view! { <Loading what="the games no repair can fill" /> }.into_any(),
        Some(Err(message)) => view! { <Problem message /> }.into_any(),
        Some(Ok(games)) if games.is_empty() => ().into_any(),
        Some(Ok(games)) => {
            let count = games.len();
            view! {
                <div class="summary-strip">
                    <h3 class="strip-label">"Repairs"</h3>
                    <ul class="counts" aria-label="Games no repair can fill">
                        <StatusCount status=GameStatus::Incomplete what=UNFILLABLE_LABEL>{count}</StatusCount>
                    </ul>
                </div>
                <LeftIncompleteGames
                    games
                    title=UNFILLABLE_LABEL
                    empty="Every game your latest audit found incomplete can be filled."
                />
            }
            .into_any()
        }
    }
}

/// What the stage calls the games no repair can fill.
const UNFILLABLE_LABEL: &str = "No repair can fill";
