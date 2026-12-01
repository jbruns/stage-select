//! The list every list screen uses: a toolbar of actions over a filterable, sortable, virtualized grid of keyed rows
//! with a checkbox column and quick actions, a legend strip under it, and the open row's detail beside it (in a
//! drawer on a narrow screen). Its filter, sort, checked rows and open row live in the URL (`parts::url_state`).
//! The pure logic is in `parts::list_model`.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::sync::Arc;

use leptos::html;
use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use leptos_router::hooks::{use_location, use_query_map};
use leptos_use::{UseElementSizeReturn, use_element_size, use_media_query};
use wasm_bindgen::JsCast;

use super::icon::{Glyph, IconButton, LabelledIcon, Svg};
use super::layout::DetailPane;
pub use super::list_model::Width;
use super::list_model::{self as model, Checked, Step};
use super::overlay::{Drawer, Menu, MenuItem, Tooltip};
use super::url_state::{
    ListQuery, edited, open_edit, query_string, use_list_query_in, use_query_edit,
};

/// Every row is this tall, here and in the stylesheet (`--table-row-min-height`).
pub const ROW_HEIGHT: f64 = 40.0;
/// Below this width the open row's detail is a drawer over the list rather than a pane beside it.
pub const NARROW: &str = "(max-width: 68.75rem)";
const OVERSCAN: usize = 8;
const CHECK_REM: f32 = 2.5;
const ACTION_REM: f32 = 2.25;
const TOOLBAR_GAP: f64 = 8.0;
const MORE_WIDTH: f64 = 48.0;

/// How a list shows one column.
#[derive(Debug, Clone, Copy)]
pub struct Column {
    /// Names the column in the URL's `sort`.
    pub id: &'static str,
    pub header: &'static str,
    pub width: Width,
    pub sortable: bool,
    /// Right-aligned, in the data font.
    pub numeric: bool,
    /// The header's tooltip, saying what the column holds.
    pub hint: Option<&'static str>,
}

impl Column {
    pub const fn new(id: &'static str, header: &'static str, width: Width) -> Self {
        Column {
            id,
            header,
            width,
            sortable: false,
            numeric: false,
            hint: None,
        }
    }

    pub const fn sortable(mut self) -> Self {
        self.sortable = true;
        self
    }

    pub const fn numeric(mut self) -> Self {
        self.numeric = true;
        self
    }

    pub const fn hint(mut self, hint: &'static str) -> Self {
        self.hint = Some(hint);
        self
    }
}

/// A row type a `List` shows.
pub trait ListRow: Clone + PartialEq + Send + Sync + 'static {
    type Col: Copy + Eq + Send + Sync + 'static;
    const COLUMNS: &'static [Self::Col];
    fn column(col: Self::Col) -> Column;
    /// Identifies the row in the URL (`row`, `sel`) and keys its view: stable across reloads, unique in the list.
    fn key(&self) -> String;
    /// Names the row: the detail's title, and the checkbox's and actions' accessible names.
    fn title(&self) -> String;
    /// The text the filter matches, case aside.
    fn search(&self) -> String;
    fn cell(&self, col: Self::Col) -> AnyView;
    /// The order of two rows by a sortable column.
    fn compare(&self, _other: &Self, _col: Self::Col) -> Ordering {
        Ordering::Equal
    }
    /// The row's own page, where it has one: the detail links to it as "Open".
    fn href(&self) -> Option<String> {
        None
    }
}

/// What a row or toolbar action does: go to a page, run, download a file, or nothing, its label saying why.
#[derive(Clone)]
pub enum Act {
    Go(String),
    Run(Callback<()>),
    /// Downloads the file at this URL, outside the workbench's routes.
    Download(String),
    /// Shown, but disabled.
    Unavailable,
}

/// An action on one row: the first `quick` of a row's actions are icons at the row's end, shown on hover or when the
/// row has the keyboard cursor, and the rest are under ⋯. A destructive action is never an icon: it and every action
/// after it stay under ⋯. The detail shows them all, labelled.
#[derive(Clone)]
pub struct RowAction {
    pub glyph: Glyph,
    pub label: String,
    pub act: Act,
    /// Labelled only, under ⋯ and in the detail, never a quick icon.
    pub destructive: bool,
}

impl RowAction {
    pub fn go(glyph: Glyph, label: impl Into<String>, href: impl Into<String>) -> Self {
        RowAction {
            glyph,
            label: label.into(),
            act: Act::Go(href.into()),
            destructive: false,
        }
    }

    pub fn run(
        glyph: Glyph,
        label: impl Into<String>,
        run: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        RowAction {
            glyph,
            label: label.into(),
            act: Act::Run(Callback::new(move |()| run())),
            destructive: false,
        }
    }

    /// Downloads the file at `url`, an API URL (`api::url`).
    pub fn download(glyph: Glyph, label: impl Into<String>, url: impl Into<String>) -> Self {
        RowAction {
            glyph,
            label: label.into(),
            act: Act::Download(url.into()),
            destructive: false,
        }
    }

    /// An action that can't be taken now: `label` says why.
    pub fn unavailable(glyph: Glyph, label: impl Into<String>) -> Self {
        RowAction {
            glyph,
            label: label.into(),
            act: Act::Unavailable,
            destructive: false,
        }
    }

    /// An action that removes something, run only through a confirmation `run` opens; never a quick icon.
    pub fn destructive(
        glyph: Glyph,
        label: impl Into<String>,
        run: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        RowAction {
            destructive: true,
            ..RowAction::run(glyph, label, run)
        }
    }
}

/// How many of `actions` lead as quick icons: up to `quick`, stopping at the first destructive one.
fn quick_count(actions: &[RowAction], quick: usize) -> usize {
    actions
        .iter()
        .take(quick)
        .take_while(|a| !a.destructive)
        .count()
}

/// The checked rows a toolbar action acts on.
#[derive(Clone)]
pub struct Selected<T> {
    /// The checked rows in the list, in list order.
    pub rows: Vec<T>,
    /// With every row matching the filter checked: the filter, so an action on the Service can apply to every match.
    pub matching: Option<String>,
    /// With `matching`, the keys of the rows unchecked since.
    pub left_out: Vec<String>,
}

#[derive(Clone)]
enum ToolRun<T: 'static> {
    Page(Callback<()>),
    Checked(Callback<Selected<T>>),
}

/// Why an action is refused for the rows checked, or nothing when it isn't.
type Refuse<T> = Arc<dyn Fn(&[T]) -> Option<String> + Send + Sync>;

/// An action, an icon with its label: for the page, a toolbar button, whose buttons that don't fit go under the
/// toolbar's ⋯; or for the checked rows, a button in the list's selection bar, shown once a row is checked. Either may
/// be refused with its reason (`refused_when`): it stays in view, disabled, and its tooltip says why.
#[derive(Clone)]
pub struct ToolAction<T: 'static> {
    glyph: Glyph,
    label: String,
    run: ToolRun<T>,
    /// While true, the action is disabled.
    held: Option<Signal<bool>>,
    refuse: Option<Refuse<T>>,
}

impl<T: Clone + Send + Sync + 'static> ToolAction<T> {
    pub fn page(
        glyph: Glyph,
        label: impl Into<String>,
        run: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        ToolAction {
            glyph,
            label: label.into(),
            run: ToolRun::Page(Callback::new(move |()| run())),
            held: None,
            refuse: None,
        }
    }

    pub fn checked(
        glyph: Glyph,
        label: impl Into<String>,
        run: impl Fn(Selected<T>) + Send + Sync + 'static,
    ) -> Self {
        ToolAction {
            glyph,
            label: label.into(),
            run: ToolRun::Checked(Callback::new(run)),
            held: None,
            refuse: None,
        }
    }

    /// Disables the action while `held` is true, such as while what it changes is being approved.
    pub fn held_while(mut self, held: Signal<bool>) -> Self {
        self.held = Some(held);
        self
    }

    /// Refuses the action while `why`, given the rows checked (in list order, none for a page action with nothing
    /// checked), gives a reason: the action stays in view, disabled, and says why. It may read signals, such as the
    /// list's own filters.
    pub fn refused_when(
        mut self,
        why: impl Fn(&[T]) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.refuse = Some(Arc::new(why));
        self
    }

    fn is_held(&self) -> bool {
        self.held.is_some_and(|h| h.get())
    }

    /// Whether it acts on the checked rows, and so sits in the selection bar.
    fn on_checked(&self) -> bool {
        matches!(self.run, ToolRun::Checked(_))
    }

    /// Why it can't be taken now with `checked` rows checked, `rows` being those rows; nothing when it can.
    fn why(&self, checked: usize, rows: &[T]) -> Option<String> {
        model::refusal(
            self.on_checked(),
            checked,
            self.is_held(),
            self.refuse.as_ref().and_then(|r| r(rows)),
        )
    }
}

/// The rows the selection `c` checks: every row shown but those unchecked since, with every match checked; else the
/// rows its keys list, in list order.
fn picked<T: Clone>(
    c: &model::Selection,
    rows: &[T],
    keys: &[String],
    shown: &[u32],
    order: &[u32],
) -> Vec<T> {
    if c.matching {
        shown
            .iter()
            .map(|&i| i as usize)
            .filter(|&i| !c.keys.contains(&keys[i]))
            .map(|i| rows[i].clone())
            .collect()
    } else {
        order
            .iter()
            .map(|&i| i as usize)
            .filter(|&i| c.keys.contains(&keys[i]))
            .map(|i| rows[i].clone())
            .collect()
    }
}

/// A screen's own narrowing of a list beside its filter text, such as a status chosen from a `<select>`.
pub type Keep<T> = Option<Arc<dyn Fn(&T) -> bool + Send + Sync>>;

/// A list's `rows` from a load that may be pending or may fail: the last rows loaded, kept while a reload is under way
/// or after it fails, so a transient error doesn't empty the list or close its open row. Show the error separately.
pub fn last_good_rows<T, E>(
    load: impl Fn() -> Option<Result<Vec<T>, E>> + Send + Sync + 'static,
) -> Signal<Arc<Vec<T>>>
where
    T: Send + Sync + 'static,
{
    let rows = Memo::new_with_compare(
        move |prev: Option<&Arc<Vec<T>>>| match load() {
            Some(Ok(rows)) => Arc::new(rows),
            _ => prev.cloned().unwrap_or_default(),
        },
        |prev, next| !matches!((prev, next), (Some(a), Some(b)) if Arc::ptr_eq(a, b)),
    );
    rows.into()
}

/// Whether the keyboard cursor rests on the row being drawn, so its clipped cells show their whole text.
#[derive(Clone, Copy)]
struct KeyboardCursor(Signal<bool>);

/// Text for a cell: cut off with an ellipsis where it doesn't fit, with the whole text as a tooltip then: on hover,
/// or while the keyboard cursor is on its row.
#[component]
pub fn Clip(#[prop(into)] text: String) -> impl IntoView {
    let shown = use_context::<KeyboardCursor>().map_or(Signal::stored(false), |c| c.0);
    view! {
        <Tooltip label=text.clone() clipped=true shown>
            {text}
        </Tooltip>
    }
}

/// A cell that shows less than it says, such as an icon and a short label, with `label`, the whole of it, as a
/// tooltip: on hover, or while the keyboard cursor is on its row. The label is also there for assistive technology, so
/// hide the children's own words from it where they only repeat part of it.
#[component]
pub fn CellTip(#[prop(into)] label: String, children: Children) -> impl IntoView {
    let shown = use_context::<KeyboardCursor>().map_or(Signal::stored(false), |c| c.0);
    view! {
        <Tooltip label=label.clone() shown>
            <span class="visually-hidden">{label}</span>
            <span class="cell-tip" aria-hidden="true">
                {children()}
            </span>
        </Tooltip>
    }
}

/// The list. `id` prefixes its elements' IDs and names its legend's remembered state; `label` names it ("DAT
/// revisions"). `rows` are every row, in their default order; `detail` renders the open row's summary.
#[component]
pub fn List<T: ListRow>(
    id: &'static str,
    #[prop(into)] label: String,
    #[prop(into)] rows: Signal<Arc<Vec<T>>>,
    /// Shown when there are no rows at all.
    #[prop(into)]
    empty: String,
    detail: Callback<T, AnyView>,
    #[prop(optional)] actions: Vec<ToolAction<T>>,
    #[prop(optional)] row_actions: Option<Callback<T, Vec<RowAction>>>,
    /// How many of a row's actions are icons at its end; one or two.
    #[prop(default = 1)]
    quick: usize,
    #[prop(optional, into)] placeholder: Option<String>,
    /// More filter controls, beside the filter text.
    #[prop(optional, into)]
    filters: Option<ViewFn>,
    #[prop(optional, into)] keep: Option<Signal<Keep<T>>>,
    /// The legend strip under the list: a `Legend` of the statuses its rows show.
    #[prop(optional, into)]
    legend: Option<ViewFn>,
    /// For a second list on a page: the prefix of its own URL keys, such as `changes` for `changes-q`, so each list
    /// keeps its own filter, sort and open row.
    #[prop(optional, into)]
    scope: MaybeProp<String>,
    /// What its rows are, lowercase, for the selection bar's hint: "kept files" ("Check kept files to act on…").
    #[prop(optional, into)]
    checks: Option<String>,
    /// What the checked rows add up to, shown in the selection bar beside how many are checked: "4.0 MB in 2 places".
    #[prop(optional)]
    tally: Option<Callback<Vec<T>, String>>,
    /// For a list whose open row the page shows below it, as the Build stage shows its open library folder: the URL
    /// key that names the open row instead of `row`. Opening, closing and marking the open row go by this key, and
    /// `detail` shows in no pane or drawer. Escape leaves it open: the page always shows a row.
    #[prop(optional)]
    opens: Option<&'static str>,
    /// With `opens`, the URL keys that go with the open row, dropped when another opens.
    #[prop(optional)]
    belongs: &'static [&'static str],
) -> impl IntoView {
    let scope = StoredValue::new(scope.get_untracked());
    let (query, set_query) = use_list_query_in(scope.get_value());
    let query_map = use_query_map();
    let location = use_location();
    let go = crate::app::navigator();
    let update = move |change: &dyn Fn(&mut ListQuery)| {
        let mut q = query.get_untracked();
        change(&mut q);
        set_query.run(q);
    };

    // Each derived step reruns only when what it reads changes: a keystroke refilters, but doesn't resort.
    let keys =
        Memo::new(move |_| rows.with(|r| Arc::new(r.iter().map(T::key).collect::<Vec<_>>())));
    let search = Memo::new(move |_| {
        rows.with(|r| {
            Arc::new(
                r.iter()
                    .map(|r| r.search().to_lowercase())
                    .collect::<Vec<_>>(),
            )
        })
    });
    let generation = Memo::new(move |prev: Option<&u64>| {
        rows.track();
        prev.map_or(0, |g| g + 1)
    });
    let filter = Memo::new(move |_| query.with(|q| q.filter.clone()));
    let needle = Memo::new(move |_| filter.with(|f| model::needle(f)));
    let open_key = Memo::new(move |_| match opens {
        Some(key) => query_map.with(|m| m.get(key).filter(|v| !v.is_empty())),
        None => query.with(|q| q.selected.clone()),
    });
    let edit = use_query_edit();
    // Opens the row `key`, or closes the open row, under the list's own key or the page's.
    let set_open = move |key: Option<String>| match opens {
        Some(name) => edit.run(open_edit(
            name,
            open_key.get_untracked().as_deref(),
            key,
            belongs,
        )),
        None => update(&|q| q.selected = key.clone()),
    };
    let checked = Memo::new(move |_| query.with(|q| q.checked.clone()));
    let sort = Memo::new(move |_| {
        query.with(|q| {
            let s = q.sort.as_ref()?;
            T::COLUMNS
                .iter()
                .copied()
                .find(|c| {
                    let column = T::column(*c);
                    column.sortable && column.id == s.column
                })
                .map(|c| (c, s.descending))
        })
    });
    let order = Memo::new(move |_| {
        let sort = sort.get();
        rows.with(|r| {
            Arc::new(match sort {
                Some((col, descending)) => model::sorted(r, |a, b| a.compare(b, col), descending),
                None => (0..r.len() as u32).collect(),
            })
        })
    });
    let shown = Memo::new(move |_| {
        let keep = keep.and_then(|k| k.get());
        rows.with(|r| {
            search.with(|s| {
                order.with(|o| {
                    needle.with(|n| {
                        Arc::new(match &keep {
                            Some(keep) => model::matching(s, o, n, |i| keep(&r[i])),
                            None => model::matching(s, o, n, |_| true),
                        })
                    })
                })
            })
        })
    });
    let count = Memo::new(move |_| shown.with(|s| s.len()));
    let total = Memo::new(move |_| rows.with(|r| r.len()));

    // How many of the shown rows are listed in the selection's keys.
    let listed = Memo::new(move |_| {
        checked.with(|c| {
            if c.keys.is_empty() {
                return 0;
            }
            shown.with(|s| {
                keys.with(|k| {
                    s.iter()
                        .filter(|&&i| c.keys.contains(&k[i as usize]))
                        .count()
                })
            })
        })
    });
    let checked_count = Memo::new(move |_| checked.with(|c| c.count(count.get(), listed.get())));
    // A reload: rows that left are no longer checked, and with every match checked, rows that arrived are left out,
    // so an action acts only on rows you saw checked.
    Effect::watch(
        move || keys.get(),
        move |after, before, _| {
            let Some(before) = before else { return };
            let before: BTreeSet<&str> = before.iter().map(String::as_str).collect();
            let after: BTreeSet<&str> = after.iter().map(String::as_str).collect();
            let now = checked.get_untracked();
            let mut next = now.clone();
            next.reloaded(&before, &after);
            if next != now {
                update(&|q| q.checked = next.clone());
            }
        },
        false,
    );
    let header = Memo::new(move |_| checked.with(|c| c.checked(count.get(), listed.get())));

    if let Some(keep) = keep {
        Effect::watch(
            move || keep.with(|k| k.as_ref().map(|k| Arc::as_ptr(k) as *const () as usize)),
            move |_, prev, _| {
                if prev.is_some() && checked.with_untracked(|c| c.matching) {
                    update(&|q| q.checked.refiltered());
                }
            },
            false,
        );
    }

    let selected_rows = move || -> Selected<T> {
        let c = checked.get_untracked();
        let rows = rows.with_untracked(|r| {
            keys.with_untracked(|k| {
                shown.with_untracked(|s| order.with_untracked(|o| picked(&c, r, k, s, o)))
            })
        });
        Selected {
            rows,
            matching: c.matching.then(|| filter.get_untracked()),
            left_out: if c.matching {
                c.keys.iter().cloned().collect()
            } else {
                Vec::new()
            },
        }
    };

    // The checked rows, followed as they change, for what the selection bar says of them and the actions they refuse:
    // gathered only when the list asks for either.
    let follows = tally.is_some() || actions.iter().any(|a| a.refuse.is_some());
    let checked_rows = Memo::new(move |_| {
        if !follows || checked_count.get() == 0 {
            return Arc::new(Vec::new());
        }
        let c = checked.get();
        Arc::new(
            rows.with(|r| keys.with(|k| shown.with(|s| order.with(|o| picked(&c, r, k, s, o))))),
        )
    });

    // Scrolling and the window of rendered rows.
    let scroller = NodeRef::<html::Div>::new();
    let scroll_top = RwSignal::new(0.0);
    let UseElementSizeReturn { height, .. } = use_element_size(scroller);
    let viewport = Memo::new(move |_| (height.get() - ROW_HEIGHT).max(ROW_HEIGHT));
    let window = Memo::new(move |_| {
        model::window(
            scroll_top.get(),
            viewport.get(),
            ROW_HEIGHT,
            count.get(),
            OVERSCAN,
        )
    });
    // The rendered rows: their place among the shown rows, and their place in `rows`.
    let visible = Memo::new(move |_| {
        let w = window.get();
        shown.with(|s| {
            s.get(w.clone())
                .unwrap_or_default()
                .iter()
                .zip(w)
                .map(|(&row, index)| (index, row))
                .collect::<Vec<_>>()
        })
    });
    let reveal = move |index: usize| {
        let Some(el) = scroller.get_untracked() else {
            return;
        };
        if let Some(top) = model::reveal(
            index,
            ROW_HEIGHT,
            el.scroll_top() as f64,
            viewport.get_untracked(),
        ) {
            el.set_scroll_top(top.ceil() as i32);
        }
    };
    let to_top = move || {
        if let Some(el) = scroller.get_untracked() {
            el.set_scroll_top(0);
        }
        scroll_top.set(0.0);
    };

    let cursor = RwSignal::new(None::<usize>);
    // The cursor last moved by key, with the list focused: a mouse user has the hover tooltips instead.
    let by_key = RwSignal::new(false);
    let anchor = RwSignal::new(None::<usize>);
    Effect::watch(
        move || shown.track(),
        move |_, _, _| {
            cursor.set(None);
            anchor.set(None);
        },
        false,
    );
    // A link to an open row: put the cursor on it and scroll to it, once.
    let found = StoredValue::new(false);
    Effect::new(move || {
        if found.get_value() || count.get() == 0 {
            return;
        }
        found.set_value(true);
        let Some(key) = open_key.get_untracked() else {
            return;
        };
        let at = shown.with_untracked(|s| {
            keys.with_untracked(|k| s.iter().position(|&i| k[i as usize] == key))
        });
        if let Some(at) = at {
            cursor.set(Some(at));
            reveal(at);
        }
    });

    let key_at = move |index: usize| -> Option<String> {
        let row = shown.with_untracked(|s| s.get(index).copied())?;
        keys.with_untracked(|k| k.get(row as usize).cloned())
    };
    let open = move |index: usize| {
        if let Some(key) = key_at(index) {
            cursor.set(Some(index));
            set_open(Some(key));
        }
    };
    let toggle = move |index: usize, range: bool| {
        let Some(key) = key_at(index) else { return };
        let on = !checked.with_untracked(|c| c.contains(&key));
        let from = anchor.get_untracked().filter(|_| range);
        let span: Vec<String> = match from {
            Some(from) => model::span(from, index).filter_map(key_at).collect(),
            None => vec![key],
        };
        anchor.set(Some(index));
        update(&|q| q.checked.set(span.iter().map(String::as_str), on));
    };

    let grid = NodeRef::<html::Div>::new();
    let on_keydown = move |ev: web_sys::KeyboardEvent| {
        if ev.target() != ev.current_target() || ev.alt_key() || ev.ctrl_key() || ev.meta_key() {
            return;
        }
        let key = ev.key();
        if let Some(step) = Step::of(&key) {
            let page = (viewport.get_untracked() / ROW_HEIGHT) as usize;
            if let Some(next) = model::step(
                cursor.get_untracked(),
                step,
                count.get_untracked(),
                page.saturating_sub(1).max(1),
            ) {
                ev.prevent_default();
                cursor.set(Some(next));
                by_key.set(true);
                reveal(next);
            }
            return;
        }
        match key.as_str() {
            " " => {
                ev.prevent_default();
                if let Some(at) = cursor.get_untracked() {
                    toggle(at, ev.shift_key());
                }
            }
            "Enter" => {
                if let Some(at) = cursor.get_untracked() {
                    ev.prevent_default();
                    open(at);
                }
            }
            "Escape" if opens.is_none() && open_key.get_untracked().is_some() => set_open(None),
            _ => {}
        }
    };

    let columns: Vec<(T::Col, Column)> = T::COLUMNS.iter().map(|&c| (c, T::column(c))).collect();
    let widths: Vec<Width> = columns.iter().map(|(_, c)| c.width).collect();
    let action_slots = row_actions.map_or(0, |_| quick.clamp(1, 2) + 1);
    let (template, min) = model::template(CHECK_REM, &widths, ACTION_REM * action_slots as f32);
    let grid_style = format!("--list-columns: {template}; --list-min: {min}rem");
    let quick = quick.clamp(1, 2);

    let sort_header = move |col: Column| {
        let state = move || {
            query.with(|q| match &q.sort {
                Some(s) if s.column == col.id => Some(s.descending),
                _ => None,
            })
        };
        let aria = move || match state() {
            Some(false) => "ascending",
            Some(true) => "descending",
            None => "none",
        };
        let mark = move || match state() {
            Some(false) => "sort-mark sort-asc",
            Some(true) => "sort-mark sort-desc",
            None => "sort-mark",
        };
        let head = if col.sortable {
            view! {
                <button
                    type="button"
                    class="sort"
                    on:click=move |_| {
                        update(&|q| *q = q.clone().sorted_by(col.id));
                    }
                >
                    {col.header}
                    <span class=mark aria-hidden="true"></span>
                </button>
            }
            .into_any()
        } else {
            view! { <span class="label">{col.header}</span> }.into_any()
        };
        let head = match col.hint {
            Some(hint) => view! {
                <Tooltip label=hint focusable=!col.sortable>
                    {head}
                </Tooltip>
            }
            .into_any(),
            None => head,
        };
        view! {
            <div
                role="columnheader"
                class="list-cell"
                class:numeric=col.numeric
                aria-sort=move || col.sortable.then(aria)
            >
                {head}
            </div>
        }
    };

    let label = StoredValue::new(label);
    let head_label = move || {
        let n = count.get();
        if filter.with(|f| f.trim().is_empty()) {
            format!("Select all {n}")
        } else {
            format!("Select all {n} matching the filter")
        }
    };
    let head_checkbox = view! {
        <div role="columnheader" class="list-check">
            <input
                type="checkbox"
                aria-label=head_label
                prop:checked=move || { header.get() == Checked::All }
                prop:indeterminate=move || { header.get() == Checked::Some }
                disabled=move || { count.get() == 0 }
                on:click=move |_| {
                    let (shown, listed) = (count.get_untracked(), listed.get_untracked());
                    update(&|q| q.checked.select_all_or_none(shown, listed));
                }
            />
        </div>
    };

    let header_cells = columns
        .iter()
        .map(|(_, col)| sort_header(*col))
        .collect_view();
    let row_view = move |(_, key, row): (u64, String, u32)| {
        let item = rows.with_untracked(|r| r[row as usize].clone());
        let title = item.title();
        let index = Memo::new({
            let key = key.clone();
            move |_| {
                visible.with(|v| {
                    keys.with_untracked(|k| {
                        v.iter()
                            .find(|(_, r)| k[*r as usize] == key)
                            .map(|(i, _)| *i)
                    })
                })
            }
        });
        let is_checked = Memo::new({
            let key = key.clone();
            move |_| checked.with(|c| c.contains(&key))
        });
        let is_open = Memo::new({
            let key = key.clone();
            move |_| open_key.with(|k| k.as_deref() == Some(key.as_str()))
        });
        let at_cursor = move || index.get().is_some() && cursor.get() == index.get();
        provide_context(KeyboardCursor(Signal::derive(move || {
            by_key.get() && at_cursor()
        })));
        let on_click = move |ev: web_sys::MouseEvent| {
            let inner = ev
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .and_then(|t| t.closest("a, button, input, select, label").ok().flatten());
            if inner.is_some() {
                return;
            }
            if let Some(i) = index.get_untracked() {
                by_key.set(false);
                open(i);
                if let Some(g) = grid.get_untracked() {
                    let _ = g.focus();
                }
            }
        };
        let cells = columns
            .iter()
            .map(|(c, col)| {
                view! {
                    <div role="gridcell" class="list-cell" class:numeric=col.numeric>
                        {item.cell(*c)}
                    </div>
                }
            })
            .collect_view();
        let actions = row_actions.map(|ra| {
            let all = untrack(|| ra.run(item.clone()));
            let (icons, rest) = all.split_at(quick_count(&all, quick));
            let icons = icons
                .iter()
                .cloned()
                .map(|a| quick_icon(a, go))
                .collect_view();
            let rest = rest.to_vec();
            let more = (!rest.is_empty()).then(|| {
                let rest = StoredValue::new(rest);
                view! {
                    <Menu glyph=Glyph::Ellipsis label=format!("More actions for {title}")>
                        {rest
                            .get_value()
                            .into_iter()
                            .map(|a| {
                                let RowAction {
                                    glyph, label, act, ..
                                } = a;
                                let disabled = matches!(act, Act::Unavailable);
                                view! {
                                    <MenuItem
                                        label
                                        glyph
                                        disabled
                                        on_select=move |()| run_act(&act, go)
                                    />
                                }
                            })
                            .collect_view()}
                    </Menu>
                }
            });
            view! { <div role="gridcell" class="list-actions">{icons}{more}</div> }
        });
        view! {
            <div
                role="row"
                class="list-row"
                id=move || index.get().map(|i| format!("{id}-r{i}"))
                aria-rowindex=move || index.get().map(|i| i + 2)
                aria-selected=move || is_checked.get().to_string()
                aria-current=move || is_open.get().then_some("true")
                class:checked=is_checked
                class:open=is_open
                class:cursor=at_cursor
                on:click=on_click
            >
                <div role="gridcell" class="list-check">
                    <input
                        type="checkbox"
                        tabindex="-1"
                        aria-label=format!("Select {title}")
                        prop:checked=is_checked
                        on:click=move |ev: web_sys::MouseEvent| {
                            if let Some(i) = index.get_untracked() {
                                toggle(i, ev.shift_key());
                            }
                        }
                    />
                </div>
                {cells}
                {actions}
            </div>
        }
    };

    let actions_head = (action_slots > 0).then(|| {
        view! {
            <div role="columnheader" class="list-actions">
                <span class="visually-hidden">"Actions"</span>
            </div>
        }
    });

    let (on_checked, on_page): (Vec<_>, Vec<_>) = actions.into_iter().partition(|a| a.on_checked());
    let bar = selection_bar(
        label,
        on_checked,
        checks,
        tally,
        count,
        checked_count,
        filter,
        checked_rows,
        selected_rows,
        update,
    );
    let toolbar = toolbar(
        label,
        on_page,
        count,
        total,
        checked_count,
        filter,
        placeholder,
        filters,
        checked_rows,
        selected_rows,
        update,
        to_top,
    );

    let narrow = use_media_query(NARROW);
    let open_pos = Memo::new(move |_| {
        open_key.with(|key| {
            let key = key.as_ref()?;
            keys.with(|k| k.iter().position(|x| x == key))
        })
    });
    let close_href = Signal::derive(move || {
        let mut q = query.get();
        q.selected = None;
        let pairs = query_map.with(|m| {
            let pairs = m.latest_values().map(|(k, v)| (k.as_ref(), v));
            match opens {
                Some(name) => edited(pairs, &[(name, None)]),
                None => q.merged_in(scope.get_value().as_deref(), pairs),
            }
        });
        format!("{}{}", location.pathname.get(), query_string(&pairs))
    });
    // The open row's current data: it follows a reload, and the detail redraws only when the row itself changed.
    let open_row = Memo::new(move |_| open_pos.get().map(|p| rows.with(|r| r[p].clone())));
    let is_open = Memo::new(move |_| open_row.with(Option::is_some));
    // The open row left the list on a reload: close it rather than keep a link to nothing.
    Effect::watch(
        move || (open_key.get(), is_open.get()),
        move |(key, open), prev, _| {
            if let Some((was_key, true)) = prev
                && !*open
                && key.is_some()
                && was_key == key
            {
                set_open(None);
            }
        },
        false,
    );
    let open_title = Signal::derive(move || {
        open_row
            .with(|r| r.as_ref().map(ListRow::title))
            .unwrap_or_default()
    });
    let body = move |item: T| {
        // The actions follow whatever they read, such as a choice made in the detail, without redrawing the detail.
        let acts = {
            let item = item.clone();
            move || {
                row_actions
                    .map(|ra| ra.run(item.clone()))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|a| labelled_act(a, go))
                    .collect_view()
            }
        };
        let href = item.href();
        view! {
            <div class="detail-actions">
                {href
                    .map(|href| {
                        view! {
                            <A href=href attr:class="button primary">
                                <LabelledIcon glyph=Glyph::ExternalLink label="Open" />
                            </A>
                        }
                    })}
                {acts}
            </div>
            {detail.run(item)}
        }
    };
    let drawer_open = RwSignal::new(false);
    Effect::new(move || drawer_open.set(opens.is_none() && narrow.get() && is_open.get()));
    Effect::watch(
        move || drawer_open.get(),
        move |open, prev, _| {
            if !*open
                && prev == Some(&true)
                && narrow.get_untracked()
                && open_key.with_untracked(Option::is_some)
            {
                set_open(None);
            }
        },
        false,
    );

    let no_match = move || {
        if total.get() == 0 {
            empty.clone()
        } else {
            "Nothing matches this filter.".to_string()
        }
    };

    view! {
        <div class="split list-split">
            <div class="split-list">
                {toolbar}
                {bar}
                <div
                    class="list-scroll"
                    node_ref=scroller
                    style=grid_style
                    on:scroll=move |_| {
                        if let Some(el) = scroller.get_untracked() {
                            scroll_top.set(el.scroll_top() as f64);
                        }
                    }
                >
                    <div
                        role="grid"
                        class="list-grid"
                        tabindex="0"
                        node_ref=grid
                        aria-label=move || label.get_value()
                        aria-rowcount=move || { count.get() + 1 }
                        aria-multiselectable="true"
                        aria-activedescendant=move || cursor.get().map(|i| format!("{id}-r{i}"))
                        on:keydown=on_keydown
                        on:focusout=move |_| by_key.set(false)
                    >
                        <div role="row" class="list-head" aria-rowindex="1">
                            {head_checkbox}
                            {header_cells}
                            {actions_head}
                        </div>
                        <div
                            class="list-body"
                            role="rowgroup"
                            style:height=move || format!("{}px", count.get() as f64 * ROW_HEIGHT)
                        >
                            <div
                                class="list-window"
                                style:transform=move || {
                                    format!("translateY({}px)", window.get().start as f64 * ROW_HEIGHT)
                                }
                            >
                                <For
                                    each=move || {
                                        let g = generation.get();
                                        keys.with(|k| {
                                            visible
                                                .get()
                                                .into_iter()
                                                .map(|(_, row)| (g, k[row as usize].clone(), row))
                                                .collect::<Vec<_>>()
                                        })
                                    }
                                    key=|(g, key, _)| (*g, key.clone())
                                    children=row_view
                                />
                            </div>
                        </div>
                    </div>
                    <Show when=move || { count.get() == 0 }>
                        <p class="empty">{no_match.clone()}</p>
                    </Show>
                </div>
                {legend.map(|l| l.run())}
            </div>
            {move || {
                if opens.is_some() || narrow.get() || !is_open.get() {
                    return None;
                }
                Some(
                    view! {
                        <DetailPane title=open_title close=close_href>
                            {move || open_row.get().map(body)}
                        </DetailPane>
                    },
                )
            }}
        </div>
        <Drawer open=drawer_open title=open_title>
            {move || open_row.get().map(body)}
        </Drawer>
    }
}

fn run_act(act: &Act, go: Callback<String>) {
    match act {
        Act::Go(href) => go.run(href.clone()),
        Act::Run(run) => run.run(()),
        // The Service answers with an attachment, so the browser saves it and stays on this page.
        Act::Download(url) => {
            let _ = window().location().set_href(url);
        }
        Act::Unavailable => {}
    }
}

/// A row action as an icon at the row's end.
fn quick_icon(action: RowAction, go: Callback<String>) -> AnyView {
    let RowAction {
        glyph, label, act, ..
    } = action;
    match act {
        Act::Go(href) => view! {
            <Tooltip label=label.clone()>
                <A href=href attr:class="icon-button" attr:aria-label=label>
                    <Svg glyph />
                </A>
            </Tooltip>
        }
        .into_any(),
        Act::Run(run) => {
            let _ = go;
            view! { <IconButton glyph label on_click=run /> }.into_any()
        }
        Act::Download(url) => view! {
            <Tooltip label=label.clone()>
                <a href=url download="" class="icon-button" aria-label=label>
                    <Svg glyph />
                </a>
            </Tooltip>
        }
        .into_any(),
        Act::Unavailable => {
            view! { <IconButton glyph label on_click=|()| {} disabled=true /> }.into_any()
        }
    }
}

/// A row action as a labelled button, in the detail.
fn labelled_act(action: RowAction, go: Callback<String>) -> AnyView {
    let RowAction {
        glyph, label, act, ..
    } = action;
    match act {
        Act::Go(href) => view! {
            <A href=href attr:class="button">
                <LabelledIcon glyph label />
            </A>
        }
        .into_any(),
        Act::Run(run) => {
            let _ = go;
            view! {
                <button type="button" on:click=move |_| run.run(())>
                    <LabelledIcon glyph label />
                </button>
            }
            .into_any()
        }
        Act::Download(url) => view! {
            <a href=url download="" class="button">
                <LabelledIcon glyph label />
            </a>
        }
        .into_any(),
        Act::Unavailable => view! {
            <button type="button" disabled>
                <LabelledIcon glyph label />
            </button>
        }
        .into_any(),
    }
}

/// One action's button, in the toolbar or the selection bar: refused while `why` says why, staying in view, disabled
/// for assistive technology too, with the reason as its tooltip and in its name.
fn action_button(
    glyph: Glyph,
    text: String,
    class: &'static str,
    why: Signal<Option<String>>,
    hidden: Signal<bool>,
    node: NodeRef<html::Button>,
    run: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let tip = Signal::derive(move || why.get().unwrap_or_default());
    view! {
        <Tooltip label=tip>
            <button
                type="button"
                class=class
                class:refused=move || why.with(Option::is_some)
                node_ref=node
                hidden=hidden
                aria-disabled=move || why.with(Option::is_some).then_some("true")
                on:click=move |_| {
                    if why.with_untracked(Option::is_none) {
                        run()
                    }
                }
            >
                <LabelledIcon glyph label=text />
                {move || why.get().map(|w| view! { <span class="visually-hidden">{format!(": {w}")}</span> })}
            </button>
        </Tooltip>
    }
}

/// The selection bar between the toolbar and the rows: with nothing checked, what checking rows allows; with rows
/// checked, how many, what they add up to (`tally`), the actions on them, each refused with its reason where it
/// can't apply, and Clear. A list with no actions on checked rows shows it only while rows are checked.
#[allow(clippy::too_many_arguments)]
fn selection_bar<T: ListRow>(
    label: StoredValue<String>,
    actions: Vec<ToolAction<T>>,
    checks: Option<String>,
    tally: Option<Callback<Vec<T>, String>>,
    count: Memo<usize>,
    checked_count: Memo<usize>,
    filter: Memo<String>,
    checked_rows: Memo<Arc<Vec<T>>>,
    selected_rows: impl Fn() -> Selected<T> + Copy + Send + Sync + 'static,
    update: impl Fn(&dyn Fn(&mut ListQuery)) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let offers = !actions.is_empty();
    let hint = StoredValue::new(model::bar_hint(checks.as_deref().unwrap_or("rows")));
    let actions = StoredValue::new(actions);
    let any = move || checked_count.get() > 0;
    let buttons = (0..actions.with_value(Vec::len))
        .map(|i| {
            let (glyph, text) = actions.with_value(|a| (a[i].glyph, a[i].label.clone()));
            let why = Signal::derive(move || {
                let n = checked_count.get();
                checked_rows.with(|rows| actions.with_value(|a| a[i].why(n, rows)))
            });
            let run = move || {
                if let Some(ToolRun::Checked(run)) =
                    actions.with_value(|a| a.get(i).map(|a| a.run.clone()))
                {
                    run.run(selected_rows())
                }
            };
            action_button(
                glyph,
                text,
                "small",
                why,
                Signal::stored(false),
                NodeRef::new(),
                run,
            )
        })
        .collect_view();
    let matching_offer = move || {
        let n = count.get();
        let c = checked_count.get();
        (c > 0 && c < n).then(|| {
            let text = if filter.with(|f| f.trim().is_empty()) {
                format!("Select all {n}")
            } else {
                format!("Select all {n} matching")
            };
            view! {
                <button
                    type="button"
                    class="link-button"
                    on:click=move |_| update(&|q| q.checked.select_matching())
                >
                    {text}
                </button>
            }
        })
    };
    let summary = move || {
        tally.and_then(|t| {
            let rows = checked_rows.get();
            (!rows.is_empty()).then(|| view! { <span class="dim">{t.run(rows.to_vec())}</span> })
        })
    };
    view! {
        <div
            class="list-bar"
            class:on=any
            hidden=move || !(offers || any())
            role="group"
            aria-label=move || format!("{} selection", label.get_value())
        >
            <p class="list-checked">
                <span class="visually-hidden" role="status">
                    {move || any().then(|| format!("{} selected", checked_count.get()))}
                </span>
                {move || {
                    if any() {
                        view! {
                            <strong aria-hidden="true">{format!("{} selected", checked_count.get())}</strong>
                            {summary}
                            {matching_offer}
                        }
                        .into_any()
                    } else {
                        view! { <span class="dim">{hint.get_value()}</span> }.into_any()
                    }
                }}
            </p>
            <div class="bar-actions" hidden=move || !any()>
                {buttons}
            </div>
            <button
                type="button"
                class="quiet bar-clear"
                hidden=move || !any()
                aria-label="Clear the selection"
                on:click=move |_| update(&|q| q.checked.clear())
            >
                "Clear"
            </button>
        </div>
    }
}

#[allow(clippy::too_many_arguments)]
fn toolbar<T: ListRow>(
    label: StoredValue<String>,
    actions: Vec<ToolAction<T>>,
    count: Memo<usize>,
    total: Memo<usize>,
    checked_count: Memo<usize>,
    filter: Memo<String>,
    placeholder: Option<String>,
    filters: Option<ViewFn>,
    checked_rows: Memo<Arc<Vec<T>>>,
    selected_rows: impl Fn() -> Selected<T> + Copy + Send + Sync + 'static,
    update: impl Fn(&dyn Fn(&mut ListQuery)) + Copy + Send + Sync + 'static,
    to_top: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let n = actions.len();
    let actions = StoredValue::new(actions);
    let refs: Vec<NodeRef<html::Button>> = (0..n).map(|_| NodeRef::new()).collect();
    let refs = StoredValue::new(refs);
    let room = NodeRef::<html::Div>::new();
    let UseElementSizeReturn { width, .. } = use_element_size(room);
    let measured = StoredValue::new(Vec::<f64>::new());
    let fits = RwSignal::new(n);
    Effect::new(move || {
        let room = width.get();
        if room <= 0.0 {
            return;
        }
        if measured.with_value(|m| m.len() != n || m.iter().any(|w| *w <= 0.0)) {
            let widths: Vec<f64> = refs.with_value(|r| {
                r.iter()
                    .map(|b| b.get_untracked().map_or(0.0, |b| b.offset_width() as f64))
                    .collect()
            });
            measured.set_value(widths);
        }
        fits.set(measured.with_value(|m| model::fit(m, TOOLBAR_GAP, room, MORE_WIDTH)));
    });
    let why = move |i: usize| {
        let n = checked_count.get();
        checked_rows.with(|rows| actions.with_value(|a| a[i].why(n, rows)))
    };
    let run = move |i: usize| {
        let Some(action) = actions.with_value(|a| a.get(i).cloned()) else {
            return;
        };
        if action
            .why(checked_count.get_untracked(), &checked_rows.get_untracked())
            .is_some()
        {
            return;
        }
        match action.run {
            ToolRun::Page(run) => run.run(()),
            ToolRun::Checked(run) => run.run(selected_rows()),
        }
    };
    let buttons = (0..n)
        .map(|i| {
            let (glyph, text) = actions.with_value(|a| (a[i].glyph, a[i].label.clone()));
            let node = refs.with_value(|r| r[i]);
            action_button(
                glyph,
                text,
                "tool",
                Signal::derive(move || why(i)),
                Signal::derive(move || i >= fits.get()),
                node,
                move || run(i),
            )
        })
        .collect_view();
    let more = move || {
        (fits.get() < n).then(|| {
            view! {
                <Menu glyph=Glyph::Ellipsis label="More actions">
                    {move || {
                        (fits.get_untracked()..n)
                            .map(|i| {
                                let (glyph, text) = actions
                                    .with_value(|a| (a[i].glyph, a[i].label.clone()));
                                let refused = Memo::new(move |_| why(i));
                                let label = Signal::derive(move || match refused.get() {
                                    Some(w) => format!("{text}: {w}"),
                                    None => text.clone(),
                                });
                                view! {
                                    <MenuItem
                                        label
                                        glyph
                                        disabled=Signal::derive(move || refused.with(Option::is_some))
                                        on_select=move |()| run(i)
                                    />
                                }
                            })
                            .collect_view()
                    }}
                </Menu>
            }
        })
    };
    let placeholder = placeholder.unwrap_or_else(|| "Filter".to_string());
    view! {
        <div class="list-toolbar">
            <div
                class="toolbar-actions"
                role="toolbar"
                aria-label=move || format!("{} actions", label.get_value())
                node_ref=room
            >
                {buttons}
                {more}
            </div>
            {filters.map(|f| f.run())}
            <label class="list-filter">
                <Svg glyph=Glyph::Search />
                <span class="visually-hidden">{move || format!("Filter {}", label.get_value())}</span>
                <input
                    type="search"
                    class="filter-text"
                    placeholder=placeholder
                    autocomplete="off"
                    prop:value=move || filter.get()
                    on:input=move |ev| {
                        let text = event_target_value(&ev);
                        to_top();
                        update(&|q| {
                            q.filter = text.clone();
                            q.checked.refiltered();
                        });
                    }
                />
            </label>
            <p
                class="shown"
                aria-live="polite"
                data-query=move || filter.get()
                data-shown=move || count.get()
            >
                {move || format!("{} of {}", count.get(), total.get())}
            </p>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_destructive_action_is_never_a_quick_icon_and_keeps_those_after_it_under_the_menu() {
        let open = || RowAction::go(Glyph::ClipboardList, "Open", "/x");
        let delete = || RowAction::destructive(Glyph::Trash2, "Delete revision", || {});
        assert_eq!(quick_count(&[open(), open()], 1), 1);
        assert_eq!(quick_count(&[open(), open(), open()], 2), 2);
        assert_eq!(quick_count(&[delete()], 1), 0);
        assert_eq!(quick_count(&[open(), delete(), open()], 2), 1);
    }
}
