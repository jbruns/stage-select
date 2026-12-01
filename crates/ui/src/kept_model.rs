//! The kept-files view's pure logic: one row model for the kept files of a Library Folder, an Ingest Folder, a Source
//! Set and an Additions Set, what set each aside and where that links, the count and total size the view leads with,
//! a deletion of kept files, planned and carried out, as one plan whatever folder it is of, and a restore of a source
//! set's or an ingest folder's kept files, each back where it was. On Activity's one list of every place's kept files: its filters (by
//! place, by what set a file aside, by age), the space kept per kind of place and in total, and deleting checked files
//! of several places as one plan per place, reviewed and approved together, each place's outcome under it.

use stage_select_api::build::{
    KeptDeletion, KeptDeletionOutcome, KeptFile, KeptRestoreOutcome, PlanKeptDeletion,
    PlanKeptRestore, RETENTION,
};
use stage_select_api::ingest::IngestKeptFile;
use stage_select_api::repair::{
    KeptFileReviewed, SourceKeptDeletion, SourceKeptFile, SourceKeptRestore,
    SourceKeptRestoreContent,
};

use crate::build_model::keep_reason_label;
use crate::ingest_model::size;
use crate::parts::plan_model::PlanBlocker;
use crate::parts::plan_model::{Does, plan_line};
use crate::parts::status::{ItemOutcome, KeptDeletionKind, KeptRestoreKind};
use crate::parts::tabs::tab_href;
use crate::parts::url_state::encode;

/// Where a kept file is kept: each folder Stage Select keeps files aside in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeptPlace {
    LibraryFolder {
        id: i64,
        path: String,
    },
    IngestFolder(String),
    SourceSet(String),
    /// By its system, `<provider>/<name>`.
    AdditionsSet(String),
}

impl KeptPlace {
    fn kind(&self) -> &'static str {
        match self {
            KeptPlace::LibraryFolder { .. } => "library-folder",
            KeptPlace::IngestFolder(_) => "ingest-folder",
            KeptPlace::SourceSet(_) => "source-set",
            KeptPlace::AdditionsSet(_) => "additions-set",
        }
    }

    /// What kind of place it is.
    pub fn place_kind(&self) -> PlaceKind {
        match self {
            KeptPlace::LibraryFolder { .. } => PlaceKind::LibraryFolder,
            KeptPlace::IngestFolder(_) => PlaceKind::IngestFolder,
            KeptPlace::SourceSet(_) => PlaceKind::SourceSet,
            KeptPlace::AdditionsSet(_) => PlaceKind::AdditionsSet,
        }
    }

    /// Names this one place in the "Kept in" filter: `library-folder:3`, `source-set:Atari 2600`.
    pub fn slug(&self) -> String {
        match self {
            KeptPlace::LibraryFolder { id, .. } => format!("{}:{id}", self.kind()),
            _ => format!("{}:{}", self.kind(), self.name()),
        }
    }

    /// Activity's review of this place's deletion `deletion`: where an old link to the place's own review now goes.
    pub fn deletion_href(&self, deletion: i64) -> String {
        format!(
            "{}&{DELETING_KEY}={}",
            self.kept_href(),
            encode(&deletion_token(self.place_kind(), deletion))
        )
    }

    /// Activity's kept files, filtered to this place: where its kept files are listed and deleted.
    pub fn kept_href(&self) -> String {
        format!("/activity/kept?{PLACE_KEY}={}", encode(&self.slug()))
    }

    /// Its kind and name, lowercase: "library folder play/atari".
    pub fn label(&self) -> String {
        format!("{} {}", self.place_kind().one(), self.name())
    }

    /// The folder's name.
    pub fn name(&self) -> String {
        match self {
            KeptPlace::LibraryFolder { path, .. } => path.clone(),
            KeptPlace::IngestFolder(root) => root.clone(),
            KeptPlace::SourceSet(name) => name.clone(),
            KeptPlace::AdditionsSet(system) => system.clone(),
        }
    }

    /// The page where you review and delete its kept files.
    pub fn href(&self) -> String {
        let kept = Some("kept");
        match self {
            KeptPlace::LibraryFolder { id, .. } => tab_href(&format!("/libraries/{id}"), [], kept),
            KeptPlace::IngestFolder(root) => {
                tab_href(&format!("/ingest/{}", encode(root)), [], kept)
            }
            KeptPlace::SourceSet(name) => tab_href(&format!("/systems/{}", encode(name)), [], kept),
            KeptPlace::AdditionsSet(_) => "/additions".to_string(),
        }
    }

    /// Where its kept files are listed, planned for deletion and their deletions approved, under `/api/v1`.
    pub fn files_path(&self) -> String {
        self.under("kept-files")
    }

    pub fn plan_path(&self) -> String {
        self.under("kept-deletions")
    }

    pub fn approval_path(&self, deletion: i64) -> String {
        format!("{}/approval", self.deletion_path(deletion))
    }

    pub fn deletion_path(&self, deletion: i64) -> String {
        self.place_kind().deletion_path(deletion)
    }

    /// Where restoring its kept files is planned: only a source set's and an ingest folder's kept files are restored
    /// this way.
    pub fn restore_plan_path(&self) -> Option<String> {
        self.restored_then().map(|_| self.under("kept-restores"))
    }

    /// Where a restore planned under [`KeptPlace::restore_plan_path`] is: an ingest folder's restores apart, a source
    /// set's.
    pub fn restore_path(&self, restore: i64) -> String {
        let restores = match self {
            KeptPlace::IngestFolder(_) => "ingest-kept-restores",
            _ => "source-kept-restores",
        };
        format!("/{restores}/{restore}")
    }

    pub fn restore_approval_path(&self, restore: i64) -> String {
        format!("{}/approval", self.restore_path(restore))
    }

    /// What follows once a restore puts its kept files back, for you to know before you approve it: none where kept
    /// files aren't restored.
    pub fn restored_then(&self) -> Option<&'static str> {
        match self {
            KeptPlace::SourceSet(_) => Some(
                "Once any file is back, the source set is stale until your next audit reads what came back.",
            ),
            KeptPlace::IngestFolder(_) => {
                Some("Your next scan assesses each item that is back again, as a new arrival.")
            }
            KeptPlace::LibraryFolder { .. } | KeptPlace::AdditionsSet(_) => None,
        }
    }

    /// The kind of folder it is, in a sentence: "source set".
    pub fn what(&self) -> &'static str {
        match self {
            KeptPlace::LibraryFolder { .. } => "library folder",
            KeptPlace::IngestFolder(_) => "ingest folder",
            KeptPlace::SourceSet(_) => "source set",
            KeptPlace::AdditionsSet(_) => "additions set",
        }
    }

    fn under(&self, what: &str) -> String {
        match self {
            KeptPlace::LibraryFolder { id, .. } => format!("/libraries/{id}/{what}"),
            KeptPlace::IngestFolder(root) => format!("/ingest-folders/{}/{what}", encode(root)),
            KeptPlace::SourceSet(name) => format!("/source-sets/{}/{what}", encode(name)),
            KeptPlace::AdditionsSet(system) => {
                format!("/additions-set/{what}?system={}", encode(system))
            }
        }
    }
}

/// What set a kept file aside: the Build, the repair, the retired addition or the ingest plan, each with its own page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetAsideBy {
    Build(i64),
    Repair {
        source_set: String,
        plan: i64,
    },
    /// The addition retired, its file kept.
    Retired(i64),
    IngestPlan {
        root: String,
        plan: i64,
    },
}

impl SetAsideBy {
    /// Terse enough for a cell: "Build #12".
    pub fn label(&self) -> String {
        match self {
            SetAsideBy::Build(id) => format!("Build #{id}"),
            SetAsideBy::Repair { plan, .. } => format!("Repair #{plan}"),
            SetAsideBy::Retired(id) => format!("Addition #{id}"),
            SetAsideBy::IngestPlan { plan, .. } => format!("Plan #{plan}"),
        }
    }

    pub fn href(&self) -> String {
        match self {
            SetAsideBy::Build(id) => format!("/builds/{id}"),
            SetAsideBy::Repair { source_set, plan } => format!(
                "{}&plan={plan}",
                tab_href(
                    &format!("/systems/{}", encode(source_set)),
                    [],
                    Some("repair")
                )
            ),
            SetAsideBy::Retired(id) => format!("/additions?row={id}"),
            SetAsideBy::IngestPlan { root, plan } => format!(
                "{}&plan={plan}",
                tab_href(&format!("/ingest/{}", encode(root)), [], Some("plan"))
            ),
        }
    }
}

/// One kept file of any folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptRow {
    pub place: KeptPlace,
    /// Its ID among its kind of folder's kept files.
    pub id: i64,
    pub name: String,
    /// Its name in the retention area, in `<generation>/`.
    pub kept_name: String,
    pub generation: u64,
    pub reason: String,
    pub size: u64,
    pub kept_at: String,
    pub sha256: Option<String>,
    /// The game a Build wrote it for.
    pub game: Option<String>,
    pub set_aside_by: Option<SetAsideBy>,
    /// A directory kept aside whole.
    pub directory: bool,
}

impl KeptRow {
    /// The text a list's filter matches: its name, place, reason and what set it aside.
    pub fn search_text(&self) -> String {
        format!(
            "{} {} {} {}",
            self.name,
            self.place.name(),
            self.reason,
            self.set_aside_by
                .as_ref()
                .map(SetAsideBy::label)
                .unwrap_or_default()
        )
    }

    /// Unique across every folder: kept files are numbered per kind of folder.
    pub fn key(&self) -> String {
        format!("{}-{}", self.place.kind(), self.id)
    }

    /// Where it is in its folder.
    pub fn kept_path(&self) -> String {
        format!("{RETENTION}/{}/{}", self.generation, self.kept_name)
    }

    pub fn library(id: i64, path: &str, f: KeptFile) -> KeptRow {
        KeptRow {
            place: KeptPlace::LibraryFolder {
                id,
                path: path.to_string(),
            },
            id: f.id,
            name: f.name,
            kept_name: f.kept_name,
            generation: f.generation,
            reason: keep_reason_label(f.reason).to_string(),
            size: f.file.size,
            kept_at: f.kept_at,
            sha256: f.sha256,
            game: f.game,
            set_aside_by: Some(SetAsideBy::Build(f.build)),
            directory: f.directory,
        }
    }

    pub fn ingest(root: &str, f: IngestKeptFile) -> KeptRow {
        KeptRow {
            place: KeptPlace::IngestFolder(root.to_string()),
            id: f.id,
            name: f.name,
            kept_name: f.kept_name,
            generation: f.generation,
            reason: f.reason,
            size: f.file.size,
            kept_at: f.kept_at,
            sha256: f.sha256,
            game: None,
            set_aside_by: f.plan.map(|plan| SetAsideBy::IngestPlan {
                root: root.to_string(),
                plan,
            }),
            directory: false,
        }
    }

    pub fn source(name: &str, f: SourceKeptFile) -> KeptRow {
        let by = match (f.plan, f.build) {
            (_, Some(build)) => Some(SetAsideBy::Build(build)),
            (Some(plan), None) => Some(SetAsideBy::Repair {
                source_set: name.to_string(),
                plan,
            }),
            (None, None) => None,
        };
        KeptRow::of_source(KeptPlace::SourceSet(name.to_string()), by, f)
    }

    pub fn additions(system: &str, f: SourceKeptFile) -> KeptRow {
        let by = match (f.plan, f.build) {
            (_, Some(build)) => Some(SetAsideBy::Build(build)),
            (plan, None) => plan.map(SetAsideBy::Retired),
        };
        KeptRow::of_source(KeptPlace::AdditionsSet(system.to_string()), by, f)
    }

    fn of_source(place: KeptPlace, set_aside_by: Option<SetAsideBy>, f: SourceKeptFile) -> KeptRow {
        KeptRow {
            place,
            id: f.id,
            name: f.name,
            kept_name: f.kept_name,
            generation: f.generation,
            reason: f.reason,
            size: f.file.size,
            kept_at: f.kept_at,
            sha256: f.sha256,
            game: None,
            set_aside_by,
            directory: false,
        }
    }
}

/// The kept files, the most recently kept first.
pub fn newest_first(mut rows: Vec<KeptRow>) -> Vec<KeptRow> {
    rows.sort_by(|a, b| b.kept_at.cmp(&a.kept_at));
    rows
}

/// What the view leads with: how many kept files, and how much they hold. "No kept files" when there are none.
pub fn summary(rows: &[KeptRow]) -> String {
    if rows.is_empty() {
        return "No kept files".into();
    }
    let total = rows.iter().map(|r| r.size).sum();
    format!("{}, {}", files(rows.len()), size(total))
}

/// "1 kept file", "3 kept files".
pub fn files(n: usize) -> String {
    if n == 1 {
        "1 kept file".into()
    } else {
        format!("{n} kept files")
    }
}

/// The URL key of Activity's "Kept in" filter.
pub const PLACE_KEY: &str = "place";
/// The URL key of its "Set aside by" filter.
pub const BY_KEY: &str = "by";
/// The URL key of its "Older than" filter, in days.
pub const AGE_KEY: &str = "age";
/// The URL key naming the deletions under review, one per place.
pub const DELETING_KEY: &str = "deleting";

/// A kind of place kept files are kept in, in the order the list's strip shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlaceKind {
    SourceSet,
    LibraryFolder,
    IngestFolder,
    AdditionsSet,
}

impl PlaceKind {
    pub const ALL: [PlaceKind; 4] = [
        PlaceKind::SourceSet,
        PlaceKind::LibraryFolder,
        PlaceKind::IngestFolder,
        PlaceKind::AdditionsSet,
    ];

    /// Names it in the URL, as `KeptPlace`'s slug starts.
    pub fn slug(self) -> &'static str {
        match self {
            PlaceKind::SourceSet => "source-set",
            PlaceKind::LibraryFolder => "library-folder",
            PlaceKind::IngestFolder => "ingest-folder",
            PlaceKind::AdditionsSet => "additions-set",
        }
    }

    fn of_slug(slug: &str) -> Option<PlaceKind> {
        PlaceKind::ALL.into_iter().find(|k| k.slug() == slug)
    }

    /// Where a deletion of this kind of place's kept files is, under `/api/v1`: deletions are numbered per kind.
    pub fn deletion_path(self, deletion: i64) -> String {
        let deletions = match self {
            PlaceKind::LibraryFolder => "kept-deletions",
            PlaceKind::IngestFolder => "ingest-kept-deletions",
            PlaceKind::SourceSet => "source-kept-deletions",
            PlaceKind::AdditionsSet => "additions-kept-deletions",
        };
        format!("/{deletions}/{deletion}")
    }

    /// Every place of the kind: "Source sets".
    pub fn many(self) -> &'static str {
        match self {
            PlaceKind::SourceSet => "Source sets",
            PlaceKind::LibraryFolder => "Library folders",
            PlaceKind::IngestFolder => "Ingest folders",
            PlaceKind::AdditionsSet => "Additions sets",
        }
    }

    /// One place of the kind, lowercase: "source set".
    pub fn one(self) -> &'static str {
        match self {
            PlaceKind::SourceSet => "source set",
            PlaceKind::LibraryFolder => "library folder",
            PlaceKind::IngestFolder => "ingest folder",
            PlaceKind::AdditionsSet => "additions set",
        }
    }
}

/// What the "Kept in" filter keeps: every place, every place of one kind, or one place by its slug.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PlaceFilter {
    #[default]
    Every,
    Kind(PlaceKind),
    One(String),
}

impl PlaceFilter {
    /// The filter the URL's value names: a kind's slug, or a place's.
    pub fn parse(value: Option<&str>) -> PlaceFilter {
        match value.filter(|v| !v.is_empty()) {
            None => PlaceFilter::Every,
            Some(v) if v.contains(':') => PlaceFilter::One(v.to_string()),
            Some(v) => PlaceKind::of_slug(v).map_or(PlaceFilter::Every, PlaceFilter::Kind),
        }
    }

    /// Its value in the URL: none for every place.
    pub fn value(&self) -> Option<String> {
        match self {
            PlaceFilter::Every => None,
            PlaceFilter::Kind(kind) => Some(kind.slug().to_string()),
            PlaceFilter::One(slug) => Some(slug.clone()),
        }
    }

    pub fn keeps(&self, row: &KeptRow) -> bool {
        match self {
            PlaceFilter::Every => true,
            PlaceFilter::Kind(kind) => row.place.place_kind() == *kind,
            PlaceFilter::One(slug) => row.place.slug() == *slug,
        }
    }
}

/// What the "Set aside by" filter keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ByFilter {
    #[default]
    Anything,
    Repair,
    Build,
    IngestPlan,
    Retired,
}

impl ByFilter {
    pub const ALL: [ByFilter; 5] = [
        ByFilter::Anything,
        ByFilter::Repair,
        ByFilter::Build,
        ByFilter::IngestPlan,
        ByFilter::Retired,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            ByFilter::Anything => "",
            ByFilter::Repair => "repair",
            ByFilter::Build => "build",
            ByFilter::IngestPlan => "ingest-plan",
            ByFilter::Retired => "retired",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ByFilter::Anything => "Anything",
            ByFilter::Repair => "A repair",
            ByFilter::Build => "A build or cleanup",
            ByFilter::IngestPlan => "An ingest plan",
            ByFilter::Retired => "Retiring an addition",
        }
    }

    pub fn parse(value: Option<&str>) -> ByFilter {
        (ByFilter::ALL.into_iter())
            .find(|b| Some(b.slug()) == value)
            .unwrap_or_default()
    }

    pub fn keeps(self, row: &KeptRow) -> bool {
        matches!(
            (self, &row.set_aside_by),
            (ByFilter::Anything, _)
                | (ByFilter::Repair, Some(SetAsideBy::Repair { .. }))
                | (ByFilter::Build, Some(SetAsideBy::Build(_)))
                | (ByFilter::IngestPlan, Some(SetAsideBy::IngestPlan { .. }))
                | (ByFilter::Retired, Some(SetAsideBy::Retired(_)))
        )
    }
}

/// The ages the "Older than" filter offers, in days.
pub const AGES: [u32; 3] = [7, 30, 90];

/// The "Older than" filter the URL's value names, in days: only an age it offers.
pub fn parse_age(value: Option<&str>) -> Option<u32> {
    value
        .and_then(|v| v.parse().ok())
        .filter(|d| AGES.contains(d))
}

/// Whether a file kept at `kept_at` was kept before `cutoff`: both the Service's UTC timestamps, which order as text.
pub fn kept_before(kept_at: &str, cutoff: &str) -> bool {
    kept_at < cutoff
}

/// Activity's filters together: by place, by what set a file aside, and kept before a cutoff.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeptFilter {
    pub place: PlaceFilter,
    pub by: ByFilter,
    /// Kept before this timestamp: now less the age chosen.
    pub before: Option<String>,
}

impl KeptFilter {
    pub fn is_every(&self) -> bool {
        *self == KeptFilter::default()
    }

    /// Whether the list shows `row` with the filter text `text` too, as its grid matches text: lowercased, trimmed.
    pub fn shows(&self, row: &KeptRow, text: &str) -> bool {
        let needle = text.trim().to_lowercase();
        self.keeps(row) && (needle.is_empty() || row.search_text().to_lowercase().contains(&needle))
    }

    pub fn keeps(&self, row: &KeptRow) -> bool {
        self.place.keeps(row)
            && self.by.keeps(row)
            && (self.before.as_deref()).is_none_or(|cutoff| kept_before(&row.kept_at, cutoff))
    }
}

/// The places `rows` are kept in, each once, by kind and then name: the "Kept in" filter's choices.
pub fn places(rows: &[KeptRow]) -> Vec<KeptPlace> {
    let mut places: Vec<KeptPlace> = Vec::new();
    for row in rows {
        if !places.contains(&row.place) {
            places.push(row.place.clone());
        }
    }
    places.sort_by_key(|p| (p.place_kind(), p.name()));
    places
}

/// The space kept in each kind of place `rows` are kept in, with how many files: the list's strip.
pub fn space(rows: &[KeptRow]) -> Vec<(PlaceKind, usize, u64)> {
    PlaceKind::ALL
        .into_iter()
        .filter_map(|kind| {
            let of: Vec<&KeptRow> = (rows.iter())
                .filter(|r| r.place.place_kind() == kind)
                .collect();
            (!of.is_empty()).then(|| (kind, of.len(), of.iter().map(|r| r.size).sum()))
        })
        .collect()
}

/// What checked rows add up to, for the selection bar: "4.0 MB in 2 places".
pub fn tally(rows: &[KeptRow]) -> String {
    let total = rows.iter().map(|r| r.size).sum();
    let n = places(rows).len();
    format!(
        "{} in {n} {}",
        size(total),
        if n == 1 { "place" } else { "places" }
    )
}

/// Deleting the checked rows: one deletion of each place's files, in the order the places first come.
pub fn deletions_by_place(rows: &[KeptRow]) -> Vec<(KeptPlace, PlanKeptDeletion)> {
    let mut by: Vec<(KeptPlace, Vec<KeptRow>)> = Vec::new();
    for row in rows {
        match by.iter_mut().find(|(p, _)| *p == row.place) {
            Some((_, of)) => of.push(row.clone()),
            None => by.push((row.place.clone(), vec![row.clone()])),
        }
    }
    by.into_iter()
        .map(|(place, of)| (place, deleting(&of)))
        .collect()
}

/// The one place the filters name, whose every kept file "Delete every kept file here" deletes, or why there is none:
/// `places` are the places files are kept in, `text` the list's filter text. It deletes every file of the place, so it
/// waits while any other filter, the text too, hides some of them.
pub fn one_place(
    filter: &KeptFilter,
    text: &str,
    places: &[KeptPlace],
) -> Result<KeptPlace, String> {
    let PlaceFilter::One(slug) = &filter.place else {
        return Err("Choose one place under Kept in first.".to_string());
    };
    if filter.by != ByFilter::Anything || filter.before.is_some() || !text.trim().is_empty() {
        return Err(
            "Clear the filter text, Set aside by and Older than first: this deletes every kept file of the place."
                .to_string(),
        );
    }
    (places.iter())
        .find(|p| p.slug() == *slug)
        .cloned()
        .ok_or_else(|| "This place keeps no files.".to_string())
}

/// One deletion under review in the URL's `deleting`: its kind of place, which says where it is, and its id.
pub fn deletion_token(kind: PlaceKind, id: i64) -> String {
    format!("{}-{id}", kind.slug())
}

/// The deletions the URL's `deleting` names, in its order.
pub fn parse_deletions(value: &str) -> Vec<(PlaceKind, i64)> {
    (value.split(','))
        .filter_map(|token| {
            let (kind, id) = token.rsplit_once('-')?;
            Some((PlaceKind::of_slug(kind)?, id.parse().ok()?))
        })
        .collect()
}

/// The place a deletion of `kind` deletes from, by its owner: a library folder's path from `path`, where known. None
/// once its owner is unregistered.
pub fn owner_place(
    kind: PlaceKind,
    deletion: &Deletion,
    path: impl Fn(i64) -> Option<String>,
) -> Option<KeptPlace> {
    match (&deletion.owner, kind) {
        (DeletionOwner::LibraryFolder(id), _) => Some(KeptPlace::LibraryFolder {
            id: *id,
            path: path(*id).unwrap_or_else(|| format!("library folder #{id}")),
        }),
        (DeletionOwner::Named { name: Some(n), .. }, PlaceKind::IngestFolder) => {
            Some(KeptPlace::IngestFolder(n.clone()))
        }
        (DeletionOwner::Named { name: Some(n), .. }, PlaceKind::SourceSet) => {
            Some(KeptPlace::SourceSet(n.clone()))
        }
        (DeletionOwner::Named { name: Some(n), .. }, PlaceKind::AdditionsSet) => {
            Some(KeptPlace::AdditionsSet(n.clone()))
        }
        _ => None,
    }
}

/// One place's part of a deletion across places: its plan, or why the place refused planning or approving it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceDeletion {
    pub place: KeptPlace,
    pub deletion: Option<Deletion>,
    pub refused: Option<String>,
}

impl PlaceDeletion {
    pub fn planned(place: KeptPlace, deletion: Deletion) -> Self {
        PlaceDeletion {
            place,
            deletion: Some(deletion),
            refused: None,
        }
    }

    pub fn refused(place: KeptPlace, why: String) -> Self {
        PlaceDeletion {
            place,
            deletion: None,
            refused: Some(why),
        }
    }

    /// The place refused approving, saying `why`: every file it hasn't recorded an outcome for is left kept, with the
    /// reason, so it reads as not done; outcomes the Service recorded stay.
    pub fn refuse(&mut self, why: String) {
        if let Some(d) = &mut self.deletion {
            for row in d
                .rows
                .iter_mut()
                .filter(|r| r.kind == KeptDeletionKind::Delete)
            {
                row.kind = KeptDeletionKind::Left;
                row.detail = Some(format!("Its place refused: {why}"));
            }
        }
        self.refused = Some(why);
    }

    /// A deletion of `kind` named in the URL, loaded: under its owner, or refused once its owner is unregistered,
    /// since approving names the place it deletes from.
    pub fn loaded(
        kind: PlaceKind,
        deletion: Deletion,
        path: impl Fn(i64) -> Option<String>,
    ) -> Self {
        match owner_place(kind, &deletion, path) {
            Some(place) => PlaceDeletion::planned(place, deletion),
            None => {
                let name = format!("An unregistered {}", kind.one());
                let place = match kind {
                    PlaceKind::LibraryFolder => KeptPlace::LibraryFolder {
                        id: deletion.owner_id(),
                        path: name,
                    },
                    PlaceKind::IngestFolder => KeptPlace::IngestFolder(name),
                    PlaceKind::SourceSet => KeptPlace::SourceSet(name),
                    PlaceKind::AdditionsSet => KeptPlace::AdditionsSet(name),
                };
                PlaceDeletion {
                    place,
                    deletion: Some(deletion),
                    refused: Some(
                        "it is no longer registered, so its kept files are deleted under Settings, Unregistered."
                            .to_string(),
                    ),
                }
            }
        }
    }

    /// A deletion of `kind` named in the URL that couldn't be loaded: named by its plan, saying why.
    pub fn unloaded(kind: PlaceKind, id: i64, why: String) -> Self {
        let name = format!("plan #{id}");
        let place = match kind {
            PlaceKind::LibraryFolder => KeptPlace::LibraryFolder { id, path: name },
            PlaceKind::IngestFolder => KeptPlace::IngestFolder(name),
            PlaceKind::SourceSet => KeptPlace::SourceSet(name),
            PlaceKind::AdditionsSet => KeptPlace::AdditionsSet(name),
        };
        PlaceDeletion::refused(place, format!("its plan couldn't be loaded: {why}"))
    }

    /// What became of this place's part, or what it will do: one line under the place's name.
    pub fn line(&self) -> String {
        match (&self.refused, &self.deletion) {
            (Some(why), _) => format!("Refused: {why}"),
            (None, Some(d)) => d.summary(),
            (None, None) => String::new(),
        }
    }
}

/// A row of a deletion across places: the place, its plan's id, and the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedDeletionRow {
    pub place: KeptPlace,
    pub plan: i64,
    pub row: DeletionRow,
}

impl PlacedDeletionRow {
    /// Unique across places: deletions are numbered per kind of place, and a file belongs to one deletion.
    pub fn key(&self) -> String {
        format!("{}-{}-{}", self.place.kind(), self.plan, self.row.id)
    }
}

/// Deleting checked kept files of several places: one plan per place, reviewed and approved together, place by place,
/// a place that refuses saying why and not stopping the others.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Deletions(pub Vec<PlaceDeletion>);

impl Deletions {
    /// The deletions still going ahead: planned, and not refused.
    fn planned(&self) -> impl Iterator<Item = &Deletion> {
        (self.0.iter())
            .filter(|p| p.refused.is_none())
            .filter_map(|p| p.deletion.as_ref())
    }

    /// What approving approves: each planned deletion not yet approved, with the place it deletes from.
    pub fn to_approve(&self) -> Vec<(KeptPlace, Deletion)> {
        (self.0.iter())
            .filter(|p| p.refused.is_none())
            .filter_map(|p| {
                (p.deletion.as_ref())
                    .filter(|d| !d.approved)
                    .map(|d| (p.place.clone(), d.clone()))
            })
            .collect()
    }

    /// The URL's `deleting`, naming every deletion planned.
    pub fn tokens(&self) -> String {
        (self.0.iter())
            .filter_map(|p| {
                (p.deletion.as_ref()).map(|d| deletion_token(p.place.place_kind(), d.id))
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    /// The review's head: "Delete 3 kept files".
    pub fn title(&self) -> String {
        format!("Delete {}", files(self.rows().len()))
    }

    /// The one line the review leads with: what it deletes, from how many places, and that each is a plan; once
    /// nothing is left to approve and anything was approved, what was deleted of every file, refused places' too.
    pub fn summary(&self) -> String {
        let approved = (self.0.iter()).any(|p| p.deletion.as_ref().is_some_and(|d| d.approved));
        if approved && self.settled() {
            let rows = self.rows();
            let deleted = (rows.iter())
                .filter(|r| r.row.kind == KeptDeletionKind::Deleted)
                .count();
            let mut line = if deleted == rows.len() {
                format!("Deleted {}.", files(rows.len()))
            } else {
                format!("Deleted {deleted} of {}.", files(rows.len()))
            };
            match self.0.iter().filter(|p| p.refused.is_some()).count() {
                0 => {}
                1 => line.push_str(" 1 place refused, and says why below."),
                r => line.push_str(&format!(" {r} places refused, and say why below.")),
            }
            return line;
        }
        let (n, total) = self.planned().fold((0, 0), |(n, total), d| {
            (
                n + d.rows.len(),
                total + d.rows.iter().map(|r| r.size).sum::<u64>(),
            )
        });
        let places = self.planned().count();
        let refused = self.0.iter().filter(|p| p.refused.is_some()).count();
        let deletes = plan_line(
            [(Does::new("Deletes", "kept file", "kept files"), n)],
            "Deletes nothing.",
        );
        let mut line = if places == 0 {
            deletes
        } else {
            format!(
                "{deletes}, {}, in {places} {}. {}",
                size(total),
                if places == 1 { "place" } else { "places" },
                if places == 1 {
                    "One plan, for its place."
                } else {
                    "One plan for each place, approved together."
                }
            )
        };
        match refused {
            0 => {}
            1 => line.push_str(" 1 place refused, and says why below."),
            r => line.push_str(&format!(" {r} places refused, and say why below.")),
        }
        line
    }

    /// The approve button's label, counting the plans and the files: "Approve 2 plans and delete 3 kept files".
    pub fn approve_label(&self) -> String {
        let going = self.to_approve();
        let n: usize = going.iter().map(|(_, d)| d.rows.len()).sum();
        match going.len() {
            1 => format!("Approve the plan and delete {}", files(n)),
            plans => format!("Approve {plans} plans and delete {}", files(n)),
        }
    }

    /// Every file of every planned deletion, grouped by place in the order the places come.
    pub fn rows(&self) -> Vec<PlacedDeletionRow> {
        (self.0.iter())
            .flat_map(|p| {
                (p.deletion.iter()).flat_map(move |d| {
                    d.rows.iter().map(move |row| PlacedDeletionRow {
                        place: p.place.clone(),
                        plan: d.id,
                        row: row.clone(),
                    })
                })
            })
            .collect()
    }

    /// The place `place` answered approving with: its deletion as it now stands, or why it refused.
    pub fn approved(&mut self, place: &KeptPlace, result: Result<Deletion, String>) {
        if let Some(p) = self.0.iter_mut().find(|p| p.place == *place) {
            match result {
                Ok(d) => {
                    p.deletion = Some(d);
                    p.refused = None;
                }
                Err(why) => p.refuse(why),
            }
        }
    }

    /// Whether every place's part has been approved, or refused.
    pub fn settled(&self) -> bool {
        self.to_approve().is_empty()
    }
}

/// Deleting the kept files you checked.
pub fn deleting(rows: &[KeptRow]) -> PlanKeptDeletion {
    PlanKeptDeletion {
        ids: rows.iter().map(|r| r.id).collect(),
        all: false,
    }
}

/// Deleting every kept file of the folder that is still the file kept.
pub fn deleting_all() -> PlanKeptDeletion {
    PlanKeptDeletion {
        ids: Vec::new(),
        all: true,
    }
}

/// Restoring the kept files you checked, each back where it was.
pub fn restoring(rows: &[KeptRow]) -> PlanKeptRestore {
    PlanKeptRestore {
        ids: rows.iter().map(|r| r.id).collect(),
    }
}

/// One kept file a restore covers: where it goes back to, and what became of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreRow {
    pub id: i64,
    /// Where it was, and goes back to, in its folder.
    pub name: String,
    pub kept_name: String,
    pub generation: u64,
    pub size: u64,
    pub kind: KeptRestoreKind,
    /// Why it was left kept.
    pub detail: Option<String>,
}

impl RestoreRow {
    pub fn kept_path(&self) -> String {
        format!("{RETENTION}/{}/{}", self.generation, self.kept_name)
    }

    /// What became of the file once the restore was carried out: none while it is still to restore.
    pub fn outcome(&self) -> Option<ItemOutcome> {
        match self.kind {
            KeptRestoreKind::Restore | KeptRestoreKind::Refused => None,
            KeptRestoreKind::Restored => Some(ItemOutcome::Done),
            KeptRestoreKind::Left => Some(ItemOutcome::NotDone),
        }
    }
}

/// A restore of a source set's or an ingest folder's kept files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restore {
    pub id: i64,
    pub digest: String,
    pub approved: bool,
    pub finished: bool,
    /// Why it isn't finished yet, when the service could not finish it.
    pub recovery_error: Option<String>,
    pub rows: Vec<RestoreRow>,
    /// The source set or ingest folder by its id, and by its name (an ingest folder's root) while it is registered.
    pub owner_id: i64,
    pub owner: Option<String>,
}

impl Restore {
    /// The one line the review leads with, in numbers.
    pub fn summary(&self) -> String {
        let n = self.rows.len();
        let restorable = self.restorable();
        if !self.approved {
            let total = (self.rows.iter())
                .filter(|r| r.kind != KeptRestoreKind::Refused)
                .map(|r| r.size)
                .sum();
            let restores = match restorable {
                0 => "Restores no kept files.".to_string(),
                _ => format!("Restores {}, {}.", files(restorable), size(total)),
            };
            return match n - restorable {
                0 => restores,
                1 => format!("{restores} 1 is refused."),
                refused => format!("{restores} {refused} are refused."),
            };
        }
        if !self.finished {
            return format!("Restoring {}.", files(restorable));
        }
        let restored = (self.rows.iter())
            .filter(|r| r.kind == KeptRestoreKind::Restored)
            .count();
        match n - restored {
            0 => format!("Restored {}.", files(n)),
            1 => format!("Restored {restored} of {}. 1 was left kept.", files(n)),
            left => format!(
                "Restored {restored} of {}. {left} were left kept.",
                files(n)
            ),
        }
    }

    /// Whether it restores kept files of `place`: only there is approving it approving what you see.
    pub fn belongs_to(&self, place: &KeptPlace) -> bool {
        matches!(
            (&self.owner, place),
            (Some(name), KeptPlace::SourceSet(here) | KeptPlace::IngestFolder(here)) if name == here
        )
    }

    /// Where its own kept files are, when it was found under `place` of the same kind: none once its owner is
    /// unregistered.
    pub fn owner_href(&self, place: &KeptPlace) -> Option<String> {
        let name = self.owner.clone()?;
        match place {
            KeptPlace::SourceSet(_) => Some(KeptPlace::SourceSet(name).href()),
            KeptPlace::IngestFolder(_) => Some(KeptPlace::IngestFolder(name).href()),
            KeptPlace::LibraryFolder { .. } | KeptPlace::AdditionsSet(_) => None,
        }
    }

    /// How many of its files it puts back once you approve it: all but those it refused.
    pub fn restorable(&self) -> usize {
        (self.rows.iter())
            .filter(|r| r.kind != KeptRestoreKind::Refused)
            .count()
    }

    /// The approve button's label: what approving does.
    pub fn approve_label(&self) -> String {
        format!("Approve and restore {}", files(self.restorable()))
    }

    /// What blocks approving it: while it is to approve, every file it covers being refused.
    pub fn blockers(&self) -> Vec<PlanBlocker> {
        (!self.approved && self.restorable() == 0)
            .then(|| PlanBlocker {
                what: "Nothing to restore".into(),
                item: None,
                why: "every file it covers is refused, and each row says why".into(),
                fix: "Do what a row says, such as moving out what holds its name, then plan restoring it again."
                    .into(),
                link: None,
            })
            .into_iter()
            .collect()
    }
}

/// Each file `content` covers, as it will be, or was once `outcomes` say what became of it: one the plan refused shows
/// as refused, with why, until the restore ends, then as left kept.
fn restore_rows(
    content: SourceKeptRestoreContent,
    finished: bool,
    outcomes: &[KeptRestoreOutcome],
) -> Vec<RestoreRow> {
    let refused = content.refused;
    content
        .files
        .into_iter()
        .map(|f| {
            let ended = outcomes.iter().find(|o| o.id == f.id);
            let refusal = refused.iter().find(|r| r.id == f.id);
            let kind = match (ended, refusal) {
                (Some(o), _) if o.restored => KeptRestoreKind::Restored,
                (Some(_), _) => KeptRestoreKind::Left,
                (None, _) if finished => KeptRestoreKind::Left,
                (None, Some(_)) => KeptRestoreKind::Refused,
                (None, None) => KeptRestoreKind::Restore,
            };
            let detail =
                (ended.and_then(|o| o.detail.clone())).or_else(|| refusal.map(|r| r.why.clone()));
            RestoreRow {
                id: f.id,
                name: f.name,
                kept_name: f.kept_name,
                generation: f.generation,
                size: f.file.size,
                kind,
                detail,
            }
        })
        .collect()
}

impl From<SourceKeptRestore> for Restore {
    fn from(r: SourceKeptRestore) -> Self {
        let finished = r.finished_at.is_some();
        Restore {
            id: r.id,
            digest: r.digest,
            approved: r.approval.is_some(),
            finished,
            recovery_error: r.recovery_error,
            owner_id: r.content.source_set,
            rows: restore_rows(r.content, finished, &r.outcomes),
            owner: r.owner,
        }
    }
}

/// One kept file a deletion covers: as it was kept, as the deletion was planned with it, and what became
/// of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletionRow {
    pub id: i64,
    pub name: String,
    pub kept_name: String,
    pub generation: u64,
    pub size: u64,
    /// The SHA-256 recorded when it was kept, as the deletion was planned with it.
    pub reviewed: Option<String>,
    pub kind: KeptDeletionKind,
    /// Why it was left, or how it went.
    pub detail: Option<String>,
}

impl DeletionRow {
    pub fn kept_path(&self) -> String {
        format!("{RETENTION}/{}/{}", self.generation, self.kept_name)
    }

    /// What became of the file once the deletion was carried out: none while it is still to delete.
    pub fn outcome(&self) -> Option<ItemOutcome> {
        match self.kind {
            KeptDeletionKind::Delete => None,
            KeptDeletionKind::Deleted => Some(ItemOutcome::Done),
            KeptDeletionKind::Left => Some(ItemOutcome::NotDone),
        }
    }
}

/// A deletion of kept files of any folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deletion {
    pub id: i64,
    pub digest: String,
    pub approved: bool,
    pub finished: bool,
    /// Why it isn't finished yet, when the service could not finish it.
    pub recovery_error: Option<String>,
    pub rows: Vec<DeletionRow>,
    pub owner: DeletionOwner,
}

/// Whose kept files a deletion deletes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeletionOwner {
    LibraryFolder(i64),
    /// A source set, additions set or ingest folder by its id, and by the name it is registered under while it is.
    Named {
        id: i64,
        name: Option<String>,
    },
}

impl Deletion {
    /// The one line the review leads with, in numbers.
    pub fn summary(&self) -> String {
        let n = self.rows.len();
        if !self.approved {
            let total = self.rows.iter().map(|r| r.size).sum();
            return format!("Deletes {}, {}.", files(n), size(total));
        }
        if !self.finished {
            return format!("Deleting {}.", files(n));
        }
        let deleted = self
            .rows
            .iter()
            .filter(|r| r.kind == KeptDeletionKind::Deleted)
            .count();
        match n - deleted {
            0 => format!("Deleted {}.", files(n)),
            1 => format!("Deleted {deleted} of {}. 1 was left kept.", files(n)),
            left => format!("Deleted {deleted} of {}. {left} were left kept.", files(n)),
        }
    }

    /// Whether it deletes kept files of `place`: only there is approving it approving what you see.
    pub fn belongs_to(&self, place: &KeptPlace) -> bool {
        match (&self.owner, place) {
            (DeletionOwner::LibraryFolder(id), KeptPlace::LibraryFolder { id: here, .. }) => {
                id == here
            }
            (
                DeletionOwner::Named {
                    name: Some(name), ..
                },
                KeptPlace::IngestFolder(here)
                | KeptPlace::SourceSet(here)
                | KeptPlace::AdditionsSet(here),
            ) => name == here,
            _ => false,
        }
    }

    /// The id of the folder or set whose kept files it deletes, which approving it names.
    pub fn owner_id(&self) -> i64 {
        match self.owner {
            DeletionOwner::LibraryFolder(id) | DeletionOwner::Named { id, .. } => id,
        }
    }

    /// Where its own kept files are, when it was found under `place` of the same kind: none once its owner is
    /// unregistered.
    pub fn owner_href(&self, place: &KeptPlace) -> Option<String> {
        let owner = match (&self.owner, place) {
            (DeletionOwner::LibraryFolder(id), KeptPlace::LibraryFolder { .. }) => {
                KeptPlace::LibraryFolder {
                    id: *id,
                    path: String::new(),
                }
            }
            (
                DeletionOwner::Named {
                    name: Some(name), ..
                },
                KeptPlace::IngestFolder(_),
            ) => KeptPlace::IngestFolder(name.clone()),
            (
                DeletionOwner::Named {
                    name: Some(name), ..
                },
                KeptPlace::SourceSet(_),
            ) => KeptPlace::SourceSet(name.clone()),
            (
                DeletionOwner::Named {
                    name: Some(name), ..
                },
                KeptPlace::AdditionsSet(_),
            ) => KeptPlace::AdditionsSet(name.clone()),
            _ => return None,
        };
        Some(owner.href())
    }

    /// The approve button's label: what approving does.
    pub fn approve_label(&self) -> String {
        format!("Approve and delete {}", files(self.rows.len()))
    }
}

/// The rows of a deletion of `files`, each `(id, name, kept_name, generation, size)`.
fn deletion_rows(
    files: impl IntoIterator<Item = (i64, String, String, u64, u64)>,
    finished: bool,
    reviewed: &[KeptFileReviewed],
    outcomes: &[KeptDeletionOutcome],
) -> Vec<DeletionRow> {
    files
        .into_iter()
        .map(|(id, name, kept_name, generation, size)| {
            let ended = outcomes.iter().find(|o| o.id == id);
            let kind = match ended {
                Some(o) if o.deleted => KeptDeletionKind::Deleted,
                Some(_) => KeptDeletionKind::Left,
                None if finished => KeptDeletionKind::Left,
                None => KeptDeletionKind::Delete,
            };
            DeletionRow {
                id,
                name,
                kept_name,
                generation,
                size,
                reviewed: reviewed
                    .iter()
                    .find(|r| r.id == id)
                    .and_then(|r| r.sha256.clone()),
                kind,
                detail: ended.and_then(|o| o.detail.clone()),
            }
        })
        .collect()
}

impl From<KeptDeletion> for Deletion {
    fn from(d: KeptDeletion) -> Self {
        let files = d
            .content
            .files
            .into_iter()
            .map(|f| (f.id, f.name, f.kept_name, f.generation, f.file.size));
        let finished = d.finished_at.is_some();
        Deletion {
            id: d.id,
            digest: d.digest,
            approved: d.approval.is_some(),
            finished,
            recovery_error: d.recovery_error,
            rows: deletion_rows(files, finished, &d.content.reviewed, &d.outcomes),
            owner: DeletionOwner::LibraryFolder(d.content.folder),
        }
    }
}

impl From<SourceKeptDeletion> for Deletion {
    fn from(d: SourceKeptDeletion) -> Self {
        let files = d
            .content
            .files
            .into_iter()
            .map(|f| (f.id, f.name, f.kept_name, f.generation, f.file.size));
        let finished = d.finished_at.is_some();
        Deletion {
            id: d.id,
            digest: d.digest,
            approved: d.approval.is_some(),
            finished,
            recovery_error: d.recovery_error,
            rows: deletion_rows(files, finished, &d.content.reviewed, &d.outcomes),
            owner: DeletionOwner::Named {
                id: d.content.source_set,
                name: d.owner,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use stage_select_api::build::{
        Approval, FileIdentity, FileStat, KeepReason, KeptDeletionContent,
    };
    use stage_select_api::repair::SourceKeptDeletionContent;

    use crate::parts::status::Status;

    use super::*;

    fn stat(size: u64) -> FileStat {
        FileStat { size, mtime_ns: 1 }
    }

    fn library_file(id: i64) -> KeptFile {
        KeptFile {
            id,
            folder: 3,
            generation: 2,
            name: "Pong (USA).zip".into(),
            kept_name: "Pong (USA).zip".into(),
            reason: KeepReason::Replacement,
            build: 12,
            built_by: Some(9),
            game: Some("Pong (USA)".into()),
            sha256: Some("ab".into()),
            file: stat(1500),
            identity: FileIdentity { dev: 1, ino: 2 },
            kept_at: "2026-01-02T00:00:00Z".into(),
            directory: false,
        }
    }

    fn source_file(id: i64, plan: Option<i64>, build: Option<i64>) -> SourceKeptFile {
        SourceKeptFile {
            id,
            source_set: 4,
            plan,
            build,
            generation: 1,
            name: "Combat.a26".into(),
            kept_name: "Combat.a26.kept".into(),
            reason: "it matched no entry".into(),
            sha256: Some("cd".into()),
            file: stat(4),
            identity: FileIdentity { dev: 1, ino: 3 },
            kept_at: "2026-01-03T00:00:00Z".into(),
        }
    }

    fn ingest_file(id: i64, plan: Option<i64>) -> IngestKeptFile {
        IngestKeptFile {
            id,
            generation: 5,
            name: "mystery.a26".into(),
            kept_name: "mystery.a26.kept".into(),
            reason: "you discarded it".into(),
            plan,
            sha256: None,
            file: stat(2_000_000),
            kept_at: "2026-01-01T00:00:00Z".into(),
        }
    }

    #[test]
    fn each_folders_kept_file_is_one_row_linking_to_what_set_it_aside() {
        let library = KeptRow::library(3, "roms/Atari", library_file(1));
        assert_eq!(library.set_aside_by, Some(SetAsideBy::Build(12)));
        assert_eq!(library.reason, "replaced");
        assert_eq!(library.game.as_deref(), Some("Pong (USA)"));
        assert_eq!(
            library.kept_path(),
            ".stage-select/retained/2/Pong (USA).zip"
        );

        let repaired = KeptRow::source("Atari 2600", source_file(1, Some(7), None));
        let built = KeptRow::source("Atari 2600", source_file(2, Some(7), Some(30)));
        let retired = KeptRow::additions("No-Intro/Atari 2600", source_file(3, Some(8), None));
        let discarded = KeptRow::ingest("My Drop", ingest_file(4, Some(6)));
        let found = KeptRow::ingest("My Drop", ingest_file(5, None));
        let by: Vec<Option<(String, String)>> = [&repaired, &built, &retired, &discarded, &found]
            .iter()
            .map(|r| r.set_aside_by.as_ref().map(|b| (b.label(), b.href())))
            .collect();
        assert_eq!(
            by,
            [
                Some((
                    "Repair #7".into(),
                    "/systems/Atari%202600?tab=repair&plan=7".into()
                )),
                Some(("Build #30".into(), "/builds/30".into())),
                Some(("Addition #8".into(), "/additions?row=8".into())),
                Some(("Plan #6".into(), "/ingest/My%20Drop?tab=plan&plan=6".into())),
                None,
            ]
        );
        assert_eq!(discarded.reason, "you discarded it");
    }

    #[test]
    fn kept_files_of_every_folder_are_keyed_apart_and_link_to_their_folders_kept_files() {
        let rows = newest_first(vec![
            KeptRow::library(3, "roms/Atari", library_file(1)),
            KeptRow::source("Atari 2600", source_file(1, None, None)),
            KeptRow::ingest("My Drop", ingest_file(1, None)),
            KeptRow::additions("No-Intro/Atari - 2600", source_file(1, Some(2), None)),
        ]);
        let shown: Vec<(String, String, String)> = rows
            .iter()
            .map(|r| (r.key(), r.place.name(), r.place.href()))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "source-set-1".into(),
                    "Atari 2600".into(),
                    "/systems/Atari%202600?tab=kept".into()
                ),
                (
                    "additions-set-1".into(),
                    "No-Intro/Atari - 2600".into(),
                    "/additions".into()
                ),
                (
                    "library-folder-1".into(),
                    "roms/Atari".into(),
                    "/libraries/3?tab=kept".into()
                ),
                (
                    "ingest-folder-1".into(),
                    "My Drop".into(),
                    "/ingest/My%20Drop?tab=kept".into()
                ),
            ]
        );
    }

    #[test]
    fn each_folder_lists_plans_and_approves_its_own_deletions() {
        let paths = |p: KeptPlace| {
            assert_eq!(
                format!("{}/approval", p.deletion_path(9)),
                p.approval_path(9)
            );
            (p.files_path(), p.plan_path(), p.approval_path(9))
        };
        assert_eq!(
            paths(KeptPlace::LibraryFolder {
                id: 3,
                path: "roms".into()
            }),
            (
                "/libraries/3/kept-files".into(),
                "/libraries/3/kept-deletions".into(),
                "/kept-deletions/9/approval".into()
            )
        );
        assert_eq!(
            paths(KeptPlace::IngestFolder("My Drop".into())),
            (
                "/ingest-folders/My%20Drop/kept-files".into(),
                "/ingest-folders/My%20Drop/kept-deletions".into(),
                "/ingest-kept-deletions/9/approval".into()
            )
        );
        assert_eq!(
            paths(KeptPlace::SourceSet("Atari 2600".into())),
            (
                "/source-sets/Atari%202600/kept-files".into(),
                "/source-sets/Atari%202600/kept-deletions".into(),
                "/source-kept-deletions/9/approval".into()
            )
        );
        assert_eq!(
            paths(KeptPlace::AdditionsSet("No-Intro/Atari 2600".into())),
            (
                "/additions-set/kept-files?system=No-Intro%2FAtari%202600".into(),
                "/additions-set/kept-deletions?system=No-Intro%2FAtari%202600".into(),
                "/additions-kept-deletions/9/approval".into()
            )
        );
    }

    #[test]
    fn the_view_leads_with_how_many_kept_files_and_their_total_size() {
        let one = KeptRow::source("A", source_file(1, None, None));
        let big = KeptRow::ingest("B", ingest_file(2, None));
        assert_eq!(summary(&[]), "No kept files");
        assert_eq!(summary(std::slice::from_ref(&one)), "1 kept file, 4 bytes");
        assert_eq!(summary(&[one, big]), "2 kept files, 2.0 MB");
    }

    #[test]
    fn a_deletion_names_the_checked_files_or_every_file() {
        let rows = [
            KeptRow::source("A", source_file(4, None, None)),
            KeptRow::source("A", source_file(2, None, None)),
        ];
        assert_eq!(
            deleting(&rows),
            PlanKeptDeletion {
                ids: vec![4, 2],
                all: false
            }
        );
        assert_eq!(
            deleting_all(),
            PlanKeptDeletion {
                ids: vec![],
                all: true
            }
        );
    }

    fn source_deletion(approved: bool, outcomes: Vec<KeptDeletionOutcome>) -> SourceKeptDeletion {
        SourceKeptDeletion {
            id: 5,
            owner: Some("Atari 2600".into()),
            digest: "d1".into(),
            created_at: "2026-01-05T00:00:00Z".into(),
            content: SourceKeptDeletionContent {
                source_set: 4,
                files: vec![source_file(1, None, None), source_file(2, None, None)],
                reviewed: vec![KeptFileReviewed {
                    id: 1,
                    ctime_ns: 3,
                    sha256: Some("cd".into()),
                }],
            },
            approval: approved.then(|| Approval {
                digest: "d1".into(),
                actor: "you".into(),
                at: "2026-01-05T00:00:01Z".into(),
            }),
            finished_at: (!outcomes.is_empty()).then(|| "2026-01-05T00:00:02Z".into()),
            outcomes,
            recovery_error: None,
        }
    }

    fn outcome(id: i64, deleted: bool, detail: Option<&str>) -> KeptDeletionOutcome {
        KeptDeletionOutcome {
            id,
            kept_name: "Combat.a26.kept".into(),
            generation: 1,
            deleted,
            detail: detail.map(Into::into),
        }
    }

    #[test]
    fn a_deletion_says_what_it_will_delete_then_what_it_did_failures_first() {
        let planned = Deletion::from(source_deletion(false, vec![]));
        assert_eq!(planned.summary(), "Deletes 2 kept files, 8 bytes.");
        assert_eq!(planned.approve_label(), "Approve and delete 2 kept files");
        assert!(
            planned
                .rows
                .iter()
                .all(|r| r.kind == KeptDeletionKind::Delete)
        );
        assert_eq!(planned.rows[0].reviewed.as_deref(), Some("cd"));
        assert_eq!(planned.rows[1].reviewed, None);

        let done = Deletion::from(source_deletion(
            true,
            vec![
                outcome(1, true, None),
                outcome(2, false, Some("it changed since you reviewed its deletion")),
            ],
        ));
        assert!(done.approved && done.finished);
        assert_eq!(
            done.summary(),
            "Deleted 1 of 2 kept files. 1 was left kept."
        );
        let kinds: Vec<_> = done.rows.iter().map(|r| r.kind).collect();
        assert_eq!(kinds, [KeptDeletionKind::Deleted, KeptDeletionKind::Left]);
        assert_eq!(
            done.rows[1].detail.as_deref(),
            Some("it changed since you reviewed its deletion")
        );
        assert_eq!(
            KeptDeletionKind::ALL[0],
            KeptDeletionKind::Left,
            "a file left kept leads"
        );

        let every = Deletion::from(source_deletion(
            true,
            vec![outcome(1, true, None), outcome(2, true, None)],
        ));
        assert_eq!(every.summary(), "Deleted 2 kept files.");
    }

    #[test]
    fn a_deleted_file_is_done_and_one_left_kept_was_not_done_while_one_still_to_delete_has_no_outcome()
     {
        let planned = Deletion::from(source_deletion(true, vec![]));
        assert_eq!(planned.rows[0].outcome(), None);
        let done = Deletion::from(source_deletion(
            true,
            vec![
                outcome(1, true, None),
                outcome(2, false, Some("it changed since you reviewed its deletion")),
            ],
        ));
        let outcomes: Vec<_> = done.rows.iter().map(DeletionRow::outcome).collect();
        assert_eq!(
            outcomes,
            [Some(ItemOutcome::Done), Some(ItemOutcome::NotDone)]
        );
    }

    #[test]
    fn a_library_folders_deletion_is_the_same_plan() {
        let deletion = KeptDeletion {
            id: 2,
            digest: "d2".into(),
            created_at: "2026-01-05T00:00:00Z".into(),
            content: KeptDeletionContent {
                folder: 3,
                files: vec![library_file(1)],
                reviewed: vec![],
            },
            approval: None,
            finished_at: None,
            outcomes: vec![],
            recovery_error: Some("its folder is missing".into()),
        };
        let shown = Deletion::from(deletion);
        assert_eq!(shown.summary(), "Deletes 1 kept file, 1.5 KB.");
        assert_eq!(shown.approve_label(), "Approve and delete 1 kept file");
        assert_eq!(
            shown.recovery_error.as_deref(),
            Some("its folder is missing")
        );
        assert_eq!(
            shown.rows[0].kept_path(),
            ".stage-select/retained/2/Pong (USA).zip"
        );
    }

    #[test]
    fn a_deletion_is_approved_only_under_the_folder_whose_kept_files_it_deletes() {
        let library = Deletion::from(KeptDeletion {
            id: 2,
            digest: "d2".into(),
            created_at: "2026-01-05T00:00:00Z".into(),
            content: KeptDeletionContent {
                folder: 3,
                files: vec![library_file(1)],
                reviewed: vec![],
            },
            approval: None,
            finished_at: None,
            outcomes: vec![],
            recovery_error: None,
        });
        let folder = |id| KeptPlace::LibraryFolder {
            id,
            path: "play/atari-2600".into(),
        };
        assert!(library.belongs_to(&folder(3)));
        assert_eq!(
            library.owner_id(),
            3,
            "approval names the folder it deletes from"
        );
        assert!(
            !library.belongs_to(&folder(9)),
            "another folder's deletion, even of the same path"
        );
        assert_eq!(
            library.owner_href(&folder(9)).as_deref(),
            Some("/libraries/3?tab=kept")
        );

        let set = Deletion::from(source_deletion(false, vec![]));
        let named = |name: &str| KeptPlace::SourceSet(name.into());
        assert!(set.belongs_to(&named("Atari 2600")));
        assert_eq!(set.owner_id(), 4);
        assert!(!set.belongs_to(&named("Atari 7800")));
        assert_eq!(
            set.owner_href(&named("Atari 7800")).as_deref(),
            Some("/systems/Atari%202600?tab=kept")
        );

        let mut forgotten = source_deletion(false, vec![]);
        forgotten.owner = None;
        let forgotten = Deletion::from(forgotten);
        assert!(
            !forgotten.belongs_to(&named("Atari 2600")),
            "a deletion of an unregistered set is no registered set's"
        );
        assert_eq!(forgotten.owner_href(&named("Atari 2600")), None);
    }

    fn source_restore(approved: bool, outcomes: Vec<KeptRestoreOutcome>) -> SourceKeptRestore {
        SourceKeptRestore {
            id: 6,
            owner: Some("Atari 2600".into()),
            digest: "r1".into(),
            created_at: "2026-01-05T00:00:00Z".into(),
            content: stage_select_api::repair::SourceKeptRestoreContent {
                source_set: 4,
                files: vec![source_file(1, Some(7), None), source_file(2, Some(7), None)],
                reviewed: vec![],
                refused: vec![],
            },
            approval: approved.then(|| Approval {
                digest: "r1".into(),
                actor: "you".into(),
                at: "2026-01-05T00:00:01Z".into(),
            }),
            finished_at: (!outcomes.is_empty()).then(|| "2026-01-05T00:00:02Z".into()),
            outcomes,
            recovery_error: None,
        }
    }

    fn restored(id: i64, restored: bool, detail: Option<&str>) -> KeptRestoreOutcome {
        KeptRestoreOutcome {
            id,
            name: "Combat.a26".into(),
            kept_name: "Combat.a26.kept".into(),
            generation: 1,
            restored,
            detail: detail.map(Into::into),
        }
    }

    #[test]
    fn a_source_sets_and_an_ingest_folders_kept_files_are_restored_from_their_list() {
        let set = KeptPlace::SourceSet("Atari 2600".into());
        assert_eq!(
            set.restore_plan_path().as_deref(),
            Some("/source-sets/Atari%202600/kept-restores")
        );
        assert_eq!(set.restore_path(6), "/source-kept-restores/6");
        assert_eq!(
            set.restore_approval_path(6),
            "/source-kept-restores/6/approval"
        );
        let drop = KeptPlace::IngestFolder("My Drop".into());
        assert_eq!(
            drop.restore_plan_path().as_deref(),
            Some("/ingest-folders/My%20Drop/kept-restores")
        );
        assert_eq!(drop.restore_path(6), "/ingest-kept-restores/6");
        assert_eq!(
            drop.restore_approval_path(6),
            "/ingest-kept-restores/6/approval"
        );
        for elsewhere in [
            KeptPlace::LibraryFolder {
                id: 3,
                path: "roms".into(),
            },
            KeptPlace::AdditionsSet("No-Intro/Atari 2600".into()),
        ] {
            assert_eq!(elsewhere.restore_plan_path(), None, "{elsewhere:?}");
            assert_eq!(elsewhere.restored_then(), None, "{elsewhere:?}");
        }
        assert!(
            set.restored_then()
                .is_some_and(|then| then.contains("stale until your next audit"))
        );
        assert!(
            drop.restored_then()
                .is_some_and(|then| then.contains("next scan assesses"))
        );
        let rows = [
            KeptRow::source("Atari 2600", source_file(4, None, None)),
            KeptRow::source("Atari 2600", source_file(2, None, None)),
        ];
        assert_eq!(restoring(&rows), PlanKeptRestore { ids: vec![4, 2] });
    }

    #[test]
    fn a_restore_says_what_it_will_put_back_then_what_it_did_a_file_left_kept_first() {
        let planned = Restore::from(source_restore(false, vec![]));
        assert_eq!(planned.summary(), "Restores 2 kept files, 8 bytes.");
        assert_eq!(planned.approve_label(), "Approve and restore 2 kept files");
        assert!(
            planned
                .rows
                .iter()
                .all(|r| r.kind == KeptRestoreKind::Restore && r.outcome().is_none())
        );
        assert_eq!(planned.rows[0].name, "Combat.a26");
        assert_eq!(
            planned.rows[0].kept_path(),
            ".stage-select/retained/1/Combat.a26.kept"
        );
        assert_eq!(
            Restore::from(source_restore(true, vec![])).summary(),
            "Restoring 2 kept files."
        );

        let taken = "Combat.a26 is taken in the source set, so its kept file can't go back there";
        let done = Restore::from(source_restore(
            true,
            vec![restored(1, true, None), restored(2, false, Some(taken))],
        ));
        assert_eq!(
            done.summary(),
            "Restored 1 of 2 kept files. 1 was left kept."
        );
        let shown: Vec<_> = done.rows.iter().map(|r| (r.kind, r.outcome())).collect();
        assert_eq!(
            shown,
            [
                (KeptRestoreKind::Restored, Some(ItemOutcome::Done)),
                (KeptRestoreKind::Left, Some(ItemOutcome::NotDone)),
            ]
        );
        assert_eq!(done.rows[1].detail.as_deref(), Some(taken));
        assert_eq!(
            KeptRestoreKind::ALL[0],
            KeptRestoreKind::Left,
            "a file left kept leads"
        );
        let every = Restore::from(source_restore(
            true,
            vec![restored(1, true, None), restored(2, true, None)],
        ));
        assert_eq!(every.summary(), "Restored 2 kept files.");
    }

    #[test]
    fn a_refused_file_shows_why_counts_apart_and_is_left_kept_once_the_restore_ends() {
        let taken =
            "Combat.a26 is taken in the ingest folder, so its kept file can't go back there";
        let mut planned = source_restore(false, vec![]);
        planned.content.refused = vec![stage_select_api::repair::KeptRestoreRefusal {
            id: 2,
            why: taken.into(),
        }];
        let shown = Restore::from(planned.clone());
        assert_eq!(
            shown.summary(),
            "Restores 1 kept file, 4 bytes. 1 is refused."
        );
        assert_eq!(shown.approve_label(), "Approve and restore 1 kept file");
        assert_eq!(shown.restorable(), 1);
        let rows: Vec<_> = (shown.rows.iter())
            .map(|r| (r.kind, r.outcome(), r.detail.as_deref()))
            .collect();
        assert_eq!(
            rows,
            [
                (KeptRestoreKind::Restore, None, None),
                (KeptRestoreKind::Refused, None, Some(taken)),
            ]
        );

        let mut every = planned.clone();
        every
            .content
            .refused
            .push(stage_select_api::repair::KeptRestoreRefusal {
                id: 1,
                why: taken.into(),
            });
        let every = Restore::from(every);
        assert_eq!(every.restorable(), 0);
        assert!(
            every
                .blockers()
                .iter()
                .any(|b| b.what == "Nothing to restore"),
            "{:?}",
            every.blockers()
        );
        assert!(shown.blockers().is_empty());
        assert_eq!(every.summary(), "Restores no kept files. 2 are refused.");

        let mut done = planned;
        done.approval = Some(Approval {
            digest: "r1".into(),
            actor: "you".into(),
            at: "2026-01-05T00:00:01Z".into(),
        });
        done.finished_at = Some("2026-01-05T00:00:02Z".into());
        done.outcomes = vec![restored(1, true, None), restored(2, false, Some(taken))];
        let done = Restore::from(done);
        assert_eq!(
            done.summary(),
            "Restored 1 of 2 kept files. 1 was left kept."
        );
        assert_eq!(
            (
                done.rows[1].kind,
                done.rows[1].outcome(),
                done.rows[1].detail.as_deref()
            ),
            (
                KeptRestoreKind::Left,
                Some(ItemOutcome::NotDone),
                Some(taken)
            )
        );
    }

    #[test]
    fn a_restore_is_approved_only_under_the_folder_whose_kept_files_it_restores() {
        let set = KeptPlace::SourceSet("Atari 2600".into());
        let restore = Restore::from(source_restore(false, vec![]));
        assert!(restore.belongs_to(&set));
        assert!(!restore.belongs_to(&KeptPlace::SourceSet("Atari 7800".into())));
        assert_eq!(restore.owner_id, 4);
        assert_eq!(
            restore.owner_href(&set).as_deref(),
            Some("/systems/Atari%202600?tab=kept")
        );
        let mut forgotten = source_restore(false, vec![]);
        forgotten.owner = None;
        let forgotten = Restore::from(forgotten);
        assert!(!forgotten.belongs_to(&set));
        assert_eq!(forgotten.owner_href(&set), None);

        let mut dropped = source_restore(false, vec![]);
        dropped.owner = Some("My Drop".into());
        let dropped = Restore::from(dropped);
        let drop = KeptPlace::IngestFolder("My Drop".into());
        assert!(dropped.belongs_to(&drop));
        assert!(!dropped.belongs_to(&KeptPlace::IngestFolder("Other".into())));
        assert_eq!(
            dropped
                .owner_href(&KeptPlace::IngestFolder("Other".into()))
                .as_deref(),
            Some("/ingest/My%20Drop?tab=kept")
        );
    }

    #[test]
    fn an_approved_deletion_still_under_way_says_so() {
        let deletion = Deletion::from(source_deletion(true, vec![]));
        assert_eq!(deletion.summary(), "Deleting 2 kept files.");
        assert!(
            deletion
                .rows
                .iter()
                .all(|r| r.kind == KeptDeletionKind::Delete)
        );
    }

    fn kept(
        place: KeptPlace,
        id: i64,
        size: u64,
        kept_at: &str,
        by: Option<SetAsideBy>,
    ) -> KeptRow {
        KeptRow {
            place,
            id,
            name: format!("file-{id}"),
            kept_name: format!("file-{id}.kept"),
            generation: 1,
            reason: "replaced".into(),
            size,
            kept_at: kept_at.into(),
            sha256: None,
            game: None,
            set_aside_by: by,
            directory: false,
        }
    }

    fn atari() -> KeptPlace {
        KeptPlace::SourceSet("Atari 2600".into())
    }

    fn play() -> KeptPlace {
        KeptPlace::LibraryFolder {
            id: 3,
            path: "play/atari".into(),
        }
    }

    fn drop_folder() -> KeptPlace {
        KeptPlace::IngestFolder("My Drop".into())
    }

    fn every_place() -> Vec<KeptRow> {
        vec![
            kept(
                atari(),
                1,
                1_000,
                "2026-11-29T00:00:00Z",
                Some(SetAsideBy::Repair {
                    source_set: "Atari 2600".into(),
                    plan: 7,
                }),
            ),
            kept(
                play(),
                2,
                2_000,
                "2026-10-01T00:00:00Z",
                Some(SetAsideBy::Build(12)),
            ),
            kept(atari(), 3, 500, "2026-08-01T00:00:00Z", None),
            kept(
                drop_folder(),
                4,
                4,
                "2026-11-01T00:00:00Z",
                Some(SetAsideBy::IngestPlan {
                    root: "My Drop".into(),
                    plan: 6,
                }),
            ),
            kept(
                KeptPlace::AdditionsSet("No-Intro/Atari 2600".into()),
                5,
                6,
                "2026-11-02T00:00:00Z",
                Some(SetAsideBy::Retired(8)),
            ),
        ]
    }

    fn ids(rows: &[KeptRow], filter: &KeptFilter) -> Vec<i64> {
        rows.iter()
            .filter(|r| filter.keeps(r))
            .map(|r| r.id)
            .collect()
    }

    #[test]
    fn each_place_links_to_the_list_filtered_to_it() {
        assert_eq!(atari().slug(), "source-set:Atari 2600");
        assert_eq!(
            play().slug(),
            "library-folder:3",
            "a library folder by its id"
        );
        assert_eq!(
            atari().kept_href(),
            "/activity/kept?place=source-set%3AAtari%202600"
        );
        assert_eq!(
            play().kept_href(),
            "/activity/kept?place=library-folder%3A3"
        );
        assert_eq!(
            PlaceFilter::parse(Some("source-set:Atari 2600")),
            PlaceFilter::One("source-set:Atari 2600".into())
        );
    }

    #[test]
    fn the_list_filters_by_place_kind_or_one_place() {
        let rows = every_place();
        let by_place = |value: Option<&str>| {
            ids(
                &rows,
                &KeptFilter {
                    place: PlaceFilter::parse(value),
                    ..KeptFilter::default()
                },
            )
        };
        assert_eq!(by_place(None), [1, 2, 3, 4, 5]);
        assert_eq!(by_place(Some("source-set")), [1, 3]);
        assert_eq!(by_place(Some("library-folder")), [2]);
        assert_eq!(by_place(Some("additions-set")), [5]);
        assert_eq!(by_place(Some("library-folder:3")), [2]);
        assert_eq!(by_place(Some("library-folder:4")), Vec::<i64>::new());
        assert_eq!(
            by_place(Some("nonsense")),
            [1, 2, 3, 4, 5],
            "an unknown kind keeps every place"
        );
        assert_eq!(
            PlaceFilter::parse(Some("source-set")).value().as_deref(),
            Some("source-set")
        );
        assert_eq!(PlaceFilter::Every.value(), None);
    }

    #[test]
    fn the_list_filters_by_what_set_a_file_aside() {
        let rows = every_place();
        let by = |value: Option<&str>| {
            ids(
                &rows,
                &KeptFilter {
                    by: ByFilter::parse(value),
                    ..KeptFilter::default()
                },
            )
        };
        assert_eq!(by(None), [1, 2, 3, 4, 5]);
        assert_eq!(by(Some("repair")), [1]);
        assert_eq!(by(Some("build")), [2]);
        assert_eq!(by(Some("ingest-plan")), [4]);
        assert_eq!(by(Some("retired")), [5]);
        assert_eq!(by(Some("nonsense")), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn the_list_filters_by_age_and_the_filters_combine() {
        let rows = every_place();
        assert_eq!(parse_age(Some("30")), Some(30));
        assert_eq!(parse_age(Some("12")), None, "only an age it offers");
        assert_eq!(parse_age(None), None);
        // 30 days before 2026-11-30.
        let older = KeptFilter {
            before: Some("2026-10-31T00:00:00.000Z".into()),
            ..KeptFilter::default()
        };
        assert_eq!(ids(&rows, &older), [2, 3]);
        let both = KeptFilter {
            place: PlaceFilter::Kind(PlaceKind::SourceSet),
            by: ByFilter::Anything,
            before: older.before.clone(),
        };
        assert_eq!(ids(&rows, &both), [3]);
        assert!(KeptFilter::default().is_every());
        assert!(!both.is_every());
    }

    #[test]
    fn the_strip_sums_the_space_kept_per_kind_of_place_and_the_bar_what_is_checked() {
        let rows = every_place();
        assert_eq!(
            space(&rows),
            [
                (PlaceKind::SourceSet, 2, 1_500),
                (PlaceKind::LibraryFolder, 1, 2_000),
                (PlaceKind::IngestFolder, 1, 4),
                (PlaceKind::AdditionsSet, 1, 6),
            ]
        );
        assert_eq!(space(&rows[..1]), [(PlaceKind::SourceSet, 1, 1_000)]);
        assert_eq!(summary(&rows), "5 kept files, 3.5 KB");
        assert_eq!(tally(&rows[..3]), "3.5 KB in 2 places");
        assert_eq!(tally(&rows[..1]), "1.0 KB in 1 place");
        let shown: Vec<String> = places(&rows).iter().map(KeptPlace::slug).collect();
        assert_eq!(
            shown,
            [
                "source-set:Atari 2600",
                "library-folder:3",
                "ingest-folder:My Drop",
                "additions-set:No-Intro/Atari 2600",
            ]
        );
    }

    #[test]
    fn checked_rows_of_several_places_make_one_deletion_per_place() {
        let rows = every_place();
        let split = deletions_by_place(&rows[..4]);
        let shown: Vec<(String, Vec<i64>, bool)> = split
            .into_iter()
            .map(|(p, d)| (p.slug(), d.ids, d.all))
            .collect();
        assert_eq!(
            shown,
            [
                ("source-set:Atari 2600".to_string(), vec![1, 3], false),
                ("library-folder:3".to_string(), vec![2], false),
                ("ingest-folder:My Drop".to_string(), vec![4], false),
            ]
        );
    }

    #[test]
    fn deleting_every_file_of_a_place_needs_one_place_chosen() {
        let rows = places(&every_place());
        let at = |place: PlaceFilter| KeptFilter {
            place,
            ..KeptFilter::default()
        };
        let library = || PlaceFilter::One("library-folder:3".into());
        assert_eq!(one_place(&at(library()), "", &rows), Ok(play()));
        assert_eq!(
            one_place(&at(PlaceFilter::Every), "", &rows),
            Err("Choose one place under Kept in first.".into())
        );
        assert_eq!(
            one_place(&at(PlaceFilter::Kind(PlaceKind::SourceSet)), "", &rows),
            Err("Choose one place under Kept in first.".into())
        );
        assert_eq!(
            one_place(&at(PlaceFilter::One("library-folder:9".into())), "", &rows),
            Err("This place keeps no files.".into())
        );
        let hiding = "Clear the filter text, Set aside by and Older than first: this deletes every kept file of the place.";
        let by = KeptFilter {
            by: ByFilter::Build,
            ..at(library())
        };
        assert_eq!(
            one_place(&by, "", &rows),
            Err(hiding.into()),
            "it would delete files the list hides"
        );
        let older = KeptFilter {
            before: Some("2026-10-31T00:00:00Z".into()),
            ..at(library())
        };
        assert_eq!(one_place(&older, "", &rows), Err(hiding.into()));
    }

    fn planned(id: i64, files: &[(i64, u64)]) -> Deletion {
        Deletion {
            id,
            digest: format!("d{id}"),
            approved: false,
            finished: false,
            recovery_error: None,
            rows: files
                .iter()
                .map(|(file, size)| DeletionRow {
                    id: *file,
                    name: format!("file-{file}"),
                    kept_name: format!("file-{file}.kept"),
                    generation: 1,
                    size: *size,
                    reviewed: None,
                    kind: KeptDeletionKind::Delete,
                    detail: None,
                })
                .collect(),
            owner: DeletionOwner::Named {
                id: 4,
                name: Some("Atari 2600".into()),
            },
        }
    }

    fn carried_out(mut d: Deletion, left: &[i64]) -> Deletion {
        d.approved = true;
        d.finished = true;
        for row in &mut d.rows {
            row.kind = if left.contains(&row.id) {
                KeptDeletionKind::Left
            } else {
                KeptDeletionKind::Deleted
            };
        }
        d
    }

    #[test]
    fn a_deletion_across_places_says_it_is_one_plan_per_place_approved_together() {
        let across = Deletions(vec![
            PlaceDeletion::planned(atari(), planned(5, &[(1, 1_000), (3, 500)])),
            PlaceDeletion::planned(play(), planned(9, &[(2, 2_000)])),
            PlaceDeletion::refused(drop_folder(), "the folder is busy with a job".into()),
        ]);
        assert_eq!(across.title(), "Delete 3 kept files");
        assert_eq!(
            across.summary(),
            "Deletes 3 kept files, 3.5 KB, in 2 places. One plan for each place, approved together. 1 place \
             refused, and says why below."
        );
        assert_eq!(
            across.approve_label(),
            "Approve 2 plans and delete 3 kept files"
        );
        assert_eq!(across.tokens(), "source-set-5,library-folder-9");
        assert_eq!(
            parse_deletions("source-set-5,library-folder-9,nonsense,ingest-folder-x"),
            [(PlaceKind::SourceSet, 5), (PlaceKind::LibraryFolder, 9)]
        );
        assert_eq!(across.0[2].line(), "Refused: the folder is busy with a job");
        let rows: Vec<(String, i64)> = across
            .rows()
            .iter()
            .map(|r| (r.place.slug(), r.row.id))
            .collect();
        assert_eq!(
            rows,
            [
                ("source-set:Atari 2600".to_string(), 1),
                ("source-set:Atari 2600".to_string(), 3),
                ("library-folder:3".to_string(), 2),
            ],
            "each file under its place"
        );
        assert_eq!(across.rows()[2].key(), "library-folder-9-2");

        let one = Deletions(vec![PlaceDeletion::planned(
            atari(),
            planned(5, &[(1, 1_000)]),
        )]);
        assert_eq!(
            one.summary(),
            "Deletes 1 kept file, 1.0 KB, in 1 place. One plan, for its place."
        );
        assert_eq!(
            one.approve_label(),
            "Approve the plan and delete 1 kept file"
        );
    }

    #[test]
    fn approving_goes_place_by_place_and_one_place_refusing_doesnt_stop_the_others() {
        let mut across = Deletions(vec![
            PlaceDeletion::planned(atari(), planned(5, &[(1, 1_000), (3, 500)])),
            PlaceDeletion::planned(play(), planned(9, &[(2, 2_000)])),
            PlaceDeletion::planned(drop_folder(), planned(2, &[(4, 4)])),
        ]);
        let going: Vec<i64> = across.to_approve().iter().map(|(_, d)| d.id).collect();
        assert_eq!(going, [5, 9, 2]);

        across.approved(
            &atari(),
            Ok(carried_out(planned(5, &[(1, 1_000), (3, 500)]), &[3])),
        );
        across.approved(&play(), Err("its folder is missing".into()));
        assert!(!across.settled());
        assert!(
            across
                .summary()
                .ends_with("1 place refused, and says why below."),
            "a place refusing approval no longer counts as deleting: {}",
            across.summary()
        );
        across.approved(&drop_folder(), Ok(carried_out(planned(2, &[(4, 4)]), &[])));
        assert!(across.settled(), "a refused place is settled too");

        let lines: Vec<String> = across.0.iter().map(PlaceDeletion::line).collect();
        assert_eq!(
            lines,
            [
                "Deleted 1 of 2 kept files. 1 was left kept.",
                "Refused: its folder is missing",
                "Deleted 1 kept file.",
            ]
        );
        let outcomes: Vec<(String, Option<ItemOutcome>)> = across
            .rows()
            .iter()
            .map(|r| (r.place.slug(), r.row.outcome()))
            .collect();
        assert_eq!(
            outcomes,
            [
                ("source-set:Atari 2600".to_string(), Some(ItemOutcome::Done)),
                (
                    "source-set:Atari 2600".to_string(),
                    Some(ItemOutcome::NotDone)
                ),
                ("library-folder:3".to_string(), Some(ItemOutcome::NotDone)),
                ("ingest-folder:My Drop".to_string(), Some(ItemOutcome::Done)),
            ]
        );
    }

    #[test]
    fn a_deletion_under_review_finds_its_place_by_its_owner() {
        let set = planned(5, &[(1, 1)]);
        assert_eq!(
            owner_place(PlaceKind::SourceSet, &set, |_| None),
            Some(atari())
        );
        assert_eq!(
            owner_place(PlaceKind::IngestFolder, &set, |_| None),
            Some(KeptPlace::IngestFolder("Atari 2600".into()))
        );
        let mut library = planned(9, &[(2, 1)]);
        library.owner = DeletionOwner::LibraryFolder(3);
        assert_eq!(
            owner_place(PlaceKind::LibraryFolder, &library, |id| (id == 3)
                .then(|| "play/atari".to_string())),
            Some(play())
        );
        assert_eq!(
            owner_place(PlaceKind::LibraryFolder, &library, |_| None).map(|p| p.name()),
            Some("library folder #3".to_string())
        );
        let mut forgotten = planned(5, &[(1, 1)]);
        forgotten.owner = DeletionOwner::Named { id: 4, name: None };
        assert_eq!(
            owner_place(PlaceKind::SourceSet, &forgotten, |_| None),
            None
        );
    }

    #[test]
    fn a_deletion_of_an_unregistered_place_is_refused_here() {
        let mut forgotten = planned(5, &[(1, 1)]);
        forgotten.owner = DeletionOwner::Named { id: 4, name: None };
        let part = PlaceDeletion::loaded(PlaceKind::SourceSet, forgotten, |_| None);
        assert_eq!(part.place.name(), "An unregistered source set");
        assert!(part.refused.is_some());
        let across = Deletions(vec![part]);
        assert!(across.to_approve().is_empty(), "never approved from here");
        assert_eq!(across.rows().len(), 1, "its files still show");
        let part = PlaceDeletion::loaded(PlaceKind::SourceSet, planned(5, &[(1, 1)]), |_| None);
        assert_eq!(part, PlaceDeletion::planned(atari(), planned(5, &[(1, 1)])));
        assert_eq!(
            PlaceKind::AdditionsSet.deletion_path(9),
            "/additions-kept-deletions/9"
        );
    }

    #[test]
    fn a_plan_that_cant_be_loaded_says_why_and_leaves_the_others() {
        let across = Deletions(vec![
            PlaceDeletion::unloaded(PlaceKind::IngestFolder, 7, "not found".into()),
            PlaceDeletion::planned(atari(), planned(5, &[(1, 1_000)])),
        ]);
        assert_eq!(
            across.0[0].line(),
            "Refused: its plan couldn't be loaded: not found"
        );
        assert_eq!(across.0[0].place.name(), "plan #7");
        assert_eq!(across.to_approve().len(), 1);
    }

    #[test]
    fn deleting_every_file_of_a_place_waits_while_the_filter_text_hides_some() {
        let rows = places(&every_place());
        let at = KeptFilter {
            place: PlaceFilter::One("source-set:Atari 2600".into()),
            ..KeptFilter::default()
        };
        assert_eq!(one_place(&at, "  ", &rows), Ok(atari()));
        assert!(one_place(&at, "file-1", &rows).is_err());
        let kept = every_place();
        let shown: Vec<i64> = kept
            .iter()
            .filter(|r| at.shows(r, "FILE-1"))
            .map(|r| r.id)
            .collect();
        assert_eq!(shown, [1], "the text matches as the grid does");
        let shown: Vec<i64> = kept
            .iter()
            .filter(|r| at.shows(r, ""))
            .map(|r| r.id)
            .collect();
        assert_eq!(shown, [1, 3]);
    }

    #[test]
    fn library_folders_of_one_path_under_two_roots_are_two_places() {
        let play = KeptPlace::LibraryFolder {
            id: 3,
            path: "play: atari-2600".into(),
        };
        let spare = KeptPlace::LibraryFolder {
            id: 4,
            path: "spare: atari-2600".into(),
        };
        let rows = vec![
            kept(play.clone(), 1, 1, "2026-01-01T00:00:00Z", None),
            kept(spare.clone(), 2, 1, "2026-01-01T00:00:00Z", None),
        ];
        let labels: Vec<String> = places(&rows).iter().map(KeptPlace::label).collect();
        assert_eq!(
            labels,
            [
                "library folder play: atari-2600",
                "library folder spare: atari-2600"
            ]
        );
        assert_ne!(play.slug(), spare.slug());
    }

    #[test]
    fn an_old_link_to_a_places_review_opens_it_in_activity() {
        assert_eq!(
            play().deletion_href(12),
            "/activity/kept?place=library-folder%3A3&deleting=library-folder-12"
        );
    }

    #[test]
    fn a_place_refusing_approval_leaves_its_files_not_done_and_the_summary_counts_them() {
        let mut across = Deletions(vec![
            PlaceDeletion::planned(atari(), planned(5, &[(1, 1_000)])),
            PlaceDeletion::planned(play(), planned(9, &[(2, 2_000), (6, 10)])),
        ]);
        let mut partly = planned(9, &[(2, 2_000), (6, 10)]);
        partly.rows[0].kind = KeptDeletionKind::Deleted;
        across.0[1].deletion = Some(partly);
        across.approved(&atari(), Ok(carried_out(planned(5, &[(1, 1_000)]), &[])));
        across.approved(&play(), Err("its folder is missing".into()));
        assert!(across.settled());
        let outcomes: Vec<Option<ItemOutcome>> =
            across.rows().iter().map(|r| r.row.outcome()).collect();
        assert_eq!(
            outcomes,
            [
                Some(ItemOutcome::Done),
                Some(ItemOutcome::Done),
                Some(ItemOutcome::NotDone)
            ],
            "an outcome the Service recorded stays; the rest are not done"
        );
        assert_eq!(
            across.rows()[2].row.detail.as_deref(),
            Some("Its place refused: its folder is missing")
        );
        assert_eq!(
            across.summary(),
            "Deleted 2 of 3 kept files. 1 place refused, and says why below."
        );
        assert_eq!(across.title(), "Delete 3 kept files");
    }
}
