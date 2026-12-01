//! The Systems page (ADR 0034): the systems panel beside the open system. A system is a Source Set and everything
//! built from it; the open system shows the system page (`screens::system`). `/systems` alone lands on the first
//! system the panel shows, or offers Register when there is none.

use std::sync::Arc;

use codee::string::FromToStringCodec;
use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::components::{Outlet, Redirect};
use leptos_router::hooks::{use_location, use_navigate};
use leptos_use::storage::use_local_storage;
use leptos_use::{UseElementSizeReturn, use_element_size};
use stage_select_api::{Job, SourceSetSummary};
use wasm_bindgen::JsCast;

use crate::api;
use crate::app::Loading;
use crate::events::use_live;
use crate::parts::icon::{Glyph, Svg};
use crate::parts::layers::modal_open;
use crate::parts::list::last_good_rows;
use crate::parts::message::Problem;
use crate::parts::meter::{Fill, game_parts, segments};
use crate::parts::overlay::{Drawer, Tooltip};
use crate::parts::status::{Look, Tone};
use crate::screens::library_folders::live_jobs;
use crate::screens::source_sets::Register;
use crate::screens::system::NextAction;
use crate::systems_model::{
    Group, KeyPress, Move, PanelView, Row, Shortcut, System, group_counts, landing, neighbour,
    open_system, redirect, rows, scroll_to_show, shortcut, step, system_href, systems, tab_stop,
    tone_rank, visible,
};

/// The local storage keys holding the panel's view and whether it is collapsed; `tools/screenshots/shoot.py` sets them.
const VIEW_KEY: &str = "stage-select.systems.view";
const COLLAPSED_KEY: &str = "stage-select.systems.collapsed";

/// The systems, shared by the panel and `/systems` alone, which lands on the first the panel shows.
#[derive(Clone, Copy)]
struct Systems {
    /// Every system, in the panel's order.
    all: Memo<Arc<Vec<System>>>,
    /// The systems the panel shows, after its filter, in its order.
    shown: Memo<Vec<System>>,
    query: RwSignal<String>,
    only: RwSignal<Option<Group>>,
    /// Whether the summaries and the failed jobs have each loaded once, so `all` is in its order.
    ready: Signal<bool>,
    /// Why the summaries didn't load, while they don't.
    problem: Signal<Option<String>>,
    /// Whether the drawer to register a source set is open.
    registering: RwSignal<bool>,
}

impl Systems {
    fn new() -> Systems {
        let live = use_live();
        let writes = api::writes();
        let loaded = LocalResource::new(move || {
            live.settled.track();
            writes.track();
            api::get::<Vec<SourceSetSummary>>("/source-set-summaries")
        });
        let latest = last_good_rows(move || loaded.get());
        // The failed jobs, so a system whose latest audit failed shows so; without them, none does.
        let failed_jobs = LocalResource::new(move || {
            live.settled.track();
            api::get::<Vec<Job>>("/failed-jobs")
        });
        let failed = last_good_rows(move || failed_jobs.get());
        let all = Memo::new(move |_| {
            let jobs = live_jobs(live);
            Arc::new(latest.with(|s| failed.with(|f| systems(s, &jobs, f))))
        });
        let query = RwSignal::new(String::new());
        let only = RwSignal::new(None::<Group>);
        let shown = Memo::new(move |_| {
            all.with(|a| {
                visible(a, &query.get(), only.get())
                    .into_iter()
                    .cloned()
                    .collect::<Vec<System>>()
            })
        });
        // A failed load of the failed jobs leaves them out, as the panel does; it doesn't hold the order back.
        let ready = Signal::derive(move || {
            loaded.with(Option::is_some) && failed_jobs.with(Option::is_some)
        });
        let problem = Signal::derive(move || match loaded.get() {
            Some(Err(message)) => Some(message),
            _ => None,
        });
        Systems {
            all,
            shown,
            query,
            only,
            ready,
            problem,
            registering: RwSignal::new(false),
        }
    }
}

/// The Systems page: the panel, and the open system beside it. Register's drawer opens from the panel's header, its
/// empty state, and `/systems` with no system, and opens the system it adds.
#[component]
pub fn SystemsShell() -> impl IntoView {
    let state = Systems::new();
    provide_context(state);
    let navigate = use_navigate();
    let added = Callback::new(move |name: String| {
        state.registering.set(false);
        navigate(&system_href(&name), Default::default());
    });
    view! {
        <div class="shell">
            <SystemsPanel />
            <div class="shell-work">
                <Outlet />
            </div>
        </div>
        <Drawer open=state.registering title="Register a source set">
            <Register on_added=added />
        </Drawer>
    }
}

/// `/systems` alone: it lands on the first system the panel shows, replacing itself so Back skips it, and shows the
/// loading state until the systems are in their order. With no system, it offers Register.
#[component]
pub fn SystemsIndex() -> impl IntoView {
    let state = expect_context::<Systems>();
    let navigate = use_navigate();
    let to = Memo::new(move |_| {
        state
            .ready
            .get()
            .then(|| state.all.with(|a| state.shown.with(|s| landing(a, s))))
            .flatten()
    });
    Effect::new(move || {
        if let Some(to) = to.get() {
            navigate(
                &to,
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });
    move || {
        if let Some(message) = state.problem.get() {
            return view! { <h1>"Systems"</h1> <Problem message /> }.into_any();
        }
        if !state.ready.get() || to.with(Option::is_some) {
            return view! { <Loading what="the systems" /> }.into_any();
        }
        view! {
            <h1>"Systems"</h1>
            <NextAction line="No systems yet. Register a source set, a folder of your games checked against its DAT, \
                and it becomes a system here."
                .to_string()>
                <button type="button" class="primary" on:click=move |_| state.registering.set(true)>
                    "Register a source set"
                </button>
            </NextAction>
        }
        .into_any()
    }
}

/// An old link, to `/source-sets` or a Source Set's page: it lands on the system, its query kept.
#[component]
pub fn OldSourceSetLink() -> impl IntoView {
    let location = use_location();
    let to = redirect(
        &location.pathname.get_untracked(),
        &location.search.get_untracked(),
    )
    .unwrap_or_else(|| "/systems".to_string());
    let options = NavigateOptions {
        replace: true,
        ..Default::default()
    };
    view! { <Redirect path=to options /> }
}

/// Whether a key event comes from a form control, which keeps its own keys: `[` is a character there, and Alt with
/// Down opens a dropdown.
fn in_control(ev: &web_sys::KeyboardEvent) -> bool {
    let Some(el) = ev
        .target()
        .and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok())
    else {
        return false;
    };
    matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT") || el.is_content_editable()
}

/// The systems panel: every Source Set as a system, in three views or collapsed to a rail, with what waits on you
/// first. One tab stop: the arrow keys move within it, `[` collapses it, and Alt with Up or Down steps systems from
/// anywhere.
#[component]
fn SystemsPanel() -> impl IntoView {
    let Systems {
        all,
        shown,
        query,
        only,
        ready,
        registering,
        ..
    } = expect_context::<Systems>();
    let location = use_location();
    let open = Memo::new(move |_| open_system(&location.pathname.get()));

    let (stored_view, set_view, _) = use_local_storage::<String, FromToStringCodec>(VIEW_KEY);
    let (collapsed, set_collapsed, _) = use_local_storage::<bool, FromToStringCodec>(COLLAPSED_KEY);
    let view = Memo::new(move |_| {
        stored_view
            .get()
            .parse()
            .unwrap_or_else(|()| PanelView::default_for(all.with(|a| a.len())))
    });

    let panel = NodeRef::<html::Aside>::new();
    let body = NodeRef::<html::Div>::new();
    let collapse_button = NodeRef::<html::Button>::new();
    let toggle = move || {
        set_collapsed.set(!collapsed.get_untracked());
        // Collapsing hides what had the focus inside the panel, so it moves to the button that brings it back.
        let inside = panel.get_untracked().is_some_and(|p| {
            document()
                .active_element()
                .is_some_and(|a| p.contains(Some(&a)))
        });
        if inside && let Some(b) = collapse_button.get_untracked() {
            let _ = b.focus();
        }
    };

    let navigate = use_navigate();
    let keys = window_event_listener(ev::keydown, move |ev| {
        let key = ev.key();
        let press = KeyPress {
            key: &key,
            alt: ev.alt_key(),
            ctrl: ev.ctrl_key(),
            meta: ev.meta_key(),
            in_control: in_control(&ev),
            modal_open: modal_open(),
            handled: ev.default_prevented(),
        };
        match shortcut(&press) {
            Some(Shortcut::Collapse) => {
                ev.prevent_default();
                toggle();
            }
            Some(Shortcut::Step { down }) => {
                let to = shown.with_untracked(|s| {
                    let order: Vec<&str> = s.iter().map(|s| s.name.as_str()).collect();
                    open.with_untracked(|o| neighbour(&order, o.as_deref(), down).map(system_href))
                });
                if let Some(to) = to {
                    ev.prevent_default();
                    navigate(&to, Default::default());
                }
            }
            None => {}
        }
    });
    on_cleanup(move || keys.remove());

    // The arrow keys move the focus through the systems in the view's grid order.
    let on_keydown = move |ev: web_sys::KeyboardEvent| {
        if ev.alt_key() || ev.ctrl_key() || ev.meta_key() {
            return;
        }
        let Some(by) = Move::of_key(&ev.key()) else {
            return;
        };
        let Some(body) = body.get_untracked() else {
            return;
        };
        let Ok(links) = body.query_selector_all("a.sys") else {
            return;
        };
        let active = document().active_element();
        let at = (0..links.length()).find(|&i| {
            links
                .item(i)
                .zip(active.as_ref())
                .is_some_and(|(n, a)| n == **a)
        });
        let Some(at) = at else { return };
        ev.prevent_default();
        let columns = if collapsed.get_untracked() {
            1
        } else {
            view.get_untracked().columns()
        };
        if let Some(to) = step(at as usize, links.length() as usize, columns, by)
            && let Some(el) = links
                .item(to as u32)
                .and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let _ = el.focus();
        }
    };

    // The bracket cursor: one element, moved onto the open system whenever the view, the rows or the layout change.
    // Opening another system, changing the view, or hiding or showing the panel also scrolls it into view.
    let cursor = NodeRef::<html::I>::new();
    let UseElementSizeReturn { width, height } = use_element_size(body);
    let placed = RwSignal::new(false);
    let reveal = StoredValue::new(false);
    Effect::new(move |was: Option<(Option<String>, PanelView, bool)>| {
        let now = (open.get(), view.get(), collapsed.get());
        shown.track();
        width.track();
        height.track();
        if was.as_ref() != Some(&now) {
            reveal.set_value(true);
        }
        request_animation_frame(move || place_cursor(body, cursor, placed, reveal));
        now
    });

    // Each system keeps its element, by name, through reordering, so the focus stays on the system it was on.
    let grouped = Memo::new(move |_| !collapsed.get() && view.get() == PanelView::List);
    let row_list = Memo::new(move |_| shown.with(|s| rows(s, grouped.get())));
    let stop = Memo::new(move |_| {
        shown.with(|s| open.with(|o| tab_stop(s, o.as_deref()).map(str::to_string)))
    });
    let segments = Signal::derive(move || {
        if collapsed.get() {
            0
        } else {
            view.get().segments()
        }
    });

    let count = move || {
        let (n, of) = (shown.with(Vec::len), all.with(|a| a.len()));
        if n == of {
            n.to_string()
        } else {
            format!("{n} of {of}")
        }
    };
    let class = move || {
        if collapsed.get() {
            "systems-panel collapsed".to_string()
        } else {
            format!("systems-panel view-{}", view.get())
        }
    };

    view! {
        <aside class=class aria-label="Systems" node_ref=panel>
            <div class="panel-head">
                <h2>"Systems"</h2>
                <span class="data shell-dim panel-count">{count}</span>
                <div class="seg" role="group" aria-label="View">
                    {PanelView::ALL
                        .into_iter()
                        .map(|v| {
                            view! {
                                <Tooltip label=v.hint().to_string()>
                                    <button
                                        type="button"
                                        aria-label=v.label()
                                        aria-pressed=move || (view.get() == v).to_string()
                                        on:click=move |_| {
                                            set_view.set(v.to_string());
                                            set_collapsed.set(false);
                                        }
                                    >
                                        <Svg glyph=view_glyph(v) />
                                    </button>
                                </Tooltip>
                            }
                        })
                        .collect_view()}
                </div>
                <Tooltip label="Register a source set".to_string()>
                    <button
                        type="button"
                        class="icon-button shell-button register"
                        aria-label="Register a source set"
                        on:click=move |_| registering.set(true)
                    >
                        <Svg glyph=Glyph::Plus />
                    </button>
                </Tooltip>
                {move || {
                    let (glyph, label) = if collapsed.get() {
                        (Glyph::PanelLeftOpen, "Show the systems panel ( [ )")
                    } else {
                        (Glyph::PanelLeftClose, "Hide the systems panel ( [ )")
                    };
                    view! {
                        <Tooltip label=label.to_string()>
                            <button
                                type="button"
                                class="icon-button shell-button collapse"
                                aria-label=label
                                aria-expanded=move || (!collapsed.get()).to_string()
                                aria-controls="systems-body"
                                node_ref=collapse_button
                                on:click=move |_| toggle()
                            >
                                <Svg glyph />
                            </button>
                        </Tooltip>
                    }
                }}
            </div>
            <div class="panel-tools">
                <label class="panel-filter">
                    <span class="visually-hidden">"Filter systems"</span>
                    <input
                        type="search"
                        placeholder="Filter systems"
                        autocomplete="off"
                        prop:value=move || query.get()
                        on:input=move |ev| query.set(event_target_value(&ev))
                    />
                </label>
                <div class="chips" role="group" aria-label="Filter by status">
                    {move || {
                        let counts = all.with(|a| group_counts(a));
                        Group::ALL
                            .into_iter()
                            .filter(|g| counts.contains_key(g) || only.get() == Some(*g))
                            .map(|g| {
                                let n = counts.get(&g).copied().unwrap_or(0);
                                let look = group_look(g);
                                view! {
                                    <button
                                        type="button"
                                        class="chip"
                                        aria-pressed=move || (only.get() == Some(g)).to_string()
                                        on:click=move |_| {
                                            only.update(|o| *o = if *o == Some(g) { None } else { Some(g) })
                                        }
                                    >
                                        <span class=look.tone.class()><Svg glyph=look.glyph /></span>
                                        {g.label()}
                                        <span class="data">{n}</span>
                                    </button>
                                }
                            })
                            .collect_view()
                    }}
                </div>
            </div>
            <div class="panel-body" id="systems-body" node_ref=body on:keydown=on_keydown>
                <i class="cursor" aria-hidden="true" node_ref=cursor></i>
                {move || {
                    let total = all.with(|a| a.len());
                    if !shown.with(Vec::is_empty) {
                        return None;
                    }
                    Some(if !ready.get() {
                        view! { <p class="panel-empty" aria-live="polite">"Loading the systems…"</p> }.into_any()
                    } else if total == 0 {
                        view! {
                            <p class="panel-empty">"No systems yet. Register a source set to add one."</p>
                            <button
                                type="button"
                                class="small shell-button"
                                on:click=move |_| registering.set(true)
                            >
                                "Register a source set"
                            </button>
                        }
                            .into_any()
                    } else {
                        view! {
                            <p class="panel-empty">
                                {format!("No system matches. Clear the filter to see all {total}.")}
                            </p>
                            <button
                                type="button"
                                class="small shell-button"
                                on:click=move |_| {
                                    query.set(String::new());
                                    only.set(None);
                                }
                            >
                                "Clear the filter"
                            </button>
                        }
                            .into_any()
                    })
                }}
                <For
                    each=move || row_list.get()
                    key=Row::key
                    children=move |row| match row {
                        Row::Head(g, n) => {
                            view! {
                                <h3 class="panel-group">{g.label()} " " <span class="data">{n}</span></h3>
                            }
                                .into_any()
                        }
                        Row::System(name) => {
                            view! { <SystemItem name shown open stop segments /> }.into_any()
                        }
                    }
                />
            </div>
            <details class="panel-foot">
                <summary>
                    "Key" <span class="shell-dim">
                        <kbd>"["</kbd> " hides this panel."
                    </span>
                </summary>
                <ul class="panel-key">
                    {move || {
                        all.with(|a| key_looks(a))
                            .into_iter()
                            .map(|look| {
                                view! {
                                    <li>
                                        <span class=look.tone.class()><Svg glyph=look.glyph /></span>
                                        {look.label}
                                    </li>
                                }
                            })
                            .collect_view()
                    }}
                </ul>
                <p class="shell-dim">"Corner brackets mark the open system."</p>
                <p class="shell-dim">
                    "The meter, left to right: "
                    <span class="sys-meter key" aria-hidden="true"><i class="complete"></i></span>" complete, "
                    <span class="sys-meter key" aria-hidden="true"><i class="incomplete"></i></span>" incomplete, "
                    <span class="sys-meter key" aria-hidden="true"><i class="missing"></i></span>" missing."
                </p>
            </details>
        </aside>
    }
}

/// Moves the bracket cursor onto the open system in `body`, or hides it when none is shown. The first placement
/// jumps; later ones move, which reduced motion turns off. While `reveal` is set, it also scrolls the panel, by the
/// least move, until the open system shows.
fn place_cursor(
    body: NodeRef<html::Div>,
    cursor: NodeRef<html::I>,
    placed: RwSignal<bool>,
    reveal: StoredValue<bool>,
) {
    let (Some(body), Some(cursor)) = (body.get_untracked(), cursor.get_untracked()) else {
        return;
    };
    let style = cursor.style();
    let Ok(Some(target)) = body.query_selector("a.sys[aria-current='true']") else {
        let _ = style.set_property("display", "none");
        placed.set(false);
        return;
    };
    let (b, t) = (
        body.get_bounding_client_rect(),
        target.get_bounding_client_rect(),
    );
    let x = t.left() - b.left() - f64::from(body.client_left()) + f64::from(body.scroll_left());
    let y = t.top() - b.top() - f64::from(body.client_top()) + f64::from(body.scroll_top());
    let pad: f64 = cursor
        .dyn_ref::<web_sys::Element>()
        .and_then(|_| {
            web_sys::window()?
                .get_computed_style(&cursor)
                .ok()
                .flatten()
        })
        .and_then(|s| s.get_property_value("--cursor-pad").ok())
        .and_then(|v| v.trim().trim_end_matches("px").parse().ok())
        .unwrap_or(0.0);
    let _ = cursor
        .class_list()
        .toggle_with_force("moves", placed.get_untracked());
    let _ = style.set_property("display", "block");
    let _ = style.set_property(
        "transform",
        &format!("translate({}px, {}px)", x - pad, y - pad),
    );
    let _ = style.set_property("width", &format!("{}px", t.width() + 2.0 * pad));
    let _ = style.set_property("height", &format!("{}px", t.height() + 2.0 * pad));
    placed.set(true);
    if reveal.get_value() {
        reveal.set_value(false);
        // Only the panel's own scroller moves; below the shell's breakpoint the page scrolls instead, and stays put.
        if body.scroll_height() > body.client_height()
            && let Some(to) = scroll_to_show(
                y,
                t.height(),
                f64::from(body.scroll_top()),
                f64::from(body.client_height()),
                pad,
            )
        {
            body.set_scroll_top(to.round() as i32);
        }
    }
}

fn view_glyph(view: PanelView) -> Glyph {
    match view {
        PanelView::Cells => Glyph::LayoutGrid,
        PanelView::Tiles => Glyph::Grid3x3,
        PanelView::List => Glyph::List,
    }
}

/// How a group's chip looks: its glyph and tone.
fn group_look(group: Group) -> Look {
    let (glyph, tone) = match group {
        Group::Waiting => (Glyph::TriangleAlert, Tone::Review),
        Group::Running => (Glyph::LoaderCircle, Tone::Active),
        Group::NotStarted => (Glyph::CircleMinus, Tone::Neutral),
        Group::Verified => (Glyph::ShieldCheck, Tone::Good),
    };
    Look {
        glyph,
        tone,
        label: group.label(),
        hint: group.label(),
    }
}

/// The statuses the systems show, once each by label, in order: a Source Set's and a Library Folder's status of one
/// name look the same.
fn key_looks(all: &[System]) -> Vec<Look> {
    let mut statuses: Vec<_> = all.iter().map(|s| s.status).collect();
    statuses.sort_by_key(|s| (tone_rank(s.tone()), s.look().label));
    let mut looks: Vec<Look> = Vec::new();
    for s in statuses {
        let look = s.look();
        if !looks.iter().any(|l| l.label == look.label) {
            looks.push(look);
        }
    }
    looks
}

/// One system: a link to its page, drawn by the panel's view from the same content. Its name carries its status and
/// counts in words, so no view loses what another shows. The link stays while its content follows `shown`, so the
/// focus stays on it when systems move.
#[component]
fn SystemItem(
    name: String,
    shown: Memo<Vec<System>>,
    open: Memo<Option<String>>,
    stop: Memo<Option<String>>,
    segments: Signal<usize>,
) -> impl IntoView {
    let system = Memo::new({
        let name = name.clone();
        move |_| shown.with(|s| s.iter().find(|x| x.name == name).cloned())
    });
    let label =
        Signal::derive(move || system.with(|s| s.as_ref().map(System::label).unwrap_or_default()));
    let current = {
        let name = name.clone();
        move || {
            open.with(|o| o.as_deref() == Some(name.as_str()))
                .to_string()
        }
    };
    let tab_index = {
        let name = name.clone();
        move || {
            if stop.with(|s| s.as_deref() == Some(name.as_str())) {
                "0"
            } else {
                "-1"
            }
        }
    };
    view! {
        <Tooltip label>
            <a
                class="sys"
                href=system_href(&name)
                aria-label=label
                aria-current=current
                tabindex=tab_index
            >
                {move || system.get().map(|s| item_content(&s, segments.get()))}
            </a>
        </Tooltip>
    }
}

/// What a system's link holds: its status, maker and name, short code, meter and counts.
fn item_content(system: &System, segments: usize) -> impl IntoView + use<> {
    let look = system.status.look();
    let (maker, name) = system.maker_and_name();
    let (maker, name) = (maker.to_string(), name.to_string());
    let meter = (segments > 0).then(|| meter_view(system, segments));
    view! {
        <i class="chosen" aria-hidden="true"></i>
        <span class="sys-status">
            <span class=look.tone.class()><Svg glyph=look.glyph /></span>
            <span class="sys-status-label">{look.label}</span>
        </span>
        <span class="sys-title">
            <span class="sys-maker">{maker}</span>
            <span class="sys-name">{name}</span>
        </span>
        <span class="sys-code data">{system.code.unwrap_or_default()}</span>
        {meter}
        <span class="sys-counts data">{system.counts_text()}</span>
    }
}

/// A system's games as a segmented meter of `n` segments, told apart by fill: complete filled, incomplete hatched,
/// missing hollow, and every segment dashed before its first audit. Hidden from assistive technology: the counts
/// are in the system's name.
fn meter_view(system: &System, n: usize) -> impl IntoView + use<> {
    let games = system
        .games
        .filter(|g| g.complete + g.incomplete + g.missing > 0);
    let (class, cells): (&str, Vec<&str>) = match games {
        None => ("sys-meter none", vec![""; n]),
        Some(g) => (
            "sys-meter",
            segments(&game_parts(&g.as_map()), n)
                .into_iter()
                .map(|s| match s.fill {
                    Fill::Solid => "complete",
                    Fill::Hatched => "incomplete",
                    Fill::Outline => "missing",
                })
                .collect(),
        ),
    };
    view! {
        <span class=class aria-hidden="true">
            {cells.into_iter().map(|c| view! { <i class=c></i> }).collect_view()}
        </span>
    }
}
