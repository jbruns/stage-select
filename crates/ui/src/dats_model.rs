//! The DATs screen's pure parts: its tabs (Revisions, Cue packs and Fetching), and the Cue packs tab's rows, what removing a cue pack does and what it
//! did.

use stage_select_api::{CuePackOrigin, CuePackRecord, Dat, RemovedCuePack};

use crate::parts::status::CuePackStatus;
use crate::parts::tabs::tab_link;

/// The URL key that narrows the Cue packs tab to one DAT, as `<provider>/<name>`.
pub const DAT: &str = "dat";

/// A tab of the DATs screen. A new tab goes in [`DatsTab::ALL`] with its key and label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatsTab {
    Revisions,
    CuePacks,
    Fetching,
}

impl DatsTab {
    pub const ALL: [DatsTab; 3] = [DatsTab::Revisions, DatsTab::CuePacks, DatsTab::Fetching];

    /// The tab the URL's `tab` names; Revisions for none, or for one it doesn't know.
    pub fn parse(tab: Option<&str>) -> Self {
        DatsTab::ALL
            .into_iter()
            .find(|t| t.key() == tab)
            .unwrap_or(DatsTab::Revisions)
    }

    /// The `tab` URL value; the revisions, the default, have none.
    pub fn key(self) -> Option<&'static str> {
        match self {
            DatsTab::Revisions => None,
            DatsTab::CuePacks => Some("cue-packs"),
            DatsTab::Fetching => Some("fetching"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DatsTab::Revisions => "Revisions",
            DatsTab::CuePacks => "Cue packs",
            DatsTab::Fetching => "Fetching",
        }
    }
}

/// The Cue packs tab, or with `dat`, the tab narrowed to that DAT: its cue packs, or its row saying it needs one.
/// Where a page that finds a DAT lacking a cue pack sends you to import one.
pub fn cue_packs_href(dat: Option<&str>) -> String {
    let state: Vec<(&str, &str)> = dat.map(|d| (DAT, d)).into_iter().collect();
    tab_link("/dats", DatsTab::CuePacks.key(), &state)
}

/// The Fetching tab: where fetching stands, per provider and system, and where you fetch now.
pub fn fetching_href() -> String {
    tab_link("/dats", DatsTab::Fetching.key(), &[])
}

/// A row of the Cue packs tab: a cue pack, or a DAT whose newest revision lists cue sheets that no cue pack whose file is
/// kept holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CueRow {
    Pack {
        pack: CuePackRecord,
        /// Whether it is the newest cue pack for its DAT.
        newest: bool,
        /// How many other cue packs for its DAT keep their files.
        others_kept: usize,
    },
    Needs {
        dat: String,
        /// How many cue sheets its newest revision lists.
        cue_sheets: u64,
        /// How many of them no cue pack whose file is kept holds, so a repair can't fill them.
        uncovered: u64,
        /// The source sets bound to it, by name.
        source_sets: Vec<String>,
    },
}

impl CueRow {
    pub fn status(&self) -> CuePackStatus {
        match self {
            CueRow::Needs { .. } => CuePackStatus::Needed,
            CueRow::Pack { pack, .. } if pack.blob_present => CuePackStatus::Kept,
            CueRow::Pack { .. } => CuePackStatus::Deleted,
        }
    }

    /// The cue pack it is, or none for a DAT that needs one.
    pub fn pack(&self) -> Option<&CuePackRecord> {
        match self {
            CueRow::Pack { pack, .. } => Some(pack),
            CueRow::Needs { .. } => None,
        }
    }

    pub fn dat(&self) -> &str {
        match self {
            CueRow::Pack { pack, .. } => &pack.dat,
            CueRow::Needs { dat, .. } => dat,
        }
    }
}

/// The Cue packs tab's rows: first each DAT whose newest revision lists cue sheets that no cue pack whose file is kept
/// holds, as the Service matched them by the DAT's checksums, by name, then every cue pack, by DAT and newest first. `sets` are the source sets as `(name, dat)`.
pub fn cue_rows<'a>(
    dats: &[Dat],
    packs: &[CuePackRecord],
    sets: impl IntoIterator<Item = (&'a str, &'a str)> + Clone,
) -> Vec<CueRow> {
    let mut needs: Vec<CueRow> = dats
        .iter()
        .filter_map(|d| {
            // A kept pack whose sheets the newest revision changed is no help: a repair matches each by checksum.
            let newest = d.revisions.last()?;
            let uncovered = newest.cue_sheets_uncovered.filter(|&n| n > 0)?;
            Some(CueRow::Needs {
                dat: d.dat.clone(),
                cue_sheets: newest.cue_sheets.unwrap_or(uncovered),
                uncovered,
                source_sets: sets
                    .clone()
                    .into_iter()
                    .filter(|&(_, dat)| dat == d.dat)
                    .map(|(name, _)| name.to_string())
                    .collect(),
            })
        })
        .collect();
    needs.sort_by(|a, b| a.dat().cmp(b.dat()));
    // Packs list oldest import first, so the last of a DAT's is its newest.
    let mut rows: Vec<(usize, CueRow)> = packs
        .iter()
        .enumerate()
        .map(|(at, pack)| {
            let mine = || packs.iter().enumerate().filter(|(_, p)| p.dat == pack.dat);
            CueRow::Pack {
                pack: pack.clone(),
                newest: mine().all(|(i, _)| i <= at),
                others_kept: mine().filter(|&(i, p)| i != at && p.blob_present).count(),
            }
        })
        .enumerate()
        .collect();
    rows.sort_by(|(a, ra), (b, rb)| ra.dat().cmp(rb.dat()).then(b.cmp(a)));
    needs.extend(rows.into_iter().map(|(_, r)| r));
    needs
}

/// "1 cue sheet", "2 cue sheets".
pub fn sheets(n: u64) -> String {
    match n {
        1 => "1 cue sheet".into(),
        n => format!("{n} cue sheets"),
    }
}

/// The DAT a cue pack import starts with chosen: `wanted`, when `dats` lists it; otherwise none, so you choose one
/// rather than have a pack bound to a DAT you didn't mean.
pub fn chosen_dat<'a>(dats: &'a [Dat], wanted: Option<&str>) -> Option<&'a str> {
    let wanted = wanted?;
    dats.iter().map(|d| d.dat.as_str()).find(|&d| d == wanted)
}

/// Why a DAT needs a cue pack: how many cue sheets its newest revision lists, and how many of them no kept cue pack
/// holds.
pub fn needed_sheets(cue_sheets: u64, uncovered: u64) -> String {
    let listed = sheets(cue_sheets);
    if uncovered >= cue_sheets {
        format!("Its newest revision lists {listed}, and no cue pack whose file is kept holds them")
    } else {
        format!(
            "Its newest revision lists {listed}, and no cue pack whose file is kept holds {uncovered} of them"
        )
    }
}

/// How a cue pack came into the store, as a cell says it.
pub fn origin_label(origin: CuePackOrigin) -> &'static str {
    match origin {
        CuePackOrigin::Import => "Imported",
        CuePackOrigin::Fetch => "Fetched",
    }
}

/// What you're told removing `pack` does, before you confirm: what is deleted, what its DAT's repairs then use, and
/// whether a fetch may bring it back.
pub fn removal_consequences(pack: &CuePackRecord, newest: bool, others_kept: usize) -> String {
    let dat = &pack.dat;
    let mut text = format!(
        "Remove cue pack {} for {dat}? It leaves this list and the store deletes its copy of the file. No game \
         file is touched.",
        pack.file
    );
    if newest {
        text.push_str(" It's the newest cue pack for this DAT, so the one before it, if any, becomes the newest.");
    }
    if pack.blob_present {
        text.push_str(&match others_kept {
            0 => format!(
                " No other cue pack for {dat} keeps its file, so a repair can't fill its cue sheets until you \
                 import one."
            ),
            1 => " A repair goes on using the other cue pack for this DAT whose file is kept.".to_string(),
            n => format!(" A repair goes on using the {n} other cue packs for this DAT whose files are kept."),
        });
    }
    if pack.origin == CuePackOrigin::Fetch {
        text.push_str(" The next fetch of this DAT's cue pack may bring it back.");
    } else {
        text.push_str(" Importing the same file again adds it back.");
    }
    text
}

/// What removing a cue pack did.
pub fn removed_message(removed: &RemovedCuePack) -> String {
    let p = &removed.pack;
    let left = if removed.kept == 0 {
        format!(
            " No cue pack for {} keeps its file now: import one so a repair can fill its cue sheets.",
            p.dat
        )
    } else {
        String::new()
    };
    format!("Removed cue pack {} for {}.{left}", p.file, p.dat)
}

#[cfg(test)]
mod tests {
    use stage_select_api::{DatFormat, DatRevisionRecord};

    use super::*;

    const PSX: &str = "Redump/Sony - PlayStation";
    const PCE: &str = "Redump/NEC - PC Engine CD";
    const GB: &str = "No-Intro/Nintendo - Game Boy";

    /// A DAT of one revision listing `cue_sheets`, of which no kept cue pack holds `uncovered`.
    fn dat(name: &str, cue_sheets: Option<u64>, uncovered: Option<u64>) -> Dat {
        let (provider, native) = name.split_once('/').unwrap();
        Dat {
            dat: name.into(),
            format: DatFormat::Logiqx,
            provider: Some(provider.into()),
            name: native.into(),
            revisions: vec![DatRevisionRecord {
                sha256: "a".repeat(64),
                dat: name.into(),
                format: DatFormat::Logiqx,
                provider: Some(provider.into()),
                name: native.into(),
                description: None,
                author: None,
                homepage: None,
                header_url: None,
                version: "1".into(),
                date: None,
                file: format!("{native}.dat"),
                imported_at: "2026-11-01T10:00:00Z".into(),
                source_url: None,
                blob_present: true,
                cue_sheets,
                cue_sheets_uncovered: uncovered,
                blockers: None,
            }],
        }
    }

    fn pack(sha: &str, dat: &str, kept: bool) -> CuePackRecord {
        CuePackRecord {
            sha256: sha.repeat(64),
            dat: dat.into(),
            file: format!("{sha}.zip"),
            source_url: None,
            origin: CuePackOrigin::Import,
            cues: 2,
            imported_at: "2026-11-02T10:00:00Z".into(),
            blob_present: kept,
        }
    }

    fn shown(rows: &[CueRow]) -> Vec<(CuePackStatus, String, String)> {
        rows.iter()
            .map(|r| {
                let file = r.pack().map(|p| p.file.clone()).unwrap_or_default();
                (r.status(), r.dat().to_string(), file)
            })
            .collect()
    }

    #[test]
    fn a_kept_cue_pack_without_every_cue_sheet_of_the_newest_revision_leaves_its_dat_needing_one() {
        // Revision 2 changed the only cue sheet's checksum, so the kept pack, which holds revision 1's, can't fill it.
        let mut catalogue = dat(PSX, Some(1), Some(0));
        let mut current = catalogue.revisions[0].clone();
        current.sha256 = "b".repeat(64);
        current.version = "2".into();
        current.cue_sheets_uncovered = Some(1);
        catalogue.revisions.push(current);
        let mut previous = pack("c", PSX, true);
        previous.cues = 1;

        let rows = cue_rows(&[catalogue], &[previous], [("psx", PSX)]);

        assert_eq!(
            shown(&rows),
            [
                (CuePackStatus::Needed, PSX.to_string(), String::new()),
                (CuePackStatus::Kept, PSX.to_string(), "c.zip".to_string()),
            ]
        );
        assert!(matches!(
            rows[0],
            CueRow::Needs {
                cue_sheets: 1,
                uncovered: 1,
                ..
            }
        ));
    }

    #[test]
    fn a_dat_listing_cue_sheets_with_no_kept_cue_pack_needs_one_and_leads_the_list() {
        let dats = [
            dat(PSX, Some(1200), Some(0)),
            dat(PCE, Some(400), Some(400)),
            dat(GB, Some(0), None),
            dat("Redump/Uncounted", None, None),
        ];
        let packs = [
            pack("a", PSX, false),
            pack("b", PSX, true),
            pack("c", PCE, false),
        ];
        let sets = [("pce", PCE), ("psx", PSX), ("pce-jp", PCE)];

        let rows = cue_rows(&dats, &packs, sets.iter().copied());

        use CuePackStatus::*;
        assert_eq!(
            shown(&rows),
            [
                (Needed, PCE.to_string(), String::new()),
                (Deleted, PCE.to_string(), "c.zip".to_string()),
                (Kept, PSX.to_string(), "b.zip".to_string()),
                (Deleted, PSX.to_string(), "a.zip".to_string()),
            ]
        );
        assert_eq!(
            rows[0],
            CueRow::Needs {
                dat: PCE.into(),
                cue_sheets: 400,
                uncovered: 400,
                source_sets: vec!["pce".into(), "pce-jp".into()],
            }
        );
        let CueRow::Pack {
            newest,
            others_kept,
            ..
        } = &rows[3]
        else {
            panic!("{:?}", rows[3]);
        };
        assert_eq!((*newest, *others_kept), (false, 1));
        assert!(matches!(
            rows[2],
            CueRow::Pack {
                newest: true,
                others_kept: 0,
                ..
            }
        ));
    }

    #[test]
    fn an_import_for_a_dat_no_longer_listed_starts_with_no_dat_chosen() {
        let dats = [dat(PCE, Some(1), Some(1)), dat(PSX, Some(1), Some(0))];
        assert_eq!(chosen_dat(&dats, Some(PSX)), Some(PSX));
        assert_eq!(chosen_dat(&dats, Some(GB)), None, "never another DAT");
        assert_eq!(chosen_dat(&dats, None), None);
    }

    #[test]
    fn the_tabs_keep_revisions_as_the_default_and_link_to_one_dats_cue_packs() {
        assert_eq!(DatsTab::parse(None), DatsTab::Revisions);
        assert_eq!(DatsTab::parse(Some("cue-packs")), DatsTab::CuePacks);
        assert_eq!(DatsTab::parse(Some("other")), DatsTab::Revisions);
        for tab in DatsTab::ALL {
            assert_eq!(DatsTab::parse(tab.key()), tab);
        }
        assert_eq!(cue_packs_href(None), "/dats?tab=cue-packs");
        assert_eq!(
            cue_packs_href(Some(PCE)),
            "/dats?tab=cue-packs&dat=Redump%2FNEC%20-%20PC%20Engine%20CD"
        );
    }

    #[test]
    fn the_fetching_tab_has_its_own_link() {
        assert_eq!(DatsTab::parse(Some("fetching")), DatsTab::Fetching);
        assert_eq!(fetching_href(), "/dats?tab=fetching");
    }

    #[test]
    fn confirming_a_removal_says_what_repairs_use_after_and_whether_it_comes_back() {
        let only = pack("a", PCE, true);
        let text = removal_consequences(&only, true, 0);
        assert!(
            text.starts_with("Remove cue pack a.zip for Redump/NEC - PC Engine CD?"),
            "{text}"
        );
        assert!(text.contains("No game file is touched"), "{text}");
        assert!(
            text.contains("the one before it, if any, becomes the newest"),
            "{text}"
        );
        assert!(
            text.contains("a repair can't fill its cue sheets until you import one"),
            "{text}"
        );
        assert!(
            text.contains("Importing the same file again adds it back"),
            "{text}"
        );

        let fetched = CuePackRecord {
            origin: CuePackOrigin::Fetch,
            ..pack("b", PCE, true)
        };
        let text = removal_consequences(&fetched, false, 2);
        assert!(!text.contains("newest"), "{text}");
        assert!(
            text.contains("the 2 other cue packs for this DAT whose files are kept"),
            "{text}"
        );
        assert!(
            text.contains("The next fetch of this DAT's cue pack may bring it back"),
            "{text}"
        );

        let gone = removal_consequences(&pack("c", PCE, false), false, 0);
        assert!(
            !gone.contains("repair"),
            "a pack without its file changes no repair: {gone}"
        );
    }

    #[test]
    fn a_removal_says_when_its_dat_has_no_kept_cue_pack_left() {
        let last = RemovedCuePack {
            pack: pack("a", PCE, true),
            kept: 0,
        };
        assert_eq!(
            removed_message(&last),
            "Removed cue pack a.zip for Redump/NEC - PC Engine CD. No cue pack for Redump/NEC - PC Engine CD keeps \
             its file now: import one so a repair can fill its cue sheets."
        );
        let more = RemovedCuePack { kept: 1, ..last };
        assert_eq!(
            removed_message(&more),
            "Removed cue pack a.zip for Redump/NEC - PC Engine CD."
        );
        assert_eq!(sheets(1), "1 cue sheet");
        assert_eq!(
            needed_sheets(400, 400),
            "Its newest revision lists 400 cue sheets, and no cue pack whose file is kept holds them"
        );
        assert_eq!(
            needed_sheets(1200, 3),
            "Its newest revision lists 1200 cue sheets, and no cue pack whose file is kept holds 3 of them"
        );
        assert_eq!(sheets(3), "3 cue sheets");
    }
}
