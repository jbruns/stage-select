//! The Roots: the folders the Service works in. You register, edit and unregister them here; each change applies at
//! once, without a restart.

use std::cmp::Ordering;
use std::sync::Arc;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use stage_select_api::permissions::PermissionSettings;
use stage_select_api::roots::{FolderSuggestions, RootEdited, RootKind, RootSpec};
use stage_select_api::settings::{SettingsUpdate, SettingsView};
use stage_select_api::{Root, SourceSetRecord};
use std::collections::BTreeMap;

use crate::api;
use crate::app::Loading;
use crate::model::when;
use crate::parts::choice::Choice;
use crate::parts::folder_picker::{Create, FolderPicker};
use crate::parts::help::Help;
use crate::parts::icon::Glyph;
use crate::parts::legend::{Legend, present};
use crate::parts::list::{
    Clip, Column, Keep, List, ListRow, RowAction, ToolAction, Width, last_good_rows,
};
use crate::parts::message::{Message, MessageKind, Problem, Said};
use crate::parts::overlay::Drawer;
use crate::parts::pending::ActionPending;
use crate::parts::plan::{KindCounts, use_status_filter};
use crate::parts::plan_model::kind_counts;
use crate::parts::status::{Status, StatusBadge, StatusIcon};
use crate::permissions_model::{PolicyDraft, PolicyField};
use crate::roots_model::{
    RootDraft, RootRow, access, ceilings_line, changeable_line, changeable_sets, kind_label,
    kind_note, root_rows, voided_lines,
};
use crate::screens::source_sets::set_href;

/// Where each root's ceilings are set: the job pace, under Operations.
pub(crate) const CEILINGS: &str = "/settings/operations#job-pace";

/// What the drawer shows: a form to register a Root or edit one, or the confirmation to unregister one.
#[derive(Debug, Clone, PartialEq)]
enum Open {
    Register,
    Edit(Root),
    Unregister(Root),
}

impl Open {
    fn title(&self) -> String {
        match self {
            Open::Register => "Register a root".into(),
            Open::Edit(root) => format!("Edit the root {}", root.name),
            Open::Unregister(root) => format!("Unregister the root {}", root.name),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootCol {
    Kind,
    Name,
    Path,
    Access,
    Changeable,
    Changed,
}

impl ListRow for RootRow {
    type Col = RootCol;
    const COLUMNS: &'static [RootCol] = &[
        RootCol::Kind,
        RootCol::Name,
        RootCol::Path,
        RootCol::Access,
        RootCol::Changeable,
        RootCol::Changed,
    ];

    fn column(col: RootCol) -> Column {
        match col {
            RootCol::Kind => Column::new("kind", "Kind", Width::Fixed(3.5))
                .sortable()
                .hint("What the root holds"),
            RootCol::Name => {
                Column::new("name", "Name", Width::Flex { min: 7.0, share: 1 }).sortable()
            }
            RootCol::Path => Column::new(
                "path",
                "Path",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable()
            .hint("Its folder on the service's host"),
            RootCol::Access => Column::new("access", "Access", Width::Fixed(6.5))
                .sortable()
                .hint("Whether Stage Select may write to it"),
            RootCol::Changeable => Column::new("may-change", "May change", Width::Fixed(6.5))
                .sortable()
                .numeric()
                .hint("How many source sets in it Stage Select may change"),
            RootCol::Changed => {
                Column::new("changed", "Changed", Width::Flex { min: 7.0, share: 1 }).sortable()
            }
        }
    }

    fn key(&self) -> String {
        self.root.name.clone()
    }

    fn title(&self) -> String {
        self.root.name.clone()
    }

    fn search(&self) -> String {
        RootRow::search(self)
    }

    fn cell(&self, col: RootCol) -> AnyView {
        let r = &self.root;
        match col {
            RootCol::Kind => view! { <StatusIcon status=r.kind tab_stop=false /> }.into_any(),
            RootCol::Name => view! { <Clip text=r.name.clone() /> }.into_any(),
            RootCol::Path => view! { <Clip text=r.path.clone() /> }.into_any(),
            RootCol::Access => access(r).into_any(),
            RootCol::Changeable => match r.kind {
                RootKind::Sources => self.changeable.len().to_string().into_any(),
                _ => ().into_any(),
            },
            RootCol::Changed => view! { <Clip text=when(&r.updated_at) /> }.into_any(),
        }
    }

    fn compare(&self, other: &Self, col: RootCol) -> Ordering {
        let (a, b) = (&self.root, &other.root);
        match col {
            RootCol::Kind => a.kind.rank().cmp(&b.kind.rank()),
            RootCol::Name => a.name.cmp(&b.name),
            RootCol::Path => a.path.cmp(&b.path),
            RootCol::Access => a.writable.cmp(&b.writable),
            RootCol::Changeable => self.changeable.len().cmp(&other.changeable.len()),
            RootCol::Changed => a.updated_at.cmp(&b.updated_at),
        }
    }
}

/// A row's actions: editing the root, and unregistering it once you confirm.
fn root_actions(row: &RootRow, show: Callback<Open>) -> Vec<RowAction> {
    let (edit, unregister) = (row.root.clone(), row.root.clone());
    vec![
        RowAction::run(
            Glyph::Pencil,
            format!("Edit the root {}", row.root.name),
            move || show.run(Open::Edit(edit.clone())),
        ),
        RowAction::destructive(Glyph::Trash2, "Unregister root", move || {
            show.run(Open::Unregister(unregister.clone()))
        }),
    ]
}

/// The open row: the root's path, kind, access, the source sets in it Stage Select may change, its ceilings and who
/// changed it last.
fn root_detail(row: RootRow) -> AnyView {
    let ceilings = ceilings_line(&row);
    let r = row.root;
    let changeable = (r.kind == RootKind::Sources).then(|| {
        let names = row.changeable;
        view! {
            <dt>"Source sets it may change"</dt>
            <dd>
                {if names.is_empty() {
                    "None".into_any()
                } else {
                    view! { {set_links(&names)} }.into_any()
                }}
            </dd>
        }
    });
    view! {
        <dl class="facts">
            <dt>"Path"</dt>
            <dd><code class="path">{r.path.clone()}</code></dd>
            <dt>"Kind"</dt>
            <dd><StatusBadge status=r.kind /> " " {kind_note(r.kind)}</dd>
            <dt>"Access"</dt>
            <dd>{access(&r)}</dd>
            {changeable}
            <dt>"Ceilings"</dt>
            <dd>{ceilings} " " <A href=CEILINGS>"Set them under Operations"</A></dd>
            <dt>"Changed"</dt>
            <dd>{format!("{}, by {}", when(&r.updated_at), r.updated_by)}</dd>
        </dl>
    }
    .into_any()
}

/// The Roots: a list of every root with a strip of counts by kind that filters it, registering, editing and
/// unregistering each in a drawer, and the permission policy below.
#[component]
pub fn Roots() -> impl IntoView {
    let refresh = RwSignal::new(0u64);
    let roots = LocalResource::new(move || {
        refresh.get();
        api::get::<Vec<Root>>("/roots")
    });
    let sets = LocalResource::new(move || {
        refresh.get();
        api::get::<Vec<SourceSetRecord>>("/source-sets")
    });
    let sets = Signal::derive(move || sets.get().and_then(Result::ok).unwrap_or_default());
    // The Ceilings the Service applies to each root; a root registered since takes its own once they reload.
    let jobs = LocalResource::new(move || {
        refresh.get();
        api::get::<SettingsView>("/settings")
    });
    let ceilings = Signal::derive(move || {
        jobs.get()
            .and_then(Result::ok)
            .map(|s| s.jobs.roots)
    });
    let rows = last_good_rows(move || {
        roots.get().map(|r| {
            r.map(|roots| {
                sets.with(|sets| ceilings.with(|c| root_rows(&roots, sets, c.as_deref())))
            })
        })
    });
    let (only, show_only) = use_status_filter::<RootKind>("kind");
    let counts = Signal::derive(move || rows.with(|r| kind_counts(r.iter().map(|r| r.root.kind))));
    let statuses = Signal::derive(move || present(rows.get().iter().map(|r| r.root.kind)));
    let keep = Signal::derive(move || -> Keep<RootRow> {
        only.get().map(|kind| {
            let keep: Arc<dyn Fn(&RootRow) -> bool + Send + Sync> =
                Arc::new(move |r: &RootRow| r.root.kind == kind);
            keep
        })
    });
    let open = RwSignal::new(None::<Open>);
    let drawer = RwSignal::new(false);
    Effect::new(move || {
        if !drawer.get() {
            open.set(None);
        }
    });
    let show = Callback::new(move |what: Open| {
        open.set(Some(what));
        drawer.set(true);
    });
    let actions = vec![ToolAction::page(
        Glyph::Plus,
        "Register a root",
        move || show.run(Open::Register),
    )];
    // What the last change did, and the approved plans it voided.
    let said = RwSignal::new(None::<(String, Vec<String>)>);
    let done = Callback::new(move |outcome: (String, Vec<String>)| {
        said.set(Some(outcome));
        drawer.set(false);
        refresh.update(|n| *n += 1);
    });
    view! {
        <h1>"Roots"</h1>
        <KindCounts counts active=only on_filter=show_only label="Roots by kind" />
        {move || {
            said.get()
                .map(|(message, voided)| {
                    view! {
                        <Message kind=MessageKind::DONE>{message}</Message>
                        {(!voided.is_empty())
                            .then(|| {
                                view! {
                                    <p>
                                        "It may no longer write where these approved plans would have, so they were voided:"
                                    </p>
                                    <ul>
                                        {voided
                                            .into_iter()
                                            .map(|line| view! { <li>{line}</li> })
                                            .collect_view()}
                                    </ul>
                                }
                            })}
                    }
                })
        }}
        {move || match roots.get() {
            None => view! { <Loading what="roots" /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(_)) => ().into_any(),
        }}
        <List
            id="roots"
            label="Roots"
            rows
            empty="You have no roots yet. Choose Register a root to start."
            placeholder="Filter by name, path, kind or access"
            actions
            row_actions=Callback::new(move |row: RootRow| root_actions(&row, show))
            detail=Callback::new(root_detail)
            keep
            legend=move || view! { <Legend statuses list="roots" /> }
        />
        <Help summary="What a root is">
            <p>
                "A root is a folder the service may work in. Register a root before you register anything in it. Its \
                 kind says what it holds and whether Stage Select may write to it: a source sets root for the \
                 folders that hold your games, read-only but for the source sets you let Stage Select change, and a \
                 play library root for the library folders it builds, writable. A change applies at once, without a \
                 restart."
            </p>
            <p>"You set each root's ceilings under " <A href=CEILINGS>"Operations"</A> "."</p>
        </Help>
        <PolicyForm roots=Signal::derive(move || roots.get().and_then(Result::ok).unwrap_or_default()) />
        <Drawer open=drawer title=Signal::derive(move || open.with(|o| o.as_ref().map(Open::title).unwrap_or_default()))>
            {move || match open.get() {
                Some(Open::Register) => view! { <RootForm was=None done /> }.into_any(),
                Some(Open::Edit(root)) => view! { <RootForm was=Some(root) done /> }.into_any(),
                Some(Open::Unregister(root)) => {
                    view! { <UnregisterRoot root done cancel=move || drawer.set(false) /> }.into_any()
                }
                None => ().into_any(),
            }}
        </Drawer>
    }
}

/// A link to each of the Source Sets `names`, comma-separated.
fn set_links(names: &[String]) -> impl IntoView + use<> {
    names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let href = set_href(name);
            let name = name.clone();
            view! {
                {(i > 0).then_some(", ")}
                <A href=href>{name}</A>
            }
        })
        .collect_view()
}

/// The form to register a Root, or to edit `was`. `draft` holds the form as typed, when the page fills it in too.
#[component]
pub(crate) fn RootForm(
    was: Option<Root>,
    done: Callback<(String, Vec<String>)>,
    #[prop(optional)] draft: Option<RwSignal<RootDraft>>,
) -> impl IntoView {
    let draft =
        draft.unwrap_or_else(|| RwSignal::new(was.as_ref().map(RootDraft::of).unwrap_or_default()));
    let suggested = LocalResource::new(|| api::get::<FolderSuggestions>("/folder-suggestions"));
    let editing = was.is_some();
    // The source sets an edited sources root holds that Stage Select may change: each switches its own.
    let holder = was
        .as_ref()
        .filter(|r| r.kind == RootKind::Sources)
        .map(|r| r.name.clone());
    let sets = LocalResource::new(move || {
        let holder = holder.clone();
        async move {
            match holder {
                Some(root) => api::get::<Vec<SourceSetRecord>>("/source-sets")
                    .await
                    .ok()
                    .map(|sets| changeable_sets(&root, &sets)),
                None => None,
            }
        }
    });
    let changeable = Signal::derive(move || sets.get().flatten());
    let was = StoredValue::new(was);
    let problem = RwSignal::new(None::<String>);
    let request = Action::new_local(move |spec: &RootSpec| {
        let (spec, editing) = (spec.clone(), editing);
        async move {
            if editing {
                let path = format!("/roots/{}", api::segment(&spec.name));
                api::put::<_, RootEdited>(&path, &spec).await.map(|edited| {
                    (
                        format!("Saved the root {}.", edited.root.name),
                        voided_lines(&edited.voided),
                    )
                })
            } else {
                api::post::<_, Root>("/roots", &spec)
                    .await
                    .map(|root| (format!("Registered the root {}.", root.name), Vec::new()))
            }
        }
    });
    // The effect goes with the form: once the form is gone, an answer still on its way calls no one.
    Effect::new(move || {
        if let Some(Ok(outcome)) = request.value().get() {
            done.run(outcome);
        }
    });
    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        match was.with_value(|w| draft.with_untracked(|d| d.spec(w.as_ref()))) {
            Ok(spec) => {
                problem.set(None);
                request.dispatch_local(spec);
            }
            Err(message) => {
                request.clear();
                problem.set(Some(message));
            }
        }
    };
    let kind_choice = move |kind: RootKind| {
        view! {
            <Choice
                radio="root-kind"
                checked=Signal::derive(move || draft.with(|d| d.kind == kind))
                on_change=Callback::new(move |_| draft.update(|d| d.kind = kind))
                note=move || kind_note(kind)
            >
                {kind_label(kind)}
            </Choice>
        }
    };
    view! {
        <ActionPending
            action=request
            status=if editing { "Saving the root…" } else { "Registering the root…" }
        >
        <form class="form" on:submit=save>
            <label class="stacked" for="root-name">"Name"</label>
            <input
                id="root-name"
                type="text"
                disabled=editing
                prop:value=move || draft.with(|d| d.name.clone())
                on:input=move |ev| {
                    let value = event_target_value(&ev);
                    draft.update(|d| d.name = value);
                }
            />
            {editing.then(|| view! {
                <p class="note small">"A root's name can't change: what is registered in it refers to it by name."</p>
            })}
            <div class="path-group">
                <label for="root-path">"Path"</label>
                <div class="path-field">
                    <input
                        id="root-path"
                        type="text"
                        class="wide"
                        placeholder="/srv/roms"
                        list="root-path-suggestions"
                        prop:value=move || draft.with(|d| d.path.clone())
                        on:input=move |ev| {
                            let value = event_target_value(&ev);
                            draft.update(|d| d.path = value);
                        }
                    />
                    <FolderPicker
                        field="the root's path"
                        value=Signal::derive(move || draft.with(|d| d.path.clone()))
                        on_choose=move |path: String| draft.update(|d| d.choose_path(path))
                        create=(!editing).then(|| Create {
                            label: "Create this folder",
                            run: Callback::new(move |path: String| draft.update(|d| {
                                d.choose_path(path);
                                d.create = true;
                            })),
                        })
                    />
                </div>
            </div>
            {if editing {
                view! { <p class="note small">"The folder must already exist on the service's host."</p> }.into_any()
            } else {
                view! {
                    <Choice
                        checked=Signal::derive(move || draft.with(|d| d.create))
                        on_change=Callback::new(move |on| draft.update(|d| d.create = on))
                        note=|| "If the folder doesn't exist yet, Stage Select creates it, and any missing folders above it, as the service's user."
                    >
                        "Create this folder"
                    </Choice>
                }
                .into_any()
            }}
            <fieldset>
                <legend>"Kind"</legend>
                {RootKind::ALL.into_iter().map(kind_choice).collect_view()}
            </fieldset>
            {move || changeable.get().map(|names| view! {
                <p class="note small">
                    {changeable_line(names.len())}
                    " "
                    {set_links(&names)}
                </p>
                <p class="note small">
                    "You let Stage Select change a source set, or stop it, on the source set's overview."
                </p>
            })}
            {editing.then(|| view! {
                <p class="note small">
                    "You can change its kind only while nothing is registered in it, and its path only while no job runs on it and no approved plan writes to it."
                </p>
            })}
            <button type="submit" class="primary" disabled=request.pending()>
                {if editing { "Save the root" } else { "Register the root" }}
            </button>
        </form>
        </ActionPending>
        <datalist id="root-path-suggestions">
            {move || {
                suggested
                    .get()
                    .and_then(Result::ok)
                    .map(|s| {
                        s.folders
                            .into_iter()
                            .map(|f| view! { <option value=f.path></option> })
                            .collect_view()
                    })
            }}
        </datalist>
        {move || problem.get().map(|message| view! { <Problem message /> })}
    }
}

/// The confirmation to unregister `root`. The Service refuses while anything is registered in it, and says what.
#[component]
fn UnregisterRoot(
    root: Root,
    done: Callback<(String, Vec<String>)>,
    cancel: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let request = Action::new_local(|name: &String| {
        let name = name.clone();
        async move {
            let path = format!("/roots/{}/unregistration", api::segment(&name));
            api::post_empty(&path, &())
                .await
                .map(|()| (format!("Unregistered the root {name}."), Vec::new()))
        }
    });
    // As in `RootForm`: the effect goes with the confirmation, so a late answer calls no one.
    Effect::new(move || {
        if let Some(Ok(outcome)) = request.value().get() {
            done.run(outcome);
        }
    });
    let name = StoredValue::new(root.name.clone());
    let unregister = move |_| {
        request.dispatch_local(name.get_value());
    };
    view! {
        <ActionPending action=request status="Unregistering the root…">
        <p>
            {format!(
                "Unregister the root {}? Its files stay where they are, and the service no longer reads or writes there. You can't unregister it while anything is registered in it, it holds kept files you can still delete, or work that hasn't finished uses it.",
                root.name
            )}
        </p>
        <div class="form">
            <button type="button" class="primary" disabled=request.pending() on:click=unregister>
                "Unregister"
            </button>
            <button type="button" on:click=move |_| cancel()>"Cancel"</button>
        </div>
        </ActionPending>
    }
}

/// Which policy a row of the permission policy's table sets: every root's, or one root's own.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PolicyRow {
    Every,
    Root(String),
}

impl PolicyRow {
    /// What the row sets, as its fields' labels name it.
    fn name(&self) -> String {
        match self {
            PolicyRow::Every => "every root".into(),
            PolicyRow::Root(name) => name.clone(),
        }
    }
}

/// The permission policy: one for every root, and each root's own in its place, as typed.
#[derive(Debug, Clone, Default, PartialEq)]
struct PolicyDrafts {
    every: PolicyDraft,
    roots: BTreeMap<String, PolicyDraft>,
}

impl PolicyDrafts {
    /// The saved settings, as the form shows them.
    fn of(settings: &PermissionSettings) -> PolicyDrafts {
        PolicyDrafts {
            every: PolicyDraft::of(settings.global),
            roots: settings
                .roots
                .iter()
                .map(|(name, p)| (name.clone(), PolicyDraft::of(Some(*p))))
                .collect(),
        }
    }

    /// What `row` sets, as typed; empty when nothing is.
    fn get(&self, row: &PolicyRow) -> PolicyDraft {
        match row {
            PolicyRow::Every => self.every.clone(),
            PolicyRow::Root(name) => self.roots.get(name).cloned().unwrap_or_default(),
        }
    }

    /// What `row` sets, to type into.
    fn get_mut(&mut self, row: &PolicyRow) -> &mut PolicyDraft {
        match row {
            PolicyRow::Every => &mut self.every,
            PolicyRow::Root(name) => self.roots.entry(name.clone()).or_default(),
        }
    }

    /// The settings typed for every root and for each of `shown`, or what is wrong with them. A root's own policy
    /// that the form doesn't show, as one unregistered since it loaded, is never saved.
    fn read(&self, shown: &[String]) -> Result<PermissionSettings, String> {
        let mut roots = BTreeMap::new();
        for (name, draft) in self.roots.iter().filter(|(name, _)| shown.contains(name)) {
            if let Some(policy) = draft.read(name)? {
                roots.insert(name.clone(), policy);
            }
        }
        Ok(PermissionSettings {
            global: self.every.read("every root")?,
            roots,
        })
    }
}

/// The permission policy's form: the mode and group you want for files and folders, for every root and each root's
/// own in its place.
#[component]
fn PolicyForm(roots: Signal<Vec<Root>>) -> impl IntoView {
    let settings = LocalResource::new(|| api::get::<SettingsView>("/settings"));
    let draft = RwSignal::new(PolicyDrafts::default());
    // Whether `draft` holds the saved policy: until it does, the form would show it empty, and saving that would clear
    // it.
    let loaded = RwSignal::new(false);
    Effect::new(move || {
        if let Some(Ok(settings)) = settings.get() {
            draft.set(PolicyDrafts::of(&settings.permissions));
            loaded.set(true);
        }
    });
    let said = RwSignal::new(None::<Result<String, String>>);
    let save = move |_| {
        if !loaded.get_untracked() {
            return;
        }
        let shown: Vec<String> =
            roots.with_untracked(|r| r.iter().map(|r| r.name.clone()).collect());
        let permissions = match draft.with_untracked(|d| d.read(&shown)) {
            Ok(p) => p,
            Err(problem) => {
                said.set(Some(Err(problem)));
                return;
            }
        };
        let update = SettingsUpdate {
            permissions: Some(permissions),
            ..Default::default()
        };
        leptos::task::spawn_local(async move {
            said.set(Some(
                match api::patch::<_, SettingsView>("/settings", &update).await {
                    Ok(now) => {
                        draft.set(PolicyDrafts::of(&now.permissions));
                        Ok("Saved the permission policy. Check a folder to compare it.".into())
                    }
                    Err(problem) => Err(format!("Couldn't save the permission policy: {problem}")),
                },
            ));
        });
    };
    let field = move |row: PolicyRow, which: PolicyField| {
        let row = StoredValue::new(row);
        let (label, placeholder) = (which.label(), which.placeholder());
        view! {
            <input
                type="text"
                inputmode="numeric"
                size="6"
                aria-label=move || format!("{}: {label}", row.with_value(PolicyRow::name))
                placeholder=placeholder
                prop:value=move || draft.with(|d| which.of(&d.get(&row.get_value())).clone())
                on:input=move |ev| {
                    let value = event_target_value(&ev);
                    draft.update(|d| *which.of_mut(d.get_mut(&row.get_value())) = value);
                }
            />
        }
    };
    let row = move |row: PolicyRow, label: String| {
        view! {
            <tr>
                <th scope="row">{label}</th>
                <td>{field(row.clone(), PolicyField::FileMode)}</td>
                <td>{field(row.clone(), PolicyField::FolderMode)}</td>
                <td>{field(row, PolicyField::Group)}</td>
            </tr>
        }
    };
    let form = move || match settings.get() {
        Some(Err(message)) => view! {
            <Problem message=format!("Couldn't load the permission policy, so you can't change it here: {message}") />
        }
        .into_any(),
        _ if !loaded.get() => view! { <Loading what="the permission policy" /> }.into_any(),
        _ => view! {
        <div class="table-scroll">
            <table aria-label="Permission policy">
                <thead>
                    <tr>
                        <th scope="col"><span class="label">"Root"</span></th>
                        <th scope="col"><span class="label">"File mode"</span></th>
                        <th scope="col"><span class="label">"Folder mode"</span></th>
                        <th scope="col"><span class="label">"Group"</span></th>
                    </tr>
                </thead>
                <tbody>
                    {row(PolicyRow::Every, "Every root".into())}
                    {move || {
                        roots
                            .get()
                            .into_iter()
                            .map(|root| row(PolicyRow::Root(root.name.clone()), root.name))
                            .collect_view()
                    }}
                </tbody>
            </table>
        </div>
        <div class="actions">
            <button type="button" on:click=save>"Save the permission policy"</button>
        </div>
        }
        .into_any(),
    };
    view! {
        <h2 id="permission-policy">"Permission policy"</h2>
        {form}
        <Said said />
        <Help summary="Leave a root's policy empty to use every root's, and every root's empty to keep the host's defaults.">
            <p>
                "Stage Select gives every file and folder it writes your policy's mode, and its group when you give one by number, as id -g shows it. A folder mode such as 2770 includes setgid, so new files take the folder's group."
            </p>
            <p>
                "Each check of a source set or library folder compares what it sees with your policy, and its Permissions tab lists what differs. That never makes a source set stale or a library folder drift. Stage Select restores what it owns through a plan you approve, changes a group only to one it is in, and for the rest gives you the command to run on the host. A source set it may not change is only reported."
            </p>
        </Help>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stage_select_api::permissions::{Mode, PermissionPolicy};

    #[test]
    fn the_columns_fit_the_list_budget() {
        let widths: Vec<crate::parts::list::Width> = RootRow::COLUMNS
            .iter()
            .map(|&c| RootRow::column(c).width)
            .collect();
        let (_, min) = crate::parts::list_model::template(2.5, &widths, 2.25);
        assert!(min <= 50.0, "{min}rem");
    }

    #[test]
    fn the_policy_form_saves_a_policy_only_for_a_root_it_shows() {
        let policy = PermissionPolicy {
            file_mode: Mode(0o660),
            folder_mode: Mode(0o2770),
            group: None,
        };
        let saved = PermissionSettings {
            global: None,
            roots: [("gone".to_owned(), policy), ("sets".to_owned(), policy)].into(),
        };

        let read = PolicyDrafts::of(&saved).read(&["sets".to_owned()]).unwrap();

        assert_eq!(read.roots.keys().collect::<Vec<_>>(), ["sets"]);
    }
}
