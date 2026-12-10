//! The Select stage: the current Selection of one profile a Library Folder uses, as one list of game groups, with
//! counts that filter it, your choices staged and saved as a new profile version, and the checked groups' games
//! exported. A picker by profile, in the URL's `profile`, shows each profile's Selection when the folders use more
//! than one. Every Selection made of the system stays listed below, each a link to its page.

use std::cmp::Ordering;
use std::collections::HashMap;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use stage_select_api::dat::shown_version;
use stage_select_api::selection::SelectionProfile;
use stage_select_api::{ExportGames, Job, ProfileVersion, SelectionRecord, StartSelection};

use super::{NextAction, SystemContext};
use crate::api;
use crate::app::Loading;
use crate::model::when;
use crate::parts::help::Help;
use crate::parts::icon::Glyph;
use crate::parts::list::{Column, List, ListRow, Selected, ToolAction, Width, last_good_rows};
use crate::parts::message::{Live, Message, MessageKind, Problem};
use crate::parts::overlay::Drawer;
use crate::parts::status::GroupStatus;
use crate::parts::tabs::{Tab, Tabs, use_tab_keyed};
use crate::parts::url_state::use_list_query;
use crate::screens::audit::ReAudit;
use crate::screens::selection::{
    AvailabilitySource, GroupItem, Groups, NewerVersion, NotAudited, SelectionForm, StagedChoices,
    StaleGroups, load, selection_facts,
};
use crate::screens::source_sets::new_library_href;
use crate::selection_model::{restage, staged_changes};
use crate::source_set_model as set_model;
use crate::system_model::audit::attachment_name;
use crate::system_model::select::{
    DraftOn, PROFILE_KEY, Reseed, Shown, ShownKey, export_games, export_refusal, held_notice,
    profile_href, profile_tab, reseed, shown,
};
use leptos_router::hooks::{use_location, use_query_map};

/// One profile's staged choices for one source set, and the version they were staged on.
#[derive(Clone)]
struct Staged {
    staged: ArcRwSignal<Option<SelectionProfile>>,
    /// The version they were staged on.
    base: ArcRwSignal<Option<ProfileVersion>>,
    /// The Selection they were staged on.
    on: ArcRwSignal<Option<DraftOn>>,
    /// The System the choices are for: the shown Selection's.
    system: ArcRwSignal<String>,
}

thread_local! {
    /// The choices staged in the Select stage, by source set and profile, while the workbench is open: opening another
    /// profile, stage or system and coming back keeps them. Gone on a reload.
    static STAGED: ArcRwSignal<HashMap<(String, String), Staged>> = ArcRwSignal::new(HashMap::new());
}

/// One profile's staged choices for one source set, as the Selection's parts take them.
#[derive(Clone, Copy)]
pub struct Slot {
    pub staged: RwSignal<Option<SelectionProfile>>,
    pub base: RwSignal<Option<ProfileVersion>>,
    pub on: RwSignal<Option<DraftOn>>,
    pub system: RwSignal<String>,
}

/// The slot of `profile` for the source set `set`, made on first use.
fn slot(set: &str, profile: &str) -> Slot {
    let all = STAGED.with(Clone::clone);
    let key = (set.to_string(), profile.to_string());
    let staged = match all.with_untracked(|m| m.get(&key).cloned()) {
        Some(staged) => staged,
        None => {
            let staged = Staged {
                staged: ArcRwSignal::new(None),
                base: ArcRwSignal::new(None),
                on: ArcRwSignal::new(None),
                system: ArcRwSignal::new(String::new()),
            };
            all.update(|m| {
                m.insert(key, staged.clone());
            });
            staged
        }
    };
    Slot {
        staged: staged.staged.into(),
        base: staged.base.into(),
        on: staged.on.into(),
        system: staged.system.into(),
    }
}

/// How many changes are staged and not saved for `profile` of the source set `set`.
fn unsaved(set: &str, profile: &str) -> usize {
    let all = STAGED.with(Clone::clone);
    let key = (set.to_string(), profile.to_string());
    all.with(|m| m.get(&key).cloned()).map_or(0, |s| {
        changes(&s.base.get(), &s.staged.get(), &s.system.get())
    })
}

/// How many changes `staged` holds against `base`, the version it was staged on, for `system`.
fn changes(
    base: &Option<ProfileVersion>,
    staged: &Option<SelectionProfile>,
    system: &str,
) -> usize {
    match (base, staged) {
        (Some(base), Some(staged)) => staged_changes(&base.profile, staged, system),
        _ => 0,
    }
}

impl Slot {
    /// How many changes are staged and not saved.
    pub fn changes(&self) -> usize {
        changes(&self.base.get(), &self.staged.get(), &self.system.get())
    }
}

/// Whether any profile of any source set holds staged changes not saved.
fn any_unsaved() -> bool {
    let all = STAGED.with(Clone::clone);
    all.with_untracked(|m| {
        m.values().any(|s| {
            changes(
                &s.base.get_untracked(),
                &s.staged.get_untracked(),
                &s.system.get_untracked(),
            ) > 0
        })
    })
}

thread_local! {
    static GUARDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A reload or a closed tab would drop staged choices: from the first time the stage opens, the browser asks first
/// while any are unsaved, wherever you are in the workbench. Registered once, and never removed, as the choices
/// outlive the stage.
fn guard_unload() {
    if GUARDED.with(|g| g.replace(true)) {
        return;
    }
    let _ = window_event_listener(leptos::ev::beforeunload, |ev| {
        if any_unsaved() {
            ev.prevent_default();
        }
    });
}

#[component]
pub fn Pane(cx: SystemContext) -> impl IntoView {
    guard_unload();
    let tab = use_tab_keyed(PROFILE_KEY);
    let path = use_location().pathname;
    let query = use_query_map();
    let now = Memo::new(move |_| {
        let wanted = tab.current();
        cx.facts
            .with(|f| f.as_ref().map(|f| shown(f, wanted.as_deref())))
    });
    let choices =
        Memo::new(move |_| now.with(|n| n.as_ref().map(|(c, _)| c.clone()).unwrap_or_default()));
    // What the body shows, by identity: a reload that leaves it the same keeps the list, its open row and checks.
    let key = Memo::new(move |_| now.with(|n| n.as_ref().map(|(_, s)| s.key())));
    // Checked game groups belong to the Selection shown: once another shows, they are cleared.
    let (list_query, set_list_query) = use_list_query();
    Effect::new(move |before: Option<Option<ShownKey>>| {
        let shown = key.get();
        if let Some(Some(before)) = before
            && shown.as_ref() != Some(&before)
        {
            let mut q = list_query.get_untracked();
            if q.checked != Default::default() {
                q.checked = Default::default();
                set_list_query.run(q);
            }
        }
        shown
    });
    let record = move || {
        now.with_untracked(|n| match n.as_ref().map(|(_, s)| s) {
            Some(Shown::Selection(s)) => Some((**s).clone()),
            _ => None,
        })
    };
    // The profile shown, and its editor's link, scoped to the system it files choices under.
    let profile = Memo::new(move |_| now.with(|n| n.as_ref().and_then(|(_, s)| s.profile_link())));
    let previewing = RwSignal::new(false);
    let tabs = Signal::derive(move || {
        choices.with(|choices| {
            let open = profile.with(|p| p.as_ref().map(|(name, _)| name.clone()));
            choices
                .iter()
                .map(|c| {
                    let label = if unsaved(&cx.name(), &c.name) > 0 {
                        format!("{}, unsaved", c.name)
                    } else {
                        c.name.clone()
                    };
                    let href = query.with(|q| {
                        let pairs = q.latest_values().map(|(k, v)| (k.as_ref(), v));
                        profile_href(&path.get(), pairs, profile_tab(choices, &c.name))
                    });
                    Tab::new(href, label, open.as_deref() == Some(c.name.as_str()))
                        .status((c.unresolved > 0).then_some(GroupStatus::Unresolved))
                })
                .collect::<Vec<_>>()
        })
    });
    let title = move || {
        now.with(|n| match n.as_ref().map(|(_, s)| s) {
            Some(Shown::Selection(s)) => format!("Selection #{}", s.id),
            _ => "Selection".to_string(),
        })
    };
    view! {
        <header class="stage-head">
            <h2>{title}</h2>
            {move || profile.get().map(|(name, href)| {
                view! {
                    <span class="sum">
                        "Profile " <A href=href.clone()>{name.clone()}</A>
                        {move || now.with(|n| match n.as_ref().map(|(_, s)| s) {
                            Some(Shown::Selection(s)) => format!(" version {}.", s.profile.version),
                            _ => ".".to_string(),
                        })}
                    </span>
                }
            })}
            <div class="right">
                {move || profile.get().map(|(_, href)| view! {
                    <A href=href attr:class="button">
                        "Edit the selection profile"
                    </A>
                })}
                <button type="button" on:click=move |_| previewing.set(true)>
                    "Preview another"
                </button>
            </div>
        </header>
        <Show when=move || choices.with(|c| c.len() > 1)>
            <Tabs label="Selection profiles of this system" tabs />
        </Show>
        {move || match key.get() {
            None => ().into_any(),
            Some(ShownKey::NoFolder) => view! {
                <NextAction line="No library folder is made from this source set yet, so make one to choose its \
                    selection profile, or preview a profile, which needs neither a folder nor an audit."
                    .to_string()>
                    <A href=new_library_href(&cx.name()) attr:class="button primary">"New library folder"</A>
                    <button type="button" on:click=move |_| previewing.set(true)>"Preview a selection"</button>
                </NextAction>
            }
            .into_any(),
            _ => match record() {
                Some(record) => view! { <SelectionBody cx record /> }.into_any(),
                None => match profile.get_untracked() {
                    Some((name, _)) => view! { <NoSelection cx profile=name /> }.into_any(),
                    None => ().into_any(),
                },
            },
        }}
        <Every cx />
        <Drawer open=previewing title="Preview a selection">
            // Mounted as it opens, so each opening starts afresh.
            {move || previewing.get().then(|| view! {
                <SelectionForm profile=None source_set=Some(cx.name()) />
            })}
        </Drawer>
    }
}

/// A profile a folder uses that has no Selection yet: make one.
#[component]
fn NoSelection(cx: SystemContext, profile: String) -> impl IntoView {
    let label = format!("Make a selection with {profile}");
    view! {
        <NextAction line=format!(
            "No selection is made with {profile} yet, so make one to see which version of each game group it keeps.",
        )>
            <MakeSelection cx profile label primary=true />
        </NextAction>
    }
}

/// A button that makes a Selection of the system with `profile`'s newest version; its job shows under the page's head.
#[component]
fn MakeSelection(
    cx: SystemContext,
    profile: String,
    #[prop(into)] label: String,
    #[prop(optional)] primary: bool,
) -> impl IntoView {
    let busy = RwSignal::new(false);
    let profile = StoredValue::new(profile);
    let make = move |_| {
        let request = StartSelection {
            source_set: cx.name(),
            revision: None,
            profile: profile.get_value(),
            version: None,
        };
        busy.set(true);
        cx.reports.clear();
        leptos::task::spawn_local(async move {
            let started = api::post::<_, Job>("/selections", &request).await;
            busy.set(false);
            cx.reports.started(started, "Couldn't make a selection");
        });
    };
    view! {
        <button type="button" class:primary=primary disabled=move || busy.get() on:click=make>
            {label}
        </button>
    }
}

/// The shown Selection: its game groups, your staged choices, and what it was made of.
#[component]
fn SelectionBody(cx: SystemContext, record: SelectionRecord) -> impl IntoView {
    let id = record.id;
    let pruned = record.pruned;
    let slot = slot(&record.source_set, &record.profile.name);
    slot.system.set(record.system.clone());
    let data =
        LocalResource::new(move || async move { if pruned { None } else { Some(load(id).await) } });
    let version_path = format!(
        "/profiles/{}/versions/{}",
        api::segment(&record.profile.name),
        record.profile.version
    );
    let saved = LocalResource::new(move || {
        let path = version_path.clone();
        async move { api::get::<ProfileVersion>(&path).await }
    });
    let loaded_version = Memo::new(move |_| saved.get().and_then(Result::ok));
    let shown_on = StoredValue::new(DraftOn::of(&record));
    // Seed the slot from this Selection, unless that would drop choices staged on another version or DAT revision.
    Effect::new(move || {
        let Some(loaded) = loaded_version.get() else {
            return;
        };
        let shown = shown_on.get_value();
        let unsaved = untrack(|| slot.changes());
        let lost = if unsaved == 0 {
            0
        } else {
            slot.staged.with_untracked(|staged| {
                staged.as_ref().map_or(0, |staged| {
                    slot.system
                        .with_untracked(|system| staged_changes(&loaded.profile, staged, system))
                })
            })
        };
        match reseed(slot.on.get_untracked().as_ref(), unsaved, lost, &shown) {
            Reseed::Seed => {
                slot.staged.set(Some(loaded.profile.clone()));
                slot.base.set(Some(loaded));
                slot.on.set(Some(shown));
            }
            Reseed::Keep => slot.on.set(Some(shown)),
            Reseed::Hold => {}
        }
    });
    // Held: staged on another version or DAT revision, so read-only here until staged on this Selection.
    let held = Memo::new(move |_| {
        let on = slot.on.get()?;
        let shown = shown_on.get_value();
        let changes = slot.changes();
        (!on.same_ground(&shown) && changes > 0).then(|| held_notice(&on, &shown, changes))
    });
    let is_held = Signal::derive(move || held.with(Option::is_some));
    let stage_here = move |_| {
        let Some(loaded) = loaded_version.get_untracked() else {
            return;
        };
        let restaged = slot.base.with_untracked(|base| {
            slot.staged.with_untracked(|staged| match (base, staged) {
                (Some(base), Some(staged)) => restage(&base.profile, staged, &loaded.profile),
                _ => loaded.profile.clone(),
            })
        });
        slot.staged.set(Some(restaged));
        slot.base.set(Some(loaded));
        slot.on.set(Some(shown_on.get_value()));
    };
    let discard_held = move |_| {
        if let Some(loaded) = loaded_version.get_untracked() {
            slot.staged.set(Some(loaded.profile.clone()));
            slot.base.set(Some(loaded));
            slot.on.set(Some(shown_on.get_value()));
        }
    };

    let revision = StoredValue::new(record.dat_revision_sha256.clone());
    let exporting = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let export = move |file: &'static str| {
        let name = cx.name();
        move |chosen: Selected<GroupItem>| {
            let games = export_games(chosen.rows.iter().map(|r| r.kept.as_slice()));
            let path = set_model::api_path(&name, Some(file));
            exporting.set(true);
            problem.set(None);
            leptos::task::spawn_local(async move {
                let saved = api::download(&path, &ExportGames { games }, attachment_name).await;
                exporting.set(false);
                if let Err(message) = saved {
                    problem.set(Some(format!(
                        "Couldn't export the game groups you checked: {message}"
                    )));
                }
            });
        }
    };
    let refusal = move |rows: &[GroupItem]| {
        let latest = cx.facts.with_untracked(|f| {
            f.as_ref()
                .and_then(|f| f.summary.latest.as_ref())
                .map(|a| a.dat_revision_sha256.clone())
        });
        export_refusal(
            latest.as_deref(),
            &revision.get_value(),
            rows.iter().any(|r| !r.kept.is_empty()),
        )
        .map(str::to_string)
    };
    let held_while = Signal::derive(move || exporting.get());
    let actions = move || {
        vec![
            ToolAction::checked(Glyph::Download, "Export as a fixdat", export("fixdat"))
                .refused_when(refusal)
                .held_while(held_while),
            ToolAction::checked(Glyph::Download, "Export as CSV", export("have-miss.csv"))
                .refused_when(refusal)
                .held_while(held_while),
        ]
    };

    let audit_outcome = RwSignal::new(None::<Result<Job, String>>);
    let reaudit = ReAudit::new(
        record.source_set.clone(),
        record.dat_revision_sha256.clone(),
        audit_outcome,
    );
    let facts = selection_facts(record.clone());
    let record = StoredValue::new(record);
    view! {
        <NewerVersion record=record.get_value() />
        {move || held.get().map(|line| view! {
            <Message kind=MessageKind::NOTICE>
                <p>{line}</p>
                <div class="actions">
                    <button type="button" on:click=stage_here>"Stage them on this selection"</button>
                    <button type="button" on:click=discard_held>"Discard them"</button>
                </div>
            </Message>
        })}
        {pruned.then(|| view! {
            <Message kind=MessageKind::NOTICE live=Live::Off>
                <p>"This selection is pruned: only its summary is kept, so its game groups are gone. Make it \
                    again to choose from them."</p>
                <MakeSelection cx profile=record.get_value().profile.name label="Make this selection again" />
            </Message>
        })}
        {move || problem.get().map(|message| view! { <Problem message /> })}
        {move || match data.get() {
            None => view! { <Loading what="the game groups" /> }.into_any(),
            Some(None) => ().into_any(),
            Some(Some(Err(message))) => view! { <Problem message /> }.into_any(),
            Some(Some(Ok(loaded))) => {
                let audit = loaded.availability.audit;
                let index = loaded.index.clone();
                view! {
                    {audit.is_none().then(|| view! { <NotAudited reaudit /> })}
                    <Groups
                        loaded
                        staged=slot.staged
                        source_set=record.get_value().source_set
                        actions=actions()
                        held=is_held
                    />
                    <StaleGroups index staged=slot.staged held=is_held />
                    <StagedChoices
                        record
                        staged=slot.staged
                        saved=Signal::derive(move || slot.base.get())
                        held=is_held
                    />
                    {audit.map(|audit| view! {
                        <Help summary="Where what you have comes from">
                            <AvailabilitySource audit />
                        </Help>
                    })}
                }
                .into_any()
            }
        }}
        <Help summary="About this selection">
            <p>"What it leaves out stays in your source set."</p>
            {facts}
        </Help>
    }
}

/// Every Selection made of the system, newest first, each a link to its page: earlier ones and previews too.
#[component]
fn Every(cx: SystemContext) -> impl IntoView {
    let rows = last_good_rows(move || {
        cx.facts.with(|f| {
            f.as_ref().map(|f| {
                let mut records = f.selections.clone();
                records.sort_by_key(|r| std::cmp::Reverse(r.id));
                Ok::<_, String>(records.into_iter().map(SelectionLine).collect::<Vec<_>>())
            })
        })
    });
    view! {
        <Show when=move || rows.with(|r| !r.is_empty())>
            <Help summary="Every selection of this system">
                <List
                    id="set-selections"
                    label="Selections"
                    rows
                    scope="selections"
                    empty="No selection made yet."
                    placeholder="Filter by profile"
                    detail=Callback::new(|row: SelectionLine| row.detail())
                />
            </Help>
        </Show>
    }
}

/// A selection made of the source set.
#[derive(Clone, PartialEq)]
struct SelectionLine(SelectionRecord);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectionCol {
    Name,
    Kept,
    Unresolved,
    Made,
}

impl SelectionLine {
    fn detail(&self) -> AnyView {
        let s = &self.0;
        let used = if s.library_folders.is_empty() {
            "A preview: no library folder is built from it.".to_string()
        } else {
            crate::system_model::count(
                s.library_folders.len(),
                "library folder is built from it",
                "library folders are built from it",
            )
        };
        view! {
            <dl class="facts">
                <dt>"Profile"</dt>
                <dd>{format!("{} v{}", s.profile.name, s.profile.version)}</dd>
                <dt>"DAT revision"</dt>
                <dd>{shown_version(&s.dat_revision_version).to_owned()}</dd>
                <dt>"Game groups"</dt>
                <dd>{format!("Keeps {} of {}; {} unresolved", s.summary.kept, s.summary.groups, s.summary.unresolved)}</dd>
                <dt>"Made"</dt>
                <dd>{when(&s.created_at)}</dd>
            </dl>
            <p class="note">{used}</p>
        }
        .into_any()
    }
}

impl ListRow for SelectionLine {
    type Col = SelectionCol;
    const COLUMNS: &'static [SelectionCol] = &[
        SelectionCol::Name,
        SelectionCol::Kept,
        SelectionCol::Unresolved,
        SelectionCol::Made,
    ];

    fn column(col: SelectionCol) -> Column {
        match col {
            SelectionCol::Name => Column::new(
                "name",
                "Selection",
                Width::Flex {
                    min: 14.0,
                    share: 2,
                },
            )
            .sortable(),
            SelectionCol::Kept => Column::new("kept", "Kept", Width::Fixed(6.0))
                .sortable()
                .numeric()
                .hint("How many game groups it keeps a version of"),
            SelectionCol::Unresolved => Column::new("unresolved", "Unresolved", Width::Fixed(7.0))
                .sortable()
                .numeric()
                .hint("How many game groups wait on your choice"),
            SelectionCol::Made => Column::new("made", "Made", Width::Fixed(11.0)).sortable(),
        }
    }

    fn key(&self) -> String {
        self.0.id.to_string()
    }

    fn title(&self) -> String {
        format!(
            "Selection #{}: {} v{}",
            self.0.id, self.0.profile.name, self.0.profile.version
        )
    }

    fn search(&self) -> String {
        self.title()
    }

    fn href(&self) -> Option<String> {
        Some(format!("/selections/{}", self.0.id))
    }

    fn cell(&self, col: SelectionCol) -> AnyView {
        match col {
            SelectionCol::Name => self.title().into_any(),
            SelectionCol::Kept => self.0.summary.kept.into_any(),
            SelectionCol::Unresolved => self.0.summary.unresolved.into_any(),
            SelectionCol::Made => when(&self.0.created_at).into_any(),
        }
    }

    fn compare(&self, other: &Self, col: SelectionCol) -> Ordering {
        match col {
            SelectionCol::Name => self.0.id.cmp(&other.0.id),
            SelectionCol::Kept => self.0.summary.kept.cmp(&other.0.summary.kept),
            SelectionCol::Unresolved => self.0.summary.unresolved.cmp(&other.0.summary.unresolved),
            SelectionCol::Made => self.0.created_at.cmp(&other.0.created_at),
        }
    }
}
