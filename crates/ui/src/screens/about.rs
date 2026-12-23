use gloo_net::http::Request;
use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::use_location;

use crate::app::Loading;
use crate::model::is_plain_text;
use crate::parts::message::{Live, Message, MessageKind};

const RETOOL: &str = "https://github.com/unexpectedpanda/retool";
const CLONE_LISTS: &str = "https://github.com/unexpectedpanda/retool-clonelists-metadata";
const PROGETTO_SNAPS: &str = "https://www.progettosnaps.net/support/";
const SUPPORT_MIRROR: &str = "https://github.com/AntoPISA/MAME_SupportFiles";
const CURATED_LIST: &str = "https://github.com/zr00da/curated-mame-arcade-romset";
const CHD_RS: &str = "https://github.com/SnowflakePowered/chd-rs";

/// A licence text shipped beside the workbench's bundle, under `/licences/`, or beside the fonts it covers.
struct Licence {
    title: &'static str,
    file: &'static str,
    /// Where to read it when this build does not ship it; Stage Select's own is in its source.
    upstream: Option<&'static str>,
}

const LICENCES: &[Licence] = &[
    Licence {
        title: "Stage Select: MIT License",
        file: "/licences/stage-select.txt",
        upstream: None,
    },
    Licence {
        title: "Retool: BSD 3-Clause License",
        file: "/licences/retool.txt",
        upstream: Some("https://github.com/unexpectedpanda/retool/blob/main/LICENSE"),
    },
    Licence {
        title: "Retool clone lists and metadata: BSD 3-Clause License",
        file: "/licences/retool-clonelists-metadata.txt",
        upstream: Some(
            "https://github.com/unexpectedpanda/retool-clonelists-metadata/blob/main/LICENSE",
        ),
    },
    Licence {
        title: "chd-rs, by Ronny Chan: BSD 3-Clause License",
        file: "/licences/chd-rs.txt",
        upstream: Some("https://github.com/SnowflakePowered/chd-rs/blob/master/LICENSE.md"),
    },
    Licence {
        title: "chdman, from MAME: GNU General Public License, version 2",
        file: "/licences/mame.txt",
        upstream: Some("https://github.com/mamedev/mame/blob/master/COPYING"),
    },
    Licence {
        title: "curated-mame-arcade-romset: The Unlicense",
        file: "/licences/curated-mame-arcade-romset.txt",
        upstream: Some("https://github.com/zr00da/curated-mame-arcade-romset/blob/master/LICENSE"),
    },
    Licence {
        title: "Lucide icons: ISC License",
        file: "/licences/lucide.txt",
        upstream: Some("https://github.com/lucide-icons/lucide/blob/main/LICENSE"),
    },
    Licence {
        title: "Chakra Petch, the workbench's title font: SIL Open Font License",
        file: "/fonts/ChakraPetch-OFL.txt",
        upstream: Some("https://github.com/google/fonts/blob/main/ofl/chakrapetch/OFL.txt"),
    },
    Licence {
        title: "Stage Sans and Stage Mono, the workbench's text fonts: IBM Plex Sans and IBM Plex Mono by IBM, renamed \
                because the workbench's subset is a modified version. SIL Open Font License",
        file: "/fonts/IBMPlex-OFL.txt",
        upstream: Some("https://github.com/IBM/plex/blob/master/LICENSE.txt"),
    },
];

/// The text at `file`, or `None` when the bundle does not have it: the Service then answers with the workbench's
/// page instead.
async fn fetch(file: &'static str) -> Option<String> {
    let response = Request::get(file).send().await.ok()?;
    let plain = is_plain_text(response.headers().get("content-type").as_deref());
    if !response.ok() || !plain {
        return None;
    }
    response.text().await.ok()
}

/// Settings › About: where selection comes from, how its default orders work, and the licences of Stage Select and of the projects
/// it is derived from.
#[component]
pub fn About() -> impl IntoView {
    let hash = Hash(StoredValue::new(use_location().hash.get_untracked()));
    request_animation_frame(move || hash.scroll());
    provide_context(hash);
    view! {
        <p>
            "Stage Select audits your source sets against DAT files and records exactly what was verified, and against which DAT revision."
        </p>
        <p>
            <A href="/welcome">"Set up Stage Select: the first-run steps"</A>
        </p>
        <section aria-labelledby="selection-title">
            <h3 id="selection-title">"Where selection comes from"</h3>
            <p>
                "Selection is derived from " <a href=RETOOL>"Retool"</a>
                ", with the community-maintained " <a href=CLONE_LISTS>"Retool clone lists and metadata"</a>
                ". Stage Select's selection engine is a port of Retool, built into Stage Select: it selects as Retool does, offline, with a pinned copy of the clone lists and metadata, and explains each choice from the trace Retool would print. Both projects are published under the BSD 3-Clause License, shown below."
            </p>
            <p class="note">
                "To see the clone-list commit this build is pinned to, run " <code>"stage-select --version"</code>
                "."
            </p>
        </section>
        <section id="support-files" aria-labelledby="support-files-title">
            <h3 id="support-files-title">"MAME support files"</h3>
            <p>
                "When you turn on fetching from MAME, Stage Select fetches catver.ini, languages.ini and bestgames.ini from "
                <a href=PROGETTO_SNAPS>"progetto-SNAPS"</a>
                ". Its maintainer curates them for each MAME release: every machine's category, its languages and its rating. Stage Select reads them to select arcade machines. They are fetched from the maintainer's own "
                <a href=SUPPORT_MIRROR>"GitHub mirror"</a>
                ", never shipped with Stage Select, and the copyright in them stays with progetto-SNAPS. Our thanks to progetto-SNAPS and its maintainer."
            </p>
        </section>
        <section id="curated-list" aria-labelledby="curated-list-title">
            <h3 id="curated-list-title">"The curated list of arcade games"</h3>
            <p>
                "An arcade selection can keep to " <a href=CURATED_LIST>"curated-mame-arcade-romset"</a>
                ", a hand-picked list of arcade games: when you turn it on, your selection keeps only the families it names, and prefers the machine it names in each. Stage Select ships a pinned copy of the list, which its author has released into the public domain under the Unlicense, shown below. Our thanks to its author."
            </p>
        </section>
        <section id="chd" aria-labelledby="chd-title">
            <h3 id="chd-title">"Reading CHDs"</h3>
            <p>
                "Stage Select reads every CHD itself: it expands every hunk and checks each one's CRC, hashes a disk's against the SHA-1s its header records, and takes a disc's tracks from it to check each against the DAT. It expands each hunk with the codecs of "
                <a href=CHD_RS>"chd-rs"</a>
                ", by Ronny Chan, published under the BSD 3-Clause License, shown below. chdman, from MAME, makes the CHDs a build stores your discs as. Our thanks to both projects."
            </p>
        </section>
        <section id="default-orders" aria-labelledby="default-orders-title">
            <h3 id="default-orders-title">"The default orders"</h3>
            <p>
                "When you leave the region order or the video order of a selection profile empty, for the whole profile or for one system, selection uses the default order. Your selection profile lists it in full: open \"The default order\" under the setting."
            </p>
            <p>
                "The default region order puts USA first, then the regions whose games are most often in English, then the rest of the world. The default video order prefers NTSC, then PAL. So the defaults suit English speakers."
            </p>
            <p>
                "They are Retool's own default orders, the ones its \"Use default order for English speakers\" button fills in. Stage Select uses them as the pinned copy of the clone lists and metadata ships them, and does not change them."
            </p>
            <p>
                "To prefer other regions, open a " <A href="/profiles">"selection profile"</A>
                " and choose \"Start from the default order\", then move, add or remove regions. A region you leave out of your own order is not selected. \"Reset to the default order\" empties the order again, so the default applies."
            </p>
        </section>
        <section aria-labelledby="licences-title">
            <h3 id="licences-title">"Licences"</h3>
            {LICENCES.iter().map(|licence| view! { <LicenceText licence /> }).collect_view()}
        </section>
    }
}

/// The `#` part of the link that opened the page, naming a section.
#[derive(Clone, Copy)]
struct Hash(StoredValue<String>);

impl Hash {
    /// Scrolls to the section. The browser cannot do it itself: the link arrives before the section exists.
    fn scroll(self) {
        let hash = self.0.get_value();
        let id = hash.trim_start_matches('#');
        if let Some(section) = (!id.is_empty())
            .then(|| document().get_element_by_id(id))
            .flatten()
        {
            section.scroll_into_view();
        }
    }
}

#[component]
fn LicenceText(licence: &'static Licence) -> impl IntoView {
    let text = LocalResource::new(move || fetch(licence.file));
    // A licence text that arrives lengthens the page, so the section the link names may only now be reachable.
    let hash = use_context::<Hash>();
    Effect::new(move || {
        if let (true, Some(hash)) = (text.with(Option::is_some), hash) {
            request_animation_frame(move || hash.scroll());
        }
    });
    view! {
        <section class="licence" aria-label=licence.title>
            <h4>{licence.title}</h4>
            {move || match text.get() {
                None => view! { <Loading what="the licence" /> }.into_any(),
                Some(Some(text)) => view! { <pre class="licence-text">{text}</pre> }.into_any(),
                Some(None) => {
                    view! {
                        <Message kind=MessageKind::PROBLEM live=Live::Off>
                            "This build does not include this licence text. "
                            {match licence.upstream {
                                Some(url) => view! { "Read it at " <a href=url>{url}</a> "." }.into_any(),
                                None => "It is the LICENSE file at the root of Stage Select's source.".into_any(),
                            }}
                        </Message>
                    }
                        .into_any()
                }
            }}
        </section>
    }
}
