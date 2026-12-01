//! The detail pane beside a list's open row, and the trail above a page below a list.

use leptos::prelude::*;
use leptos_router::components::A;

use super::icon::{Glyph, Svg};
use super::overlay::Tooltip;

/// The detail of the open row, titled `title`. `close` is where its close link goes: the list's
/// own path, with its query string.
#[component]
pub fn DetailPane(
    #[prop(into)] title: Signal<String>,
    #[prop(into)] close: Signal<String>,
    children: Children,
) -> impl IntoView {
    view! {
        <aside class="detail-pane" aria-label=move || title.get()>
            <header class="detail-head">
                <h2>{move || title.get()}</h2>
                <Tooltip label="Close the detail">
                    <A href=move || close.get() attr:class="icon-button" attr:aria-label="Close the detail">
                        <Svg glyph=Glyph::X />
                    </A>
                </Tooltip>
            </header>
            <div class="detail-body">{children()}</div>
        </aside>
    }
}

/// A trail of links to the pages above this one, `(href, label)` each, ending with `here`, the page itself. Every page
/// below a list has one.
#[component]
pub fn Crumbs(trail: Vec<(String, String)>, #[prop(into)] here: String) -> impl IntoView {
    view! {
        <nav class="crumbs" aria-label="Breadcrumb">
            <ol>
                {trail
                    .into_iter()
                    .map(|(href, label)| {
                        view! {
                            <li>
                                <A href=href>{label}</A>
                                <Svg glyph=Glyph::ChevronRight />
                            </li>
                        }
                    })
                    .collect_view()}
                <li aria-current="page">{here}</li>
            </ol>
        </nav>
    }
}
