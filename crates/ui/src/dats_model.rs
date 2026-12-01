//! The DATs screen's pure parts: its two views (Revisions and Cue packs), the Revisions rows and what deleting DAT
//! Revisions from them covers and refuses, and the Cue packs rows, what removing a cue pack does and what it
//! did.

use std::collections::BTreeMap;

use stage_select_api::fetch::FetchStatus;
use stage_select_api::{
    CuePackOrigin, CuePackRecord, Dat, DatRevisionRecord, DeletionBlocker, DeletionBlockerKind,
    RemovedCuePack,
};

use crate::fetch_model::{FetchRow, Fetched, fetch_rows};
use crate::model::revision_label;
use crate::parts::plan_model::Does;
use crate::parts::review_model::DirectReview;
use crate::parts::status::CuePackStatus;
use crate::parts::tabs::tab_link;

/// The URL key that narrows the Cue packs view to one DAT, as `<provider>/<name>`.
pub const DAT: &str = "dat";

/// A view of the DATs screen, kept in the URL's `tab`: the Revisions list, which carries fetching too, or the Cue packs
/// list. A new view goes in [`DatsTab::ALL`] with its key and label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatsTab {
    Revisions,
    CuePacks,
}

impl DatsTab {
    pub const ALL: [DatsTab; 2] = [DatsTab::Revisions, DatsTab::CuePacks];

    /// The view the URL's `tab` names; Revisions for none, or for one it doesn't know, such as the Fetching tab's
    /// old `fetching`, whose rows are the Revisions list's now.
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
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DatsTab::Revisions => "Revisions",
            DatsTab::CuePacks => "Cue packs",
        }
    }
}

/// The Cue packs view, or with `dat`, the view narrowed to that DAT: its cue packs, or its row saying it needs one.
/// Where a page that finds a DAT lacking a cue pack sends you to import one.
pub fn cue_packs_href(dat: Option<&str>) -> String {
    let state: Vec<(&str, &str)> = dat.map(|d| (DAT, d)).into_iter().collect();
    tab_link("/dats", DatsTab::CuePacks.key(), &state)
}

/// Where fetching stands, per provider and DAT, and where you fetch now: the Revisions list.
pub fn fetching_href() -> String {
    "/dats".to_string()
}

/// The URL key naming the revision a DAT's open row shows, once a link to that revision has opened its DAT's row.
pub const REVISION: &str = "revision";

/// The Revisions view with DAT `dat`'s row open: its revisions, and where fetching it stands.
pub fn dat_href(dat: &str) -> String {
    tab_link("/dats", None, &[("row", dat)])
}

/// The Revisions view open on one DAT revision, by its SHA-256: [`resolve_row`] opens its DAT's row, showing it.
pub fn revision_href(sha256: &str) -> String {
    tab_link("/dats", None, &[("row", sha256)])
}

/// What a link's open row `key` opens when it names no row but a DAT revision, by its SHA-256: that revision's DAT's
/// row, and the revision. `None` when `key` is a row's own key, or no revision of the rows.
pub fn resolve_row(rows: &[DatRow], key: &str) -> Option<(String, String)> {
    if rows.iter().any(|r| r.key() == key) {
        return None;
    }
    rows.iter().find_map(|r| {
        let item = r.item()?;
        item.dat
            .revisions
            .iter()
            .any(|rev| rev.sha256 == key)
            .then(|| (r.key(), key.to_string()))
    })
}

/// A row of the Cue packs view: a cue pack, or a DAT whose newest revision lists cue sheets that no cue pack whose
/// file is kept holds.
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

    /// Stable and unique: a cue pack's SHA-256, or `needs:` and the DAT.
    pub fn key(&self) -> String {
        match self {
            CueRow::Pack { pack, .. } => pack.sha256.clone(),
            CueRow::Needs { dat, .. } => format!("needs:{dat}"),
        }
    }
}

/// The Cue packs view's rows: first each DAT whose newest revision lists cue sheets that no cue pack whose file is kept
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

/// What removing cue packs does, as its review counts it.
pub const REMOVES: Does = Does::new("Removes", "cue pack", "cue packs");

/// Why a Cue packs row can't be removed: a DAT that needs a cue pack is no cue pack.
fn not_removable(row: &CueRow) -> Option<String> {
    matches!(row, CueRow::Needs { .. }).then(|| NOT_A_PACK.to_string())
}

/// The review of removing the checked Cue packs `rows`, in list order: each cue pack goes ahead, as only the Service
/// can tell whether a repair plan refers to it or a fetch is bringing it, and each DAT that needs one is refused.
pub fn removal(rows: &[CueRow]) -> DirectReview {
    DirectReview::new(
        REMOVES,
        "remove",
        rows.iter().map(|r| (r.key(), not_removable(r))),
    )
}

/// Why the selection bar refuses removing the checked `rows`: when none of them is a cue pack.
pub fn removal_refused(rows: &[CueRow]) -> Option<String> {
    if rows.iter().any(|r| not_removable(r).is_none()) {
        return None;
    }
    let mut reasons: Vec<String> = rows.iter().filter_map(not_removable).collect();
    reasons.dedup();
    reasons.pop()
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

/// An Audit that refers to a DAT Revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedBy {
    pub audit: i64,
    pub source_set: String,
    pub pruned: bool,
}

/// A DAT on the Revisions list, with everything about it the page shows: its revisions, the Source Sets bound to it and
/// the Audits that use each revision, its cue packs, and where fetching it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatItem {
    /// The DAT and its revisions, oldest first.
    pub dat: Dat,
    /// The Source Sets bound to it, by name.
    pub source_sets: Vec<String>,
    /// The Audits of every Source Set's history, by the SHA-256 of the revision each used.
    pub used_by: BTreeMap<String, Vec<UsedBy>>,
    /// Its cue packs, oldest import first.
    pub cue_packs: Vec<CuePackRecord>,
    /// Where fetching it stands, when a provider fetches it.
    pub fetch: Option<FetchRow>,
}

impl DatItem {
    /// Its newest revision.
    pub fn newest(&self) -> Option<&DatRevisionRecord> {
        self.dat.revisions.last()
    }

    /// Its revisions, newest first.
    pub fn newest_first(&self) -> impl Iterator<Item = &DatRevisionRecord> {
        self.dat.revisions.iter().rev()
    }

    /// Whether it needs a cue pack, has one whose file is kept, or has only cue packs whose files were deleted; none
    /// when it lists no cue sheet and has no cue pack.
    pub fn cue(&self) -> Option<CuePackStatus> {
        let uncovered = self
            .newest()
            .and_then(|r| r.cue_sheets_uncovered)
            .unwrap_or(0);
        if uncovered > 0 {
            Some(CuePackStatus::Needed)
        } else if self.cue_packs.iter().any(|p| p.blob_present) {
            Some(CuePackStatus::Kept)
        } else if self.cue_packs.is_empty() {
            None
        } else {
            Some(CuePackStatus::Deleted)
        }
    }

    /// The Audits that use `sha256`, newest first.
    pub fn audits_of(&self, sha256: &str) -> Vec<&UsedBy> {
        let mut audits: Vec<&UsedBy> = self.used_by.get(sha256).into_iter().flatten().collect();
        audits.sort_by_key(|a| std::cmp::Reverse(a.audit));
        audits
    }
}

/// A row of the Revisions list: a DAT, or something a provider fetches that is no DAT you have, such as MAME's release
/// check, its support files, a provider that fetches nothing, or a DAT followed but not imported yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatRow {
    Dat(Box<DatItem>),
    Fetch(FetchRow),
}

impl DatRow {
    pub fn key(&self) -> String {
        match self {
            DatRow::Dat(item) => item.dat.dat.clone(),
            DatRow::Fetch(row) => format!("fetch:{}", row.key()),
        }
    }

    /// Where fetching it stands, when a provider fetches it.
    pub fn fetch(&self) -> Option<&FetchRow> {
        match self {
            DatRow::Dat(item) => item.fetch.as_ref(),
            DatRow::Fetch(row) => Some(row),
        }
    }

    pub fn item(&self) -> Option<&DatItem> {
        match self {
            DatRow::Dat(item) => Some(item),
            DatRow::Fetch(_) => None,
        }
    }
}

/// The Revisions list's rows: each DAT, as the catalogue orders them, with where fetching it stands, then what each
/// provider fetches that is no DAT you have. `sets` are the Source Sets as `(name, dat)`; `used_by` the Audits by the
/// revision each used; `fetch` where fetching stands, once loaded.
pub fn dat_rows(
    dats: Vec<Dat>,
    sets: &[(String, String)],
    packs: &[CuePackRecord],
    mut used_by: BTreeMap<String, Vec<UsedBy>>,
    fetch: Option<&FetchStatus>,
) -> Vec<DatRow> {
    let mut fetched: Vec<FetchRow> = fetch.map(fetch_rows).unwrap_or_default();
    let mut rows: Vec<DatRow> = dats
        .into_iter()
        .map(|dat| {
            let fetch = fetched
                .iter()
                .position(|f| matches!(&f.fetched, Fetched::System(s) if s.dat == dat.dat))
                .map(|at| fetched.remove(at));
            let used_by = (dat.revisions.iter())
                .filter_map(|r| Some((r.sha256.clone(), used_by.remove(&r.sha256)?)))
                .collect();
            DatRow::Dat(Box::new(DatItem {
                source_sets: (sets.iter())
                    .filter(|(_, d)| *d == dat.dat)
                    .map(|(name, _)| name.clone())
                    .collect(),
                used_by,
                cue_packs: packs.iter().filter(|p| p.dat == dat.dat).cloned().collect(),
                fetch,
                dat,
            }))
        })
        .collect();
    rows.extend(fetched.into_iter().map(DatRow::Fetch));
    rows
}

/// What deleting DAT Revisions from the Revisions list covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deleting {
    /// Every revision of each checked DAT but its newest.
    Older,
    /// Every revision of each checked DAT, so the DAT leaves the list.
    Whole,
    /// The one revision whose SHA-256 this is.
    One(String),
}

impl Deleting {
    /// The action's label, on the bar and a row: it opens a review.
    pub fn label(&self) -> &'static str {
        match self {
            Deleting::Older => "Delete older revisions…",
            Deleting::Whole => "Delete the DAT…",
            Deleting::One(_) => "Delete…",
        }
    }

    /// Why you can't take the action, as its disabled button says it: "Can't delete the DAT. …".
    pub fn refused(&self, why: &str) -> String {
        let action = match self {
            Deleting::Older => "delete older revisions",
            Deleting::Whole => "delete the DAT",
            Deleting::One(_) => "delete this revision",
        };
        format!("Can't {action}. {why}")
    }

    /// What the review is titled.
    pub fn title(&self) -> &'static str {
        match self {
            Deleting::Older => "Delete older revisions",
            Deleting::Whole => "Delete the DAT",
            Deleting::One(_) => "Delete a revision",
        }
    }
}

/// Why a checked row that is no DAT you have is refused in a deletion's review.
pub const NOTHING_TO_DELETE: &str = "It isn't a DAT you have, so there is nothing of it to delete.";

/// Why a DAT that needs a cue pack is refused in a removal's review.
pub const NOT_A_PACK: &str =
    "It's a DAT that needs a cue pack, not a cue pack, so there is nothing to remove.";

/// What a deletion of DAT Revisions does, as its review counts it.
pub const DELETES: Does = Does::new("Deletes", "DAT revision", "DAT revisions");

/// One row of a deletion's review: a DAT Revision it deletes or refuses to, or a checked row it can't delete anything
/// of, with why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletionItem {
    pub key: String,
    /// The DAT it is of, as `<provider>/<name>`, or the checked row's name.
    pub dat: String,
    /// The revision, named by its DAT and version, or the checked row's name.
    pub title: String,
    pub revision: Option<DatRevisionRecord>,
}

/// Why a DAT Revision with `blockers` can't be deleted, in sentences for you to read, or none when it can. A revision
/// whose blockers weren't listed is refused, as nothing says it is safe to delete.
pub fn deletion_refusal(blockers: Option<&[DeletionBlocker]>) -> Option<String> {
    let Some(blockers) = blockers else {
        return Some("The service didn't say what depends on it, so it isn't deleted.".into());
    };
    if blockers.is_empty() {
        return None;
    }
    Some(
        blockers
            .iter()
            .map(|b| {
                let said = sentence(&b.describe());
                match b.kind {
                    DeletionBlockerKind::SourceSet if b.count == 1 => {
                        format!("{said} Unregister it first.")
                    }
                    DeletionBlockerKind::SourceSet => format!("{said} Unregister them first."),
                    _ => said,
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// `clause` as a sentence: its first letter capitalized, ending in a full stop.
pub fn sentence(clause: &str) -> String {
    let mut chars = clause.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// The review of `deleting` over `rows`, the rows checked (or the one row a revision is deleted from), in list order:
/// each DAT Revision it covers, oldest first within each DAT, going ahead or refused by its blockers, and each checked
/// row it can delete nothing of, refused with why. Returns the review and its rows, keyed alike.
pub fn deletion(deleting: &Deleting, rows: &[DatRow]) -> (DirectReview, Vec<DeletionItem>) {
    let mut items: Vec<(DeletionItem, Option<String>)> = Vec::new();
    for row in rows {
        let item = match row {
            DatRow::Dat(item) => item,
            DatRow::Fetch(f) => {
                if !matches!(deleting, Deleting::One(_)) {
                    let what = format!("{}: {}", f.provider.name(), f.what());
                    items.push((
                        DeletionItem {
                            key: row.key(),
                            dat: what.clone(),
                            title: what,
                            revision: None,
                        },
                        Some(NOTHING_TO_DELETE.into()),
                    ));
                }
                continue;
            }
        };
        let revisions = &item.dat.revisions;
        let covered: Vec<&DatRevisionRecord> = match deleting {
            Deleting::Older => revisions
                .iter()
                .take(revisions.len().saturating_sub(1))
                .collect(),
            Deleting::Whole => revisions.iter().collect(),
            Deleting::One(sha) => revisions.iter().filter(|r| r.sha256 == *sha).collect(),
        };
        if covered.is_empty() && *deleting == Deleting::Older {
            items.push((
                DeletionItem {
                    key: row.key(),
                    dat: item.dat.dat.clone(),
                    title: item.dat.name.clone(),
                    revision: None,
                },
                Some("It has only its newest revision, which this keeps.".into()),
            ));
        }
        for r in covered {
            items.push((
                DeletionItem {
                    key: r.sha256.clone(),
                    dat: r.dat.clone(),
                    title: revision_label(r),
                    revision: Some(r.clone()),
                },
                deletion_refusal(r.blockers.as_deref()),
            ));
        }
    }
    let review = DirectReview::new(
        DELETES,
        "delete",
        items.iter().map(|(d, why)| (d.key.clone(), why.clone())),
    );
    (review, items.into_iter().map(|(d, _)| d).collect())
}

/// Why the selection bar refuses `deleting` for the checked `rows`: when it would delete nothing, the reason. A source
/// set using a DAT leads, named, whatever else also refuses a revision; nothing when it deletes at least one revision,
/// the rest refused in its review.
pub fn deletion_refused(deleting: &Deleting, rows: &[DatRow]) -> Option<String> {
    let (review, items) = deletion(deleting, rows);
    if !review.going().is_empty() || review.items.is_empty() {
        return None;
    }
    let mut sets: Vec<&str> = (items.iter())
        .filter_map(|d| d.revision.as_ref()?.blockers.as_ref())
        .flatten()
        .filter(|b| b.kind == DeletionBlockerKind::SourceSet)
        .flat_map(|b| b.names.iter().map(String::as_str))
        .collect();
    sets.sort_unstable();
    sets.dedup();
    let dats = rows.iter().filter(|r| r.item().is_some()).count();
    if !sets.is_empty() {
        return Some(if dats == 1 {
            let blocker = DeletionBlocker {
                kind: DeletionBlockerKind::SourceSet,
                count: sets.len() as u64,
                names: sets.iter().map(|s| s.to_string()).collect(),
            };
            deletion_refusal(Some(&[blocker])).unwrap_or_default()
        } else {
            format!(
                "Source sets use these DATs ({}). Unregister them first.",
                sets.join(", ")
            )
        });
    }
    let mut reasons: Vec<&str> = (review.items.iter())
        .filter_map(|i| i.refused.as_deref())
        .collect();
    reasons.sort_unstable();
    reasons.dedup();
    match reasons.as_slice() {
        [one] => Some((*one).to_string()),
        _ => Some(match deleting {
            Deleting::Older => {
                "None of these DATs has an older revision you can delete. Open one to see why."
                    .into()
            }
            _ => "Every revision of these DATs is in use. Open one to see why.".into(),
        }),
    }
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
    fn fetching_is_on_the_revisions_view_and_an_old_fetching_link_opens_it() {
        assert_eq!(DatsTab::ALL, [DatsTab::Revisions, DatsTab::CuePacks]);
        assert_eq!(DatsTab::parse(Some("fetching")), DatsTab::Revisions);
        assert_eq!(fetching_href(), "/dats");
    }

    #[test]
    fn a_refused_deletion_says_which_and_keeps_dat_in_capitals() {
        assert_eq!(
            Deleting::Whole.refused("Unregister it first."),
            "Can't delete the DAT. Unregister it first."
        );
        assert_eq!(
            Deleting::Older.refused("Why."),
            "Can't delete older revisions. Why."
        );
        assert_eq!(
            Deleting::One("a".into()).refused("Why."),
            "Can't delete this revision. Why."
        );
    }

    #[test]
    fn a_link_opens_a_dats_row_or_one_revision_in_it() {
        assert_eq!(dat_href(PSX), "/dats?row=Redump%2FSony%20-%20PlayStation");
        assert_eq!(
            revision_href(&"a".repeat(64)),
            format!("/dats?row={}", "a".repeat(64))
        );
    }

    #[test]
    fn a_revisions_sha256_in_the_row_opens_its_dats_row_showing_that_revision() {
        let rows = vec![
            row(dat_of(
                PSX,
                &[
                    revision(PSX, "a", "1", vec![]),
                    revision(PSX, "b", "2", vec![]),
                ],
            )),
            row(dat_of(GB, &[revision(GB, "c", "1", vec![])])),
        ];

        assert_eq!(
            resolve_row(&rows, &"a".repeat(64)),
            Some((PSX.to_string(), "a".repeat(64))),
            "an older revision opens its DAT's row"
        );
        assert_eq!(
            resolve_row(&rows, &"c".repeat(64)),
            Some((GB.to_string(), "c".repeat(64)))
        );
        assert_eq!(
            resolve_row(&rows, PSX),
            None,
            "a DAT's own key is left as it is"
        );
        assert_eq!(
            resolve_row(&rows, &"d".repeat(64)),
            None,
            "no revision of any DAT"
        );
        assert_eq!(
            resolve_row(&[], &"a".repeat(64)),
            None,
            "nothing loaded yet"
        );
    }

    #[test]
    fn removing_cue_packs_goes_ahead_on_each_pack_and_refuses_a_dat_that_needs_one() {
        let rows = cue_rows(
            &[dat(PCE, Some(2), Some(2))],
            &[pack("a", PSX, true), pack("b", PSX, false)],
            [("pce", PCE)],
        );

        let review = removal(&rows);

        assert_eq!(
            review.going(),
            ["b".repeat(64), "a".repeat(64)],
            "in list order, newest first"
        );
        assert_eq!(
            review.items[0].refused.as_deref(),
            Some(
                "It's a DAT that needs a cue pack, not a cue pack, so there is nothing to remove."
            )
        );
        assert_eq!(review.items[0].key, format!("needs:{PCE}"));
        assert_eq!(
            review.summary(),
            "Removes 2 cue packs. 1 is refused and stays as it is."
        );
        assert_eq!(review.approve_label(), "Approve and remove 2 cue packs");
        assert_eq!(
            removal_refused(&rows[..1]).as_deref(),
            Some(
                "It's a DAT that needs a cue pack, not a cue pack, so there is nothing to remove."
            )
        );
        assert_eq!(removal_refused(&rows), None);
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

    /// The revision `version` of `dat`, its SHA-256 `sha` repeated, with what stops you deleting it.
    fn revision(
        dat: &str,
        sha: &str,
        version: &str,
        blockers: Vec<DeletionBlocker>,
    ) -> DatRevisionRecord {
        let mut r = dat_of(dat, &[]).revisions.remove(0);
        r.sha256 = sha.repeat(64);
        r.version = version.into();
        r.blockers = Some(blockers);
        r
    }

    /// A DAT of `revisions`, oldest first.
    fn dat_of(name: &str, revisions: &[DatRevisionRecord]) -> Dat {
        let mut d = dat(name, None, None);
        if !revisions.is_empty() {
            d.revisions = revisions.to_vec();
        }
        d
    }

    fn blocker(kind: DeletionBlockerKind, names: &[&str]) -> DeletionBlocker {
        DeletionBlocker {
            kind,
            count: names.len().max(1) as u64,
            names: names.iter().map(|n| n.to_string()).collect(),
        }
    }

    fn row(d: Dat) -> DatRow {
        dat_rows(vec![d], &[], &[], BTreeMap::new(), None).remove(0)
    }

    fn going_and_refused(review: &DirectReview) -> (Vec<String>, Vec<(String, String)>) {
        let refused = (review.items.iter())
            .filter_map(|i| Some((i.key.clone(), i.refused.clone()?)))
            .collect();
        (review.going(), refused)
    }

    #[test]
    fn a_registered_source_set_refuses_every_revision_of_its_dat_naming_it_before_anything_is_deleted()
     {
        let alpha = || vec![blocker(DeletionBlockerKind::SourceSet, &["Alpha"])];
        let psx = row(dat_of(
            PSX,
            &[
                revision(PSX, "a", "1", alpha()),
                revision(PSX, "b", "2", alpha()),
            ],
        ));

        let (review, items) = deletion(&Deleting::Whole, std::slice::from_ref(&psx));

        let why = "1 source set uses its DAT (Alpha). Unregister it first.";
        assert_eq!(
            going_and_refused(&review),
            (
                vec![],
                vec![
                    ("a".repeat(64), why.to_string()),
                    ("b".repeat(64), why.to_string())
                ]
            ),
            "every revision, older ones included, oldest first"
        );
        assert_eq!(items[1].title, "Sony - PlayStation 2");
        assert_eq!(
            deletion_refused(&Deleting::Whole, std::slice::from_ref(&psx)).as_deref(),
            Some(why),
            "the bar refuses before any review opens, naming the source set"
        );
        assert_eq!(
            deletion_refused(&Deleting::Older, &[psx]).as_deref(),
            Some(why)
        );
    }

    #[test]
    fn the_bar_names_the_source_sets_even_when_an_audit_also_refuses_a_revision() {
        let set = |name: &str| blocker(DeletionBlockerKind::SourceSet, &[name]);
        let audit = blocker(DeletionBlockerKind::Audit, &[]);
        let psx = row(dat_of(
            PSX,
            &[
                revision(PSX, "a", "1", vec![set("Alpha")]),
                revision(PSX, "b", "2", vec![set("Alpha"), audit.clone()]),
            ],
        ));
        let gb = row(dat_of(
            GB,
            &[revision(GB, "c", "1", vec![set("Beta"), audit])],
        ));

        assert_eq!(
            deletion_refused(&Deleting::Whole, std::slice::from_ref(&psx)).as_deref(),
            Some("1 source set uses its DAT (Alpha). Unregister it first.")
        );
        assert_eq!(
            deletion_refused(&Deleting::Whole, &[psx, gb]).as_deref(),
            Some("Source sets use these DATs (Alpha, Beta). Unregister them first.")
        );
    }

    #[test]
    fn an_audit_not_pruned_refuses_only_the_revision_it_used_and_the_newest_stays() {
        let audit = vec![blocker(DeletionBlockerKind::Audit, &[])];
        let psx = row(dat_of(
            PSX,
            &[
                revision(PSX, "a", "1", audit),
                revision(PSX, "b", "2", vec![]),
                revision(PSX, "c", "3", vec![]),
            ],
        ));

        let (review, items) = deletion(&Deleting::Older, std::slice::from_ref(&psx));

        assert_eq!(
            going_and_refused(&review),
            (
                vec!["b".repeat(64)],
                vec![(
                    "a".repeat(64),
                    "1 audit that isn't pruned uses it.".to_string()
                )]
            )
        );
        assert_eq!(items.len(), 2, "the newest is not in the review");
        assert_eq!(
            deletion_refused(&Deleting::Older, std::slice::from_ref(&psx)),
            None
        );
        assert_eq!(
            review.summary(),
            "Deletes 1 DAT revision. 1 is refused and stays as it is."
        );

        let (whole, _) = deletion(&Deleting::Whole, &[psx]);
        assert_eq!(
            whole.going(),
            ["b".repeat(64), "c".repeat(64)],
            "deleting the DAT deletes what it can, oldest first"
        );
    }

    #[test]
    fn every_checked_row_is_in_the_review_and_one_with_nothing_to_delete_says_why() {
        let gb = row(dat_of(GB, &[revision(GB, "d", "1", vec![])]));
        let psx = row(dat_of(
            PSX,
            &[
                revision(PSX, "a", "1", vec![]),
                revision(PSX, "b", "2", vec![]),
            ],
        ));
        let nothing = DatRow::Fetch(FetchRow {
            provider: crate::fetch_model::Provider {
                provider: stage_select_api::fetch::FetchProvider::Mame,
                enabled: false,
                running: false,
            },
            fetched: Fetched::Nothing,
        });

        let (review, items) = deletion(&Deleting::Older, &[gb.clone(), psx, nothing.clone()]);

        let keys: Vec<_> = items.iter().map(|d| d.key.clone()).collect();
        assert_eq!(
            keys,
            [GB.to_string(), "a".repeat(64), "fetch:mame".to_string()]
        );
        assert_eq!(review.going(), ["a".repeat(64)]);
        assert_eq!(
            review.items[0].refused.as_deref(),
            Some("It has only its newest revision, which this keeps.")
        );
        assert_eq!(
            review.items[2].refused.as_deref(),
            Some("It isn't a DAT you have, so there is nothing of it to delete.")
        );
        assert_eq!(
            deletion_refused(&Deleting::Older, &[gb.clone(), nothing]).as_deref(),
            Some("None of these DATs has an older revision you can delete. Open one to see why.")
        );
        assert_eq!(
            deletion_refused(&Deleting::Older, &[gb]).as_deref(),
            Some("It has only its newest revision, which this keeps.")
        );
    }

    #[test]
    fn deleting_one_revision_covers_it_alone_and_one_whose_blockers_are_unknown_is_refused() {
        let mut unknown = revision(PSX, "a", "1", vec![]);
        unknown.blockers = None;
        let psx = row(dat_of(PSX, &[unknown, revision(PSX, "b", "2", vec![])]));

        let (review, _) = deletion(&Deleting::One("b".repeat(64)), std::slice::from_ref(&psx));
        assert_eq!(going_and_refused(&review), (vec!["b".repeat(64)], vec![]));

        let (review, _) = deletion(&Deleting::One("a".repeat(64)), &[psx]);
        assert_eq!(review.going(), Vec::<String>::new());
        assert!(review.items[0].refused.is_some(), "nothing says it is safe");
    }

    #[test]
    fn each_dat_carries_its_source_sets_audits_cue_packs_and_fetching_and_the_rest_of_fetching_follows()
     {
        use stage_select_api::fetch::{FetchProvider, FetchProviderStatus, FetchSystem};
        let system = |dat: &str| FetchSystem {
            system: Some("x".into()),
            dat: dat.into(),
            source_sets: vec!["Alpha".into()],
            artifacts: vec![],
        };
        let status = FetchStatus {
            providers: vec![FetchProviderStatus {
                provider: FetchProvider::Redump,
                enabled: true,
                running: false,
                release: None,
                systems: vec![system(PSX), system(PCE)],
                support: None,
            }],
        };
        let used = BTreeMap::from([(
            "a".repeat(64),
            vec![UsedBy {
                audit: 4,
                source_set: "Alpha".into(),
                pruned: false,
            }],
        )]);

        let rows = dat_rows(
            vec![dat(PSX, Some(3), Some(3)), dat(GB, None, None)],
            &[("Alpha".into(), PSX.into()), ("Beta".into(), GB.into())],
            &[pack("c", PSX, false), pack("d", GB, false)],
            used,
            Some(&status),
        );

        let keys: Vec<_> = rows.iter().map(DatRow::key).collect();
        assert_eq!(
            keys,
            [
                PSX.to_string(),
                GB.to_string(),
                format!("fetch:redump:{PCE}")
            ],
            "a DAT followed but not imported yet is fetching's own row"
        );
        let psx = rows[0].item().unwrap();
        assert_eq!(psx.source_sets, ["Alpha"]);
        assert_eq!(psx.audits_of(&"a".repeat(64))[0].audit, 4);
        assert_eq!(psx.cue(), Some(CuePackStatus::Needed));
        assert!(matches!(&psx.fetch, Some(f) if f.what() == PSX));
        let gb = rows[1].item().unwrap();
        assert_eq!(
            (gb.cue(), gb.fetch.is_none()),
            (Some(CuePackStatus::Deleted), true)
        );
    }
}
