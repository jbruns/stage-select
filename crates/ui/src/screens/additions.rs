//! Additions: the managed list of additions the Ingest page's Additions lens shows, each system's additions set, and
//! the fields every plan that adds one asks for.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use stage_select_api::Dat;
use stage_select_api::additions::{
    Addition, AdditionState, AdditionsCheck, AdditionsFinding, AdditionsSet, EditAddition,
    NewAddition,
};
use wasm_bindgen::JsCast;

use crate::additions_model::{self, Change};
use crate::api;
use crate::ingest_model;
use crate::kept_model::KeptPlace;
use crate::model::{short_sha, when};
use crate::parts::icon::Glyph;
use crate::parts::legend::{LegendStrip, present_looks};
use crate::parts::list::{
    Clip, Column, Keep, List, ListRow, RowAction, Selected, ToolAction, Width,
};
use crate::parts::message::{Live, Problem};
use crate::parts::plan::{KindCounts, use_status_filter};
use crate::parts::review::direct_review;
use crate::parts::status::{Status, StatusBadge, StatusIcon};
use crate::screens::kept::KeptFiles;
use crate::screens::lifecycle::{
    AdditionsSetAsideAction, LifecycleSection, Paths, UnregisterAction,
};

/// The name suggested for an addition made from the file at `path`: its file name, without folders or extension.
pub fn suggested_name(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    match file.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_owned(),
        _ => file.to_owned(),
    }
}

/// What you add a file as: its system, suggested when one is known, and its name, suggested from the file's.
pub fn new_addition(path: &str, system: Option<&str>) -> NewAddition {
    NewAddition {
        system: system.unwrap_or_default().to_owned(),
        name: suggested_name(path),
        parent: None,
    }
}

pub fn finding_label(finding: AdditionsFinding) -> &'static str {
    match finding {
        AdditionsFinding::Intact => "Intact",
        AdditionsFinding::Missing => "Missing",
        AdditionsFinding::Changed => "Changed",
        AdditionsFinding::Retired => "Retired, still there",
        AdditionsFinding::Unknown => "Unknown file",
        AdditionsFinding::Other => "Not a file",
    }
}

/// The system, name and parent game to add a file as an addition under, edited in place.
#[component]
pub fn AdditionFields(
    value: RwSignal<NewAddition>,
    /// Holds the fields as they are, such as while the plan they belong to is approved.
    #[prop(optional, into)]
    held: Signal<bool>,
) -> impl IntoView {
    let dats = LocalResource::new(|| async { api::get::<Vec<Dat>>("/dats").await });
    let list = format!("systems-{}", js_sys::Math::random().to_bits());
    let options = move || {
        dats.get()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .map(|d| view! { <option value=d.dat.clone()></option> })
            .collect_view()
    };
    view! {
        <span class="addition-fields">
            <label>
                "System "
                <input
                    type="text"
                    list=list.clone()
                    required
                    placeholder="provider/DAT name"
                    prop:value=move || value.with(|v| v.system.clone())
                    disabled=held
                    on:input=move |ev| {
                        if !held.get_untracked() {
                            value.update(|v| v.system = event_target_value(&ev))
                        }
                    }
                />
                <datalist id=list>{options}</datalist>
            </label>
            " "
            <label>
                "Name "
                <input
                    type="text"
                    required
                    prop:value=move || value.with(|v| v.name.clone())
                    disabled=held
                    on:input=move |ev| {
                        if !held.get_untracked() {
                            value.update(|v| v.name = event_target_value(&ev))
                        }
                    }
                />
            </label>
            " "
            <label>
                "Parent game, if any "
                <input
                    type="text"
                    prop:value=move || value.with(|v| v.parent.clone().unwrap_or_default())
                    disabled=held
                    on:input=move |ev| {
                        if held.get_untracked() {
                            return;
                        }
                        let parent = event_target_value(&ev);
                        value.update(|v| v.parent = (!parent.trim().is_empty()).then_some(parent))
                    }
                />
            </label>
        </span>
    }
}

/// The query key that narrows the additions to one system's, matched whole.
pub const SYSTEM: &str = "system";

/// Whether an addition or additions set of `system` is shown when `wanted` names one system, or none.
pub fn in_system(wanted: Option<&str>, system: &str) -> bool {
    wanted.is_none_or(|w| w == system)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdditionCol {
    State,
    Name,
    System,
    From,
    Size,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AdditionRow(Addition);

impl AdditionRow {
    fn size(&self) -> Option<u64> {
        self.0.rom.as_ref().map(|r| r.size)
    }
}

impl ListRow for AdditionRow {
    type Col = AdditionCol;
    const COLUMNS: &'static [AdditionCol] = &[
        AdditionCol::State,
        AdditionCol::Name,
        AdditionCol::System,
        AdditionCol::From,
        AdditionCol::Size,
    ];

    fn column(col: AdditionCol) -> Column {
        match col {
            AdditionCol::State => Column::new("state", "State", Width::Fixed(4.5))
                .sortable()
                .hint("Whether builds use it"),
            AdditionCol::Name => Column::new(
                "name",
                "Addition",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
            AdditionCol::System => Column::new(
                "system",
                "System",
                Width::Flex {
                    min: 10.0,
                    share: 2,
                },
            )
            .sortable(),
            AdditionCol::From => Column::new("from", "From", Width::Flex { min: 8.0, share: 2 })
                .sortable()
                .hint("What it was added from"),
            AdditionCol::Size => Column::new("size", "Size", Width::Fixed(7.0))
                .sortable()
                .numeric(),
        }
    }

    fn key(&self) -> String {
        self.0.id.to_string()
    }

    fn title(&self) -> String {
        self.0.name.clone()
    }

    fn search(&self) -> String {
        let a = &self.0;
        format!(
            "{} {} {} {} {}",
            a.name,
            a.system,
            a.parent.as_deref().unwrap_or_default(),
            a.origin,
            a.file_name
        )
    }

    fn cell(&self, col: AdditionCol) -> AnyView {
        let a = &self.0;
        match col {
            AdditionCol::State => view! { <StatusIcon status=a.state tab_stop=false /> }.into_any(),
            AdditionCol::Name => view! { <Clip text=a.name.clone() /> }.into_any(),
            AdditionCol::System => view! { <Clip text=a.system.clone() /> }.into_any(),
            AdditionCol::From => view! { <Clip text=a.origin.clone() /> }.into_any(),
            AdditionCol::Size => self.size().map(ingest_model::size).into_any(),
        }
    }

    fn compare(&self, other: &Self, col: AdditionCol) -> Ordering {
        let (a, b) = (&self.0, &other.0);
        match col {
            AdditionCol::State => a.state.rank().cmp(&b.state.rank()),
            AdditionCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            AdditionCol::System => a.system.cmp(&b.system),
            AdditionCol::From => a.origin.cmp(&b.origin),
            AdditionCol::Size => self.size().cmp(&other.size()),
        }
    }
}

/// The additions, each opening with its facts and the form to edit, retire or restore it.
/// Your unsaved edits to additions' names and parents, by addition: they live with the list, not its detail, so they
/// survive the detail moving between the pane and the drawer, or opening another addition and coming back.
#[derive(Debug, Clone, Default)]
struct Drafts(HashMap<i64, (String, String)>);

impl Drafts {
    /// The name and parent the form shows for addition `id`: your edit, or else the addition's own.
    fn of(&self, id: i64, name: &str, parent: Option<&str>) -> (String, String) {
        self.0
            .get(&id)
            .cloned()
            .unwrap_or_else(|| (name.to_string(), parent.unwrap_or_default().to_string()))
    }

    fn entry(&mut self, id: i64, name: &str, parent: Option<&str>) -> &mut (String, String) {
        let fresh = self.of(id, name, parent);
        self.0.entry(id).or_insert(fresh)
    }

    fn set_name(&mut self, id: i64, name: &str, parent: Option<&str>, value: String) {
        self.entry(id, name, parent).0 = value;
    }

    fn set_parent(&mut self, id: i64, name: &str, parent: Option<&str>, value: String) {
        self.entry(id, name, parent).1 = value;
    }

    /// Addition `id` is saved: the form shows what it now holds.
    fn saved(&mut self, id: i64) {
        self.0.remove(&id);
    }
}

/// Every addition in `additions` as a managed list: counts by state that filter it, and a bar that downloads the one
/// checked addition's file, or retires or restores the checked ones through a review of each, with an outcome per
/// addition. Its detail holds its facts and the form to rename it or set its parent game.
#[component]
pub fn AdditionsList(
    #[prop(into)] additions: Signal<Arc<Vec<Addition>>>,
    refresh: RwSignal<u64>,
) -> impl IntoView {
    let rows = Signal::derive(move || {
        additions.with(|a| Arc::new(a.iter().cloned().map(AdditionRow).collect::<Vec<_>>()))
    });
    let looks =
        Signal::derive(move || rows.with(|rows| present_looks(rows.iter().map(|r| r.0.state))));
    let drafts = RwSignal::new(Drafts::default());
    let (only, show_only) = use_status_filter::<AdditionState>(additions_model::STATE);
    let counts =
        Signal::derive(move || additions.with(|a| additions_model::state_counts(a.as_slice())));
    let keep: Signal<Keep<AdditionRow>> = Signal::derive(move || {
        let only = only.get();
        Some(
            Arc::new(move |row: &AdditionRow| additions_model::shown(only, row.0.state))
                as Arc<dyn Fn(&AdditionRow) -> bool + Send + Sync>,
        )
    });
    // The review open in the list's place: the change, and the additions you saw checked when you chose it.
    let review = RwSignal::new(None::<(Change, Vec<Addition>)>);
    let open = Callback::new(move |(change, rows): (Change, Vec<Addition>)| {
        review.set(Some((change, rows)))
    });
    let back = Callback::new(move |()| {
        review.set(None);
        refresh.update(|n| *n += 1);
    });
    let unchecked = |rows: Vec<AdditionRow>| rows.into_iter().map(|r| r.0).collect::<Vec<_>>();
    let actions = vec![
        ToolAction::checked(
            Glyph::Download,
            "Download",
            move |chosen: Selected<AdditionRow>| {
                if let [one] = chosen.rows.as_slice() {
                    download(&api::url(&additions_model::file_path(one.0.id)));
                }
            },
        )
        .refused_when(|rows: &[AdditionRow]| {
            additions_model::download_refused(&rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>())
        }),
        ToolAction::checked(
            Glyph::Undo2,
            Change::Restore.label(),
            move |chosen: Selected<AdditionRow>| {
                open.run((Change::Restore, unchecked(chosen.rows)))
            },
        )
        .refused_when(|rows: &[AdditionRow]| {
            Change::Restore.refused(&rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>())
        }),
        ToolAction::checked(
            Glyph::Archive,
            Change::Retire.label(),
            move |chosen: Selected<AdditionRow>| open.run((Change::Retire, unchecked(chosen.rows))),
        )
        .refused_when(|rows: &[AdditionRow]| {
            Change::Retire.refused(&rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>())
        }),
    ];
    let actions = StoredValue::new(actions);
    let row_actions = Callback::new(move |row: AdditionRow| {
        let a = row.0;
        let download = match additions_model::why_no_download(&a) {
            None => RowAction::download(
                Glyph::Download,
                format!("Download the file of {}", a.name),
                api::url(&additions_model::file_path(a.id)),
            ),
            Some(why) => RowAction::unavailable(Glyph::Download, format!("Download: {why}")),
        };
        let mut actions = vec![download];
        for change in [Change::Restore, Change::Retire] {
            if change.refusal(&a).is_none() {
                let one = a.clone();
                actions.push(RowAction::destructive(
                    match change {
                        Change::Retire => Glyph::Archive,
                        Change::Restore => Glyph::Undo2,
                    },
                    format!("{} {}", change.label().trim_end_matches('…'), a.name) + "…",
                    move || open.run((change, vec![one.clone()])),
                ));
            }
        }
        actions
    });
    let detail = Callback::new(move |row: AdditionRow| {
        view! { <AdditionDetail addition=row.0 drafts refresh /> }.into_any()
    });
    move || match review.get() {
        Some((change, rows)) => direct_review(
            "additions-review",
            change.heading().to_string(),
            change.review(&rows),
            rows.into_iter().map(AdditionRow).collect(),
            detail,
            move |row: AdditionRow| async move {
                api::post::<_, Addition>(&change.path(row.0.id), &())
                    .await
                    .map(|_| ())
            },
            Some(change.note().to_string()),
            back,
            None,
        )
        .into_any(),
        None => view! {
            <KindCounts counts active=only on_filter=show_only label="Additions by state" />
            <List
                id="additions"
                label="Additions"
                rows
                empty="You have no additions yet."
                placeholder="Filter by name, system, game or where it came from"
                actions=actions.get_value()
                row_actions
                detail
                keep
                checks="additions"
                legend=move || view! { <LegendStrip looks list="additions" /> }
            />
        }
        .into_any(),
    }
}

/// Saves the file at `url` as the browser does a link's download.
fn download(url: &str) {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    if let Ok(link) = document.create_element("a") {
        let _ = link.set_attribute("href", url);
        let _ = link.set_attribute("download", "");
        if let Ok(link) = link.dyn_into::<web_sys::HtmlElement>() {
            link.click();
        }
    }
}

/// One additions set: where it is, its check, and its kept files.
#[component]
pub fn SetView(set: AdditionsSet, refresh: RwSignal<u64>) -> impl IntoView {
    let check = RwSignal::new(None::<AdditionsCheck>);
    let problem = RwSignal::new(None::<String>);
    let system = set.system.clone();
    let run_check = move |_| {
        let path = format!("/additions-set/checks?system={}", api::segment(&system));
        leptos::task::spawn_local(async move {
            match api::post::<_, AdditionsCheck>(&path, &()).await {
                Ok(c) => {
                    problem.set(None);
                    check.set(Some(c));
                }
                Err(message) => problem.set(Some(message)),
            }
        });
    };
    let found = move || {
        check.get().map(|c| {
            let summary = match c.drifted() {
                true => "The check found drift: anything below that is not intact.",
                false => "The check found every active addition intact, and nothing else.",
            };
            view! {
                <p>{format!("Checked {}. {summary}", when(&c.checked_at))}</p>
                <ul class="plain">
                    {c
                        .entries
                        .into_iter()
                        .filter(|e| e.finding != AdditionsFinding::Intact)
                        .map(|e| {
                            view! {
                                <li>
                                    <code>{e.name}</code>
                                    {format!(": {}", finding_label(e.finding))}
                                    {e.detail.map(|d| format!(", {d}"))}
                                </li>
                            }
                        })
                        .collect_view()}
                </ul>
            }
        })
    };
    let count = set.additions.len();
    let query = format!("?system={}", api::segment(&set.system));
    let (aside_system, unregister_what) = (
        set.system.clone(),
        format!("the additions set of {}", set.system),
    );
    let leftovers = (!set.leftovers.is_empty()).then(|| {
        view! {
            <h3>"Found entries"</h3>
            <p class="note">
                "Folders an addition was being published through when the service stopped. Nothing reads or \
                deletes them; remove them yourself once you have looked at them."
            </p>
            <ul class="plain">
                {set
                    .leftovers
                    .iter()
                    .map(|l| {
                        view! {
                            <li>
                                <code>{l.name.clone()}</code>
                                {format!(", found {}", when(&l.found_at))}
                            </li>
                        }
                    })
                    .collect_view()}
            </ul>
        }
    });
    view! {
        <section aria-label=format!("Additions of {}", set.system)>
            <h2>{set.system.clone()}</h2>
            <p>
                "In root " <code>{set.root.clone()}</code> " at " <code>{set.path.clone()}</code>
                {format!(" · {count} additions")}
            </p>
            <div class="form">
                <button type="button" on:click=run_check>
                    "Check the additions set for drift"
                </button>
            </div>
            {found}
            {move || problem.get().map(|message| view! { <Problem message /> })}
            {leftovers}
            <h3>"Kept files"</h3>
            <KeptFiles place=KeptPlace::AdditionsSet(set.system.clone()) scope=format!("kept-{}", set.id) />
            <LifecycleSection>
                <AdditionsSetAsideAction system=aside_system refresh />
                <UnregisterAction
                    what=unregister_what
                    paths=Paths {
                        holds: format!("/additions-set/holds{query}"),
                        unregister: format!("/additions-set/unregistration{query}"),
                    }
                    left="Its files stay where they are, no longer managed."
                />
            </LifecycleSection>
        </section>
    }
}

/// An addition's facts, and the form to rename it or set its parent game. Downloading, retiring and restoring it are its
/// row's actions, which the detail lists above it.
#[component]
fn AdditionDetail(
    addition: Addition,
    drafts: RwSignal<Drafts>,
    refresh: RwSignal<u64>,
) -> impl IntoView {
    let id = addition.id;
    let (own_name, own_parent) = (
        StoredValue::new(addition.name.clone()),
        StoredValue::new(addition.parent.clone()),
    );
    let draft = move || {
        drafts
            .with(|d| own_name.with_value(|n| own_parent.with_value(|p| d.of(id, n, p.as_deref()))))
    };
    let set_name = move |value: String| {
        own_name.with_value(|n| {
            own_parent.with_value(|p| drafts.update(|d| d.set_name(id, n, p.as_deref(), value)))
        })
    };
    let set_parent = move |value: String| {
        own_name.with_value(|n| {
            own_parent.with_value(|p| drafts.update(|d| d.set_parent(id, n, p.as_deref(), value)))
        })
    };
    let problem = RwSignal::new(None::<String>);
    let editable = matches!(
        addition.state,
        AdditionState::Active | AdditionState::Pending
    );
    let save = move |_| {
        let (name, parent) = untrack(draft);
        let body = EditAddition {
            name: Some(name),
            parent: Some((!parent.trim().is_empty()).then_some(parent)),
        };
        leptos::task::spawn_local(async move {
            match api::patch::<_, Addition>(&format!("/additions/{id}"), &body).await {
                Ok(_) => {
                    problem.set(None);
                    drafts.update(|d| d.saved(id));
                    refresh.update(|n| *n += 1);
                }
                Err(message) => problem.set(Some(message)),
            }
        });
    };
    let hashes = addition.rom.as_ref().map(|rom| {
        view! {
            <dt>"ROM"</dt>
            <dd class="data">
                {format!("{} · {} bytes", rom.name, rom.size)}
                {rom.crc.clone().map(|h| format!(" · CRC32 {h}"))}
                {rom.md5.clone().map(|h| format!(" · MD5 {h}"))}
                {rom.sha1.clone().map(|h| format!(" · SHA-1 {h}"))}
                {rom.sha256.clone().map(|h| format!(" · SHA-256 {}", short_sha(&h)))}
            </dd>
        }
    });
    view! {
        <p>
            <StatusBadge status=addition.state />
        </p>
        {addition.error.clone().map(|message| view! { <Problem message live=Live::Off /> })}
        <dl class="facts">
            <dt>"System"</dt>
            <dd>{addition.system.clone()}</dd>
            <dt>"Stored as"</dt>
            <dd>{addition.file_name.clone()}</dd>
            <dt>"From"</dt>
            <dd>{format!("The {} {}", addition.source.label(), addition.origin)}</dd>
            {addition.parent.clone().map(|p| view! {
                <dt>"Version of"</dt>
                <dd>{p}</dd>
            })}
            <dt>"Approved"</dt>
            <dd>{format!("{} by {}", when(&addition.created_at), addition.approved_by)}</dd>
            {hashes}
        </dl>
        {editable.then(|| view! {
            <div class="form">
                <label>
                    "Name "
                    <input
                        type="text"
                        prop:value=move || draft().0
                        on:input=move |ev| set_name(event_target_value(&ev))
                    />
                </label>
                <label>
                    "Parent game, if any "
                    <input
                        type="text"
                        prop:value=move || draft().1
                        on:input=move |ev| set_parent(event_target_value(&ev))
                    />
                </label>
                <button type="button" on:click=save>"Save the name and parent"</button>
            </div>
        })}
        {move || problem.get().map(|message| view! { <Problem message /> })}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_filter_keeps_only_that_systems_additions() {
        assert!(in_system(
            Some("Nintendo - Game Boy"),
            "Nintendo - Game Boy"
        ));
        assert!(
            !in_system(Some("Nintendo - Game Boy"), "Nintendo - Game Boy Color"),
            "a system is matched whole, not as a part of another's name"
        );
        assert!(
            in_system(None, "Nintendo - Game Boy Color"),
            "no filter keeps every system"
        );
    }

    #[test]
    fn an_edit_outlives_its_detail_until_it_is_saved() {
        let mut drafts = Drafts::default();
        assert_eq!(
            drafts.of(7, "Pocket Ranger", Some("Ranger")),
            ("Pocket Ranger".to_string(), "Ranger".to_string())
        );
        drafts.set_name(
            7,
            "Pocket Ranger",
            Some("Ranger"),
            "Pocket Ranger DX".into(),
        );
        drafts.set_parent(7, "Pocket Ranger", Some("Ranger"), String::new());
        assert_eq!(
            drafts.of(7, "Pocket Ranger", Some("Ranger")),
            ("Pocket Ranger DX".to_string(), String::new())
        );
        assert_eq!(
            drafts.of(8, "Other", None),
            ("Other".to_string(), String::new())
        );
        drafts.saved(7);
        assert_eq!(
            drafts.of(7, "Pocket Ranger DX", None),
            ("Pocket Ranger DX".to_string(), String::new())
        );
    }

    #[test]
    fn a_suggested_name_drops_folders_and_the_extension() {
        assert_eq!(suggested_name("hacks/My Hack (v1.1).a26"), "My Hack (v1.1)");
        assert_eq!(suggested_name("Demo.v2.zip"), "Demo.v2");
        assert_eq!(suggested_name(".hidden"), ".hidden");
        assert_eq!(suggested_name("noext"), "noext");
    }
}
