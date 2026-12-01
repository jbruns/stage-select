//! The kept-files view's pure logic: one row model for the kept files of a Library Folder, an Ingest Folder, a Source
//! Set and an Additions Set, what set each aside and where that links, and the count and total size a place's link
//! leads with. On Activity's one list of every place's kept files: its filters (by place, by what set a file aside, by
//! age), the space kept per kind of place and in total, which checked files can be restored and why not, and deleting
//! or restoring checked files of several places as one plan per place (#465), reviewed together and approved as one
//! Job, whose report gives each file its outcome under its place. A Library Folder's and an Additions Set's files go
//! back their own way: through the folder's cleanup, and by restoring each Addition.

use stage_select_api::build::{
    KeptDeletion, KeptDeletionOutcome, KeptFile, KeptRestoreOutcome, PlanCleanup, RETENTION,
};
use stage_select_api::ingest::IngestKeptFile;
use stage_select_api::kept::{
    ApproveKept, KeptApproval, KeptApprove, KeptOperation, KeptPick, KeptPlace as Place,
    KeptPlaceState, KeptPlanning, PlanKept,
};
use stage_select_api::repair::{
    KeptFileReviewed, SourceKeptDeletion, SourceKeptFile, SourceKeptRestore,
    SourceKeptRestoreContent,
};

use crate::build_model::keep_reason_label;
use crate::ingest_model::size;
use crate::parts::plan_model::PlanBlocker;
use crate::parts::plan_model::{Does, plan_line};
use crate::parts::status::{ItemOutcome, KeptDeletionKind, KeptFileKind, KeptRestoreKind};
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
        self.review_href(KeptOperation::Delete, deletion)
    }

    /// Activity's review of this place's restore `restore`: where an old link to the place's own review now goes.
    pub fn restore_href(&self, restore: i64) -> String {
        self.review_href(KeptOperation::Restore, restore)
    }

    fn review_href(&self, op: KeptOperation, plan: i64) -> String {
        format!(
            "{}&{}={}",
            self.kept_href(),
            review_key(op),
            encode(&plan_token(self.place_kind(), plan))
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

    /// The place's own page.
    pub fn href(&self) -> String {
        match self {
            KeptPlace::LibraryFolder { id, .. } => crate::system_model::build::folder_link(*id),
            KeptPlace::IngestFolder(root) => crate::ingest_model::ingest_href(Some(root)),
            KeptPlace::SourceSet(name) => format!("/systems/{}", encode(name)),
            KeptPlace::AdditionsSet(system) => crate::ingest_model::additions_href(Some(system)),
        }
    }

    /// Where its kept files are listed, under `/api/v1`.
    pub fn files_path(&self) -> String {
        self.under("kept-files")
    }

    /// Whether this list's one approval restores its kept files: a source set's and an ingest folder's, each through
    /// its own restore. A library folder's go back through its cleanup and an additions set's by restoring each
    /// addition, each where that is reviewed.
    pub fn restored_here(&self) -> bool {
        matches!(self, KeptPlace::SourceSet(_) | KeptPlace::IngestFolder(_))
    }

    /// What restoring its kept files does, said before you approve it.
    pub fn restore_does(&self) -> &'static str {
        match self {
            KeptPlace::SourceSet(_) => {
                "Each goes back in place of what the repair wrote, only while that name is free. The source set is \
                 then stale until your next audit reads what came back."
            }
            KeptPlace::IngestFolder(_) => {
                "Each goes back into the ingest folder, only while that name is free, and your next scan assesses \
                 it again."
            }
            KeptPlace::LibraryFolder { .. } => {
                "Each goes back into the library folder through its cleanup, which a build carries out."
            }
            KeptPlace::AdditionsSet(_) => {
                "Each comes back by restoring its addition, which puts its file back into your builds."
            }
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
            SetAsideBy::Retired(id) => crate::ingest_model::addition_href(*id),
            SetAsideBy::IngestPlan { root, plan } => crate::ingest_model::plan_href(root, *plan),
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
    /// The id of its place, which a plan of its kept files names.
    pub owner: i64,
    /// Whether Stage Select may change its place: false only for a source set you haven't allowed it to change.
    pub may_change: bool,
}

impl KeptRow {
    /// Why it can't be restored, known before anything is planned: none when it can.
    pub fn restore_refusal(&self) -> Option<String> {
        match (&self.place, &self.set_aside_by) {
            (KeptPlace::SourceSet(name), _) if !self.may_change => Some(format!(
                "Stage Select may not change the source set {name}, so nothing goes back into it. Allow it in the \
                 system's settings first."
            )),
            (KeptPlace::AdditionsSet(_), Some(SetAsideBy::Retired(_))) => None,
            (KeptPlace::AdditionsSet(_), _) => Some(
                "A build kept it, not a retired addition, so no addition brings it back."
                    .to_string(),
            ),
            _ => None,
        }
    }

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
            owner: id,
            may_change: true,
        }
    }

    /// A kept file of the ingest folder `root`, registered as `id`.
    pub fn ingest(root: &str, id: i64, f: IngestKeptFile) -> KeptRow {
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
            owner: id,
            may_change: true,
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
            owner: f.source_set,
            may_change: true,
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
/// The URL key naming the restores under review, one per place.
pub const RESTORING_KEY: &str = "restoring";
/// The URL key naming the job approving the plans under review.
pub const APPROVAL_KEY: &str = "approval";
/// The URL key naming the checked files a review shows that no plan in its URL covers.
pub const FILES_KEY: &str = "files";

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

    /// Its name in the Service's requests.
    pub fn api(self) -> Place {
        match self {
            PlaceKind::SourceSet => Place::SourceSet,
            PlaceKind::LibraryFolder => Place::LibraryFolder,
            PlaceKind::IngestFolder => Place::IngestFolder,
            PlaceKind::AdditionsSet => Place::AdditionsSet,
        }
    }

    pub fn of_api(place: Place) -> PlaceKind {
        match place {
            Place::SourceSet => PlaceKind::SourceSet,
            Place::LibraryFolder => PlaceKind::LibraryFolder,
            Place::IngestFolder => PlaceKind::IngestFolder,
            Place::AdditionsSet => PlaceKind::AdditionsSet,
        }
    }

    /// A place of this kind standing for one whose name isn't known, `id` its id, by `name`.
    fn named(self, id: i64, name: String) -> KeptPlace {
        match self {
            PlaceKind::LibraryFolder => KeptPlace::LibraryFolder { id, path: name },
            PlaceKind::IngestFolder => KeptPlace::IngestFolder(name),
            PlaceKind::SourceSet => KeptPlace::SourceSet(name),
            PlaceKind::AdditionsSet => KeptPlace::AdditionsSet(name),
        }
    }

    /// Where a plan of this kind of place doing `op` is, under `/api/v1`: plans are numbered per kind and operation.
    /// None for a restore of a library folder's or an additions set's, which go back their own way.
    pub fn plan_path(self, op: KeptOperation, plan: i64) -> Option<String> {
        match (op, self) {
            (KeptOperation::Delete, _) => Some(self.deletion_path(plan)),
            (KeptOperation::Restore, PlaceKind::SourceSet) => {
                Some(format!("/source-kept-restores/{plan}"))
            }
            (KeptOperation::Restore, PlaceKind::IngestFolder) => {
                Some(format!("/ingest-kept-restores/{plan}"))
            }
            (KeptOperation::Restore, _) => None,
        }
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

/// Why "Restore…" is refused for the checked `rows`: when none of them can go back, why not, each reason once. None
/// when any can, and the review says why of each that can't.
pub fn restore_refusal(rows: &[KeptRow]) -> Option<String> {
    let mut whys: Vec<String> = Vec::new();
    for row in rows {
        let why = row.restore_refusal()?;
        if !whys.contains(&why) {
            whys.push(why);
        }
    }
    match whys.len() {
        0 => None,
        1 => whys.pop(),
        _ => Some(format!("None of these can go back. {}", whys.join(" "))),
    }
}

/// One plan under review in the URL's `deleting` or `restoring`: its kind of place, which says where it is, and its id.
pub fn plan_token(kind: PlaceKind, id: i64) -> String {
    format!("{}-{id}", kind.slug())
}

/// The plans the URL's `deleting` or `restoring` names, in its order.
pub fn parse_plans(value: &str) -> Vec<(PlaceKind, i64)> {
    (value.split(','))
        .filter_map(|token| {
            let (kind, id) = token.rsplit_once('-')?;
            Some((PlaceKind::of_slug(kind)?, id.parse().ok()?))
        })
        .collect()
}

/// The URL key naming the plans under review that do `op`.
pub fn review_key(op: KeptOperation) -> &'static str {
    match op {
        KeptOperation::Delete => DELETING_KEY,
        KeptOperation::Restore => RESTORING_KEY,
    }
}

/// What the review's cancel button says while the job carrying out its plans is queued or running.
pub fn cancel_label(op: KeptOperation) -> &'static str {
    match op {
        KeptOperation::Delete => "Cancel deleting",
        KeptOperation::Restore => "Cancel restoring",
    }
}

/// "delete", "restore".
fn verb(op: KeptOperation) -> &'static str {
    match op {
        KeptOperation::Delete => "delete",
        KeptOperation::Restore => "restore",
    }
}

/// The place a plan of `kind` changes, by its owner: a library folder's root and path from `path`, where known. None
/// once its owner is unregistered.
pub fn owner_place(
    kind: PlaceKind,
    owner: &DeletionOwner,
    path: impl Fn(i64) -> Option<String>,
) -> Option<KeptPlace> {
    match (owner, kind) {
        (DeletionOwner::LibraryFolder(id), _) => Some(KeptPlace::LibraryFolder {
            id: *id,
            path: path(*id).unwrap_or_else(|| format!("#{id}")),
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

/// The checked kept files of one place, and what planning asks of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub place: KeptPlace,
    pub pick: KeptPick,
    /// The rows you saw checked, or every file of the place for "delete every kept file here".
    pub rows: Vec<KeptRow>,
}

/// A place whose kept files go back their own way, not through this list's approval: a library folder's through its
/// cleanup, an additions set's by restoring each addition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elsewhere {
    pub place: KeptPlace,
    pub rows: Vec<KeptRow>,
}

impl Elsewhere {
    /// What putting its files back does, and where you do it: one line under the place's name.
    pub fn line(&self) -> String {
        let total = self.rows.iter().map(|r| r.size).sum();
        let how = match &self.place {
            KeptPlace::LibraryFolder { .. } => {
                "Plan the cleanup that puts them back, then review and approve it with the folder's plan."
            }
            _ => "Restore each addition from the additions list.",
        };
        format!(
            "{}, {}. {} Not approved here: {how}",
            files(self.rows.len()),
            size(total),
            self.place.restore_does()
        )
    }

    /// The library folder's cleanup that puts its files back: its id and the request. None for an additions set.
    pub fn cleanup(&self) -> Option<(i64, PlanCleanup)> {
        match &self.place {
            KeptPlace::LibraryFolder { id, .. } => Some((
                *id,
                PlanCleanup {
                    restore: self.rows.iter().map(|r| r.id).collect(),
                    ..PlanCleanup::default()
                },
            )),
            _ => None,
        }
    }

    /// The retired additions whose restoring brings its files back, each once.
    pub fn additions(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = Vec::new();
        for row in &self.rows {
            if let Some(SetAsideBy::Retired(id)) = row.set_aside_by
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
        ids
    }
}

/// Checked kept files split by place for one operation: what planning asks for, the places whose files go back their
/// own way, and the places refused before anything is planned, each checked file with why.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Split {
    pub picks: Vec<Pick>,
    pub elsewhere: Vec<Elsewhere>,
    pub refused: Vec<PlacePlan>,
}

impl Split {
    /// Whether nothing checked is left for planning or for going back its own way.
    pub fn is_empty(&self) -> bool {
        self.picks.is_empty() && self.elsewhere.is_empty() && self.refused.is_empty()
    }

    /// The request planning makes: one pick per place.
    pub fn request(&self) -> PlanKept {
        PlanKept {
            picks: self.picks.iter().map(|p| p.pick.clone()).collect(),
        }
    }
}

/// Splits `rows`, the rows you checked, by place, in the order the places first come, for `op`: each place one pick.
/// A restore picks only a source set's and an ingest folder's files; a library folder's and an additions set's go
/// back their own way, and a file that can't go back at all is refused with why.
pub fn split(op: KeptOperation, rows: &[KeptRow]) -> Split {
    let mut by: Vec<(KeptPlace, Vec<KeptRow>)> = Vec::new();
    for row in rows {
        match by.iter_mut().find(|(p, _)| *p == row.place) {
            Some((_, of)) => of.push(row.clone()),
            None => by.push((row.place.clone(), vec![row.clone()])),
        }
    }
    let mut split = Split::default();
    for (place, of) in by {
        let (going, refused): (Vec<KeptRow>, Vec<KeptRow>) = match op {
            KeptOperation::Delete => (of, Vec::new()),
            KeptOperation::Restore => of.into_iter().partition(|r| r.restore_refusal().is_none()),
        };
        if !refused.is_empty() {
            split
                .refused
                .push(PlacePlan::unplanned(op, place.clone(), &refused, None));
        }
        if going.is_empty() {
            continue;
        }
        if op == KeptOperation::Restore && !place.restored_here() {
            split.elsewhere.push(Elsewhere { place, rows: going });
            continue;
        }
        split.picks.push(Pick {
            pick: KeptPick {
                operation: op,
                place: place.place_kind().api(),
                id: going[0].owner,
                ids: going.iter().map(|r| r.id).collect(),
                all: false,
            },
            place,
            rows: going,
        });
    }
    split
}

/// Deleting every kept file of `place`, whose files are among `rows`: the one pick "Delete every kept file here" makes.
pub fn deleting_every(place: &KeptPlace, rows: &[KeptRow]) -> Option<Pick> {
    let of: Vec<KeptRow> = rows.iter().filter(|r| r.place == *place).cloned().collect();
    let owner = of.first()?.owner;
    Some(Pick {
        place: place.clone(),
        pick: KeptPick {
            operation: KeptOperation::Delete,
            place: place.place_kind().api(),
            id: owner,
            ids: Vec::new(),
            all: true,
        },
        rows: of,
    })
}

/// What planning `picks` made, in the URL's `deleting` or `restoring`, and each place it made no plan for, refused
/// with why: its checked files each left as they are.
pub fn made(
    op: KeptOperation,
    picks: &[Pick],
    planning: &KeptPlanning,
) -> (String, Vec<PlacePlan>) {
    let mut tokens = Vec::new();
    let mut refused = Vec::new();
    for (at, pick) in picks.iter().enumerate() {
        // A pick the planning has no word of was never reached.
        let planned = planning.planned.get(at);
        match (
            planned.and_then(|p| p.plan),
            planned.and_then(|p| p.error.clone()),
        ) {
            (Some(plan), _) => tokens.push(plan_token(pick.place.place_kind(), plan)),
            (None, error) => refused.push(PlacePlan::unplanned(
                op,
                pick.place.clone(),
                &pick.rows,
                Some(error.unwrap_or_else(|| {
                    "planning stopped before it reached this place".to_string()
                })),
            )),
        }
    }
    (tokens.join(","), refused)
}

/// The URL's `files`: each checked file the review shows that no plan in its URL covers (refused before planning,
/// of a place planning made no plan for, or going back its own way), so the review rebuilds them when you come back
/// to it. Empty when there are none.
pub fn files_token(unplanned: &[PlacePlan], elsewhere: &[Elsewhere]) -> String {
    let refused = unplanned.iter().flat_map(|p| {
        let kind = p.place.place_kind();
        p.unplanned.iter().map(move |f| plan_token(kind, f.id))
    });
    let theirs = (elsewhere.iter()).flat_map(|e| {
        e.rows
            .iter()
            .map(|r| plan_token(r.place.place_kind(), r.id))
    });
    refused.chain(theirs).collect::<Vec<_>>().join(",")
}

/// The kept files of `rows` the URL's `files` names, in the list's order.
pub fn named_files(files: &str, rows: &[KeptRow]) -> Vec<KeptRow> {
    let named = parse_plans(files);
    (rows.iter())
        .filter(|r| named.contains(&(r.place.place_kind(), r.id)))
        .cloned()
        .collect()
}

/// The review's files no plan covers, rebuilt from `checked`, those the URL's `files` names that are still kept:
/// each refused with why, each going back its own way, and those of a place planning made no plan for, whose reason
/// planning gave is gone, so they say only that.
pub fn unnamed(op: KeptOperation, checked: &[KeptRow]) -> (Vec<PlacePlan>, Vec<Elsewhere>) {
    let split = split(op, checked);
    let mut refused = split.refused;
    refused.extend(split.picks.into_iter().map(|pick| {
        PlacePlan::unplanned(
            op,
            pick.place,
            &pick.rows,
            Some("no plan was made for these: check them again to plan them".to_string()),
        )
    }));
    (refused, split.elsewhere)
}

/// The review a kept files job's report rebuilds, for its row in Activity: what its plans do and their tokens, in its
/// order. None when it names no plan.
pub fn reviewed(approval: &KeptApproval) -> Option<(KeptOperation, String)> {
    let op = approval.places.first()?.operation;
    let tokens = (approval.places.iter())
        .filter(|p| p.operation == op)
        .map(|p| plan_token(PlaceKind::of_api(p.place), p.plan))
        .collect::<Vec<_>>()
        .join(",");
    Some((op, tokens))
}

/// The review of kept files job `job`, rebuilt from its report: Activity's kept files, at its plans and its job.
pub fn approval_href(job: i64) -> String {
    format!("/activity/kept?{APPROVAL_KEY}={job}")
}

/// One kept file in a plan of Activity's kept files: as the plan covers it, and what became of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanFile {
    pub id: i64,
    /// Where it was, and a restore puts it back, in its folder.
    pub name: String,
    pub kept_name: String,
    pub generation: u64,
    pub size: u64,
    pub kind: KeptFileKind,
    /// Why it was refused or left kept, or how it went.
    pub detail: Option<String>,
    /// The SHA-256 recorded when it was kept, as a deletion was planned with it.
    pub reviewed: Option<String>,
}

impl PlanFile {
    pub fn kept_path(&self) -> String {
        format!("{RETENTION}/{}/{}", self.generation, self.kept_name)
    }

    /// What became of it once its plan was carried out: none while it is still to do.
    pub fn outcome(&self) -> Option<ItemOutcome> {
        match self.kind {
            KeptFileKind::Deletion(KeptDeletionKind::Deleted)
            | KeptFileKind::Restore(KeptRestoreKind::Restored) => Some(ItemOutcome::Done),
            KeptFileKind::Deletion(KeptDeletionKind::Left)
            | KeptFileKind::Restore(KeptRestoreKind::Left) => Some(ItemOutcome::NotDone),
            _ => None,
        }
    }

    /// Whether it has no outcome yet.
    fn pending(&self) -> bool {
        self.outcome().is_none()
    }

    /// Whether approving its plan changes it: it is to delete or to restore, not refused.
    fn going(&self) -> bool {
        matches!(
            self.kind,
            KeptFileKind::Deletion(KeptDeletionKind::Delete)
                | KeptFileKind::Restore(KeptRestoreKind::Restore)
        )
    }

    fn op(&self) -> KeptOperation {
        match self.kind {
            KeptFileKind::Deletion(_) => KeptOperation::Delete,
            KeptFileKind::Restore(_) => KeptOperation::Restore,
        }
    }

    /// Done, as its plan says.
    fn finish(&mut self, detail: Option<String>) {
        self.kind = match self.op() {
            KeptOperation::Delete => KeptFileKind::Deletion(KeptDeletionKind::Deleted),
            KeptOperation::Restore => KeptFileKind::Restore(KeptRestoreKind::Restored),
        };
        self.detail = detail;
    }

    /// Left kept, saying `why`; a file refused at planning keeps its own reason.
    fn leave(&mut self, why: String) {
        let refused = self.kind == KeptFileKind::Restore(KeptRestoreKind::Refused);
        self.kind = match self.op() {
            KeptOperation::Delete => KeptFileKind::Deletion(KeptDeletionKind::Left),
            KeptOperation::Restore => KeptFileKind::Restore(KeptRestoreKind::Left),
        };
        if !(refused && self.detail.is_some()) {
            self.detail = Some(why);
        }
    }

    /// A checked file no plan covers, left as it is, saying `why`.
    fn unplanned(op: KeptOperation, row: &KeptRow, why: String) -> PlanFile {
        let mut file = PlanFile {
            id: row.id,
            name: row.name.clone(),
            kept_name: row.kept_name.clone(),
            generation: row.generation,
            size: row.size,
            kind: match op {
                KeptOperation::Delete => KeptFileKind::Deletion(KeptDeletionKind::Delete),
                KeptOperation::Restore => KeptFileKind::Restore(KeptRestoreKind::Restore),
            },
            detail: None,
            reviewed: None,
        };
        file.leave(why);
        file
    }
}

impl From<DeletionRow> for PlanFile {
    fn from(r: DeletionRow) -> Self {
        PlanFile {
            id: r.id,
            name: r.name,
            kept_name: r.kept_name,
            generation: r.generation,
            size: r.size,
            kind: KeptFileKind::Deletion(r.kind),
            detail: r.detail,
            reviewed: r.reviewed,
        }
    }
}

impl From<RestoreRow> for PlanFile {
    fn from(r: RestoreRow) -> Self {
        PlanFile {
            id: r.id,
            name: r.name,
            kept_name: r.kept_name,
            generation: r.generation,
            size: r.size,
            kind: KeptFileKind::Restore(r.kind),
            detail: r.detail,
            reviewed: None,
        }
    }
}

/// One place's plan, deleting or restoring its kept files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptPlan {
    pub op: KeptOperation,
    pub id: i64,
    pub digest: String,
    pub approved: bool,
    pub finished: bool,
    /// Why it isn't finished yet, when the service could not finish it.
    pub recovery_error: Option<String>,
    pub owner: DeletionOwner,
    pub rows: Vec<PlanFile>,
}

impl KeptPlan {
    /// The id of the place it changes, which approving it names.
    pub fn owner_id(&self) -> i64 {
        match self.owner {
            DeletionOwner::LibraryFolder(id) | DeletionOwner::Named { id, .. } => id,
        }
    }

    /// How many of its files approving it changes: all but those it refused.
    fn going(&self) -> usize {
        self.rows.iter().filter(|r| r.going()).count()
    }

    /// The one line its place shows, in numbers.
    pub fn summary(&self) -> String {
        let n = self.rows.len();
        let going = self.going();
        let (does, doing, did) = match self.op {
            KeptOperation::Delete => ("Deletes", "Deleting", "Deleted"),
            KeptOperation::Restore => ("Restores", "Restoring", "Restored"),
        };
        if !self.approved {
            let total = (self.rows.iter().filter(|r| r.going()))
                .map(|r| r.size)
                .sum();
            let line = match going {
                0 => format!("{does} no kept files."),
                _ => format!("{does} {}, {}.", files(going), size(total)),
            };
            return match n - going {
                0 => line,
                1 => format!("{line} 1 is refused."),
                refused => format!("{line} {refused} are refused."),
            };
        }
        if !self.finished {
            return format!("{doing} {}.", files(going));
        }
        let done = (self.rows.iter())
            .filter(|r| r.outcome() == Some(ItemOutcome::Done))
            .count();
        match n - done {
            0 => format!("{did} {}.", files(n)),
            1 => format!("{did} {done} of {}. 1 was left kept.", files(n)),
            left => format!("{did} {done} of {}. {left} were left kept.", files(n)),
        }
    }
}

impl From<Deletion> for KeptPlan {
    fn from(d: Deletion) -> Self {
        KeptPlan {
            op: KeptOperation::Delete,
            id: d.id,
            digest: d.digest,
            approved: d.approved,
            finished: d.finished,
            recovery_error: d.recovery_error,
            owner: d.owner,
            rows: d.rows.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<Restore> for KeptPlan {
    fn from(r: Restore) -> Self {
        KeptPlan {
            op: KeptOperation::Restore,
            id: r.id,
            digest: r.digest,
            approved: r.approved,
            finished: r.finished,
            recovery_error: r.recovery_error,
            owner: DeletionOwner::Named {
                id: r.owner_id,
                name: r.owner,
            },
            rows: r.rows.into_iter().map(Into::into).collect(),
        }
    }
}

/// One place's part of a review across places: its plan, or the checked files it made none for, and why it was
/// refused, not reached or not finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacePlan {
    pub op: KeptOperation,
    pub place: KeptPlace,
    pub plan: Option<KeptPlan>,
    /// The checked files no plan covers: refused before planning or by it, each left as it is.
    pub unplanned: Vec<PlanFile>,
    /// Why it was refused: at planning, at loading, or when the job came to approve it.
    pub refused: Option<String>,
    /// Why the job ended before it reached this place.
    pub not_reached: Option<String>,
    /// Why it is approved but not finished: the service finishes it when it next starts.
    pub unfinished: Option<String>,
}

impl PlacePlan {
    pub fn planned(place: KeptPlace, plan: KeptPlan) -> Self {
        PlacePlan {
            op: plan.op,
            place,
            plan: Some(plan),
            unplanned: Vec::new(),
            refused: None,
            not_reached: None,
            unfinished: None,
        }
    }

    /// The checked `rows` of `place` no plan covers, each refused with its own reason, or with `why` when the place
    /// refused as a whole.
    pub fn unplanned(
        op: KeptOperation,
        place: KeptPlace,
        rows: &[KeptRow],
        why: Option<String>,
    ) -> Self {
        let unplanned = rows
            .iter()
            .map(|r| {
                let reason = (why.clone())
                    .or_else(|| r.restore_refusal())
                    .unwrap_or_else(|| "it wasn't planned".to_string());
                PlanFile::unplanned(op, r, reason)
            })
            .collect();
        PlacePlan {
            op,
            place,
            plan: None,
            unplanned,
            refused: Some(why.unwrap_or_else(|| match op {
                KeptOperation::Delete => "these can't be deleted, and each says why".to_string(),
                KeptOperation::Restore => "these can't go back, and each says why".to_string(),
            })),
            not_reached: None,
            unfinished: None,
        }
    }

    /// A plan of `kind` named in the URL, loaded: under its owner, or refused once its owner is unregistered, since
    /// approving names the place it changes.
    pub fn loaded(kind: PlaceKind, plan: KeptPlan, path: impl Fn(i64) -> Option<String>) -> Self {
        match owner_place(kind, &plan.owner, path) {
            Some(place) => PlacePlan::planned(place, plan),
            None => {
                let place = kind.named(
                    plan.owner_id(),
                    format!("#{}, unregistered", plan.owner_id()),
                );
                let mut part = PlacePlan::planned(place, plan);
                part.refuse(
                    "it is no longer registered, so its kept files are deleted under Settings, Unregistered."
                        .to_string(),
                );
                part
            }
        }
    }

    /// A plan of `kind` named in the URL that couldn't be loaded: named by its plan, saying why.
    pub fn unloaded(op: KeptOperation, kind: PlaceKind, id: i64, why: String) -> Self {
        let mut part = PlacePlan::unplanned(op, kind.named(id, format!("plan #{id}")), &[], None);
        part.refused = Some(format!("its plan couldn't be loaded: {why}"));
        part
    }

    /// The place refused, saying `why`: every file of it without an outcome is left kept with the reason, so it reads
    /// as not done; outcomes the Service recorded stay.
    pub fn refuse(&mut self, why: String) {
        self.leave(&format!("Its place refused: {why}"));
        self.refused = Some(why);
    }

    /// The job ended before it reached this place, saying `why`: nothing of it changed.
    fn not_reach(&mut self, why: String) {
        self.leave(&format!("Not reached: {why}"));
        self.not_reached = Some(why);
    }

    fn leave(&mut self, why: &str) {
        if let Some(plan) = &mut self.plan {
            for row in plan.rows.iter_mut().filter(|r| r.pending()) {
                row.leave(why.to_string());
            }
        }
    }

    /// Whether approving it is still to come: planned, not refused or ended, not approved, and changing something.
    fn to_approve(&self) -> Option<&KeptPlan> {
        if self.refused.is_some() || self.not_reached.is_some() {
            return None;
        }
        self.plan.as_ref().filter(|p| !p.approved && p.going() > 0)
    }

    /// Every file of it, its plan's and those no plan covers.
    fn files(&self) -> impl Iterator<Item = &PlanFile> {
        (self.plan.iter().flat_map(|p| p.rows.iter())).chain(self.unplanned.iter())
    }

    /// What became of this place's part, or what it will do: one line under the place's name, saying what a restore
    /// does for this kind of place.
    pub fn line(&self) -> String {
        if let Some(why) = &self.refused {
            return format!("Refused: {why}");
        }
        if let Some(why) = &self.not_reached {
            return format!("Not reached: {why}. Nothing of it changed.");
        }
        let mut line = self
            .plan
            .as_ref()
            .map(KeptPlan::summary)
            .unwrap_or_default();
        if self.op == KeptOperation::Restore {
            line = format!("{line} {}", self.place.restore_does());
        }
        if let Some(why) = &self.unfinished {
            line = format!("{line} Not finished: {why}");
        }
        line
    }
}

/// A file of a review across places: its place, its place's plan, and the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedFile {
    pub place: KeptPlace,
    pub plan: Option<i64>,
    pub row: PlanFile,
}

impl PlacedFile {
    /// Unique across places: plans are numbered per kind of place, and a file belongs to one plan.
    pub fn key(&self) -> String {
        match self.plan {
            Some(plan) => format!("{}-{plan}-{}", self.place.kind(), self.row.id),
            None => format!("{}-none-{}", self.place.slug(), self.row.id),
        }
    }
}

/// Deleting or restoring checked kept files of several places: one plan per place, reviewed together and approved
/// as one job, a place that refuses saying why and not stopping the others; and, for a restore, the places whose files
/// go back their own way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptPlans {
    pub op: KeptOperation,
    pub places: Vec<PlacePlan>,
    pub elsewhere: Vec<Elsewhere>,
}

impl KeptPlans {
    pub fn new(op: KeptOperation, places: Vec<PlacePlan>) -> Self {
        KeptPlans {
            op,
            places,
            elsewhere: Vec::new(),
        }
    }

    /// What approving approves: each place's plan still to approve, by the digest you reviewed.
    pub fn to_approve(&self) -> ApproveKept {
        ApproveKept {
            plans: (self.places.iter())
                .filter_map(|p| {
                    p.to_approve().map(|plan| KeptApprove {
                        operation: self.op,
                        place: p.place.place_kind().api(),
                        id: plan.owner_id(),
                        plan: plan.id,
                        digest: plan.digest.clone(),
                    })
                })
                .collect(),
        }
    }

    /// The URL's `deleting` or `restoring`, naming every plan made.
    pub fn tokens(&self) -> String {
        (self.places.iter())
            .filter_map(|p| {
                p.plan
                    .as_ref()
                    .map(|d| plan_token(p.place.place_kind(), d.id))
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    /// The review's head: "Delete 3 kept files", "Restore 3 kept files".
    pub fn title(&self) -> String {
        let n = self.rows().len() + self.elsewhere.iter().map(|e| e.rows.len()).sum::<usize>();
        let verb = verb(self.op);
        let mut c = verb.chars();
        let verb: String = c
            .next()
            .map(|f| f.to_uppercase().chain(c).collect())
            .unwrap_or_default();
        format!("{verb} {}", files(n))
    }

    /// Whether a plan was approved, here or before.
    fn approved(&self) -> bool {
        (self.places.iter()).any(|p| p.plan.as_ref().is_some_and(|d| d.approved))
    }

    /// The one line the review leads with: what it does, in how many places, and what is refused; once approved, what
    /// it did to every file, those refused or not reached counted as not done.
    pub fn summary(&self) -> String {
        let rows = self.rows();
        let (did, doing) = match self.op {
            KeptOperation::Delete => ("Deleted", "Deleting"),
            KeptOperation::Restore => ("Restored", "Restoring"),
        };
        if self.approved() {
            let done = (rows.iter())
                .filter(|r| r.row.outcome() == Some(ItemOutcome::Done))
                .count();
            let left = (rows.iter())
                .filter(|r| r.row.outcome() == Some(ItemOutcome::NotDone))
                .count();
            let pending = rows.len() - done - left;
            let mut line = if pending > 0 {
                format!("{doing}: {done} of {} done so far.", files(rows.len()))
            } else if done == rows.len() {
                format!("{did} {}.", files(rows.len()))
            } else {
                format!("{did} {done} of {}.", files(rows.len()))
            };
            match left {
                0 => {}
                1 => line.push_str(" 1 not done, and it says why."),
                n => line.push_str(&format!(" {n} not done, and each says why.")),
            }
            return line;
        }
        let going: Vec<&KeptPlan> = self
            .places
            .iter()
            .filter_map(PlacePlan::to_approve)
            .collect();
        let n: usize = going.iter().map(|p| p.going()).sum();
        let total: u64 = (going.iter())
            .flat_map(|p| p.rows.iter().filter(|r| r.going()))
            .map(|r| r.size)
            .sum();
        let does = match self.op {
            KeptOperation::Delete => Does::new("Deletes", "kept file", "kept files"),
            KeptOperation::Restore => Does::new("Restores", "kept file", "kept files"),
        };
        let what = plan_line([(does, n)], "");
        let mut line = match going.len() {
            0 => match self.op {
                KeptOperation::Delete => "Deletes nothing here.".to_string(),
                KeptOperation::Restore => "Restores nothing here.".to_string(),
            },
            1 => format!(
                "{what}, {}, in 1 place. One plan, for its place.",
                size(total)
            ),
            places => format!(
                "{what}, {}, in {places} places. One plan for each place, approved together.",
                size(total)
            ),
        };
        let refused = rows.iter().filter(|r| !r.row.going()).count();
        match refused {
            0 => {}
            1 => line.push_str(" 1 is refused, and it says why."),
            r => line.push_str(&format!(" {r} are refused, and each says why.")),
        }
        let elsewhere: usize = self.elsewhere.iter().map(|e| e.rows.len()).sum();
        match elsewhere {
            0 => {}
            1 => line.push_str(" 1 goes back its own way, below."),
            e => line.push_str(&format!(" {e} go back their own way, below.")),
        }
        line
    }

    /// The approve button's label, counting the plans and the files: "Approve 2 plans and delete 3 kept files".
    pub fn approve_label(&self) -> String {
        let going: Vec<&KeptPlan> = self
            .places
            .iter()
            .filter_map(PlacePlan::to_approve)
            .collect();
        let n: usize = going.iter().map(|p| p.going()).sum();
        let verb = verb(self.op);
        match going.len() {
            1 => format!("Approve the plan and {verb} {}", files(n)),
            plans => format!("Approve {plans} plans and {verb} {}", files(n)),
        }
    }

    /// What blocks approving: nothing left to approve before anything was approved.
    pub fn blockers(&self) -> Vec<PlanBlocker> {
        if self.approved() || !self.to_approve().plans.is_empty() || !self.elsewhere.is_empty() {
            return Vec::new();
        }
        vec![PlanBlocker {
            what: format!("Nothing to {} here", verb(self.op)),
            item: None,
            why: "every file is refused or goes back its own way, and each says why".to_string(),
            fix: "Go back to the kept files and check others.".to_string(),
            link: None,
        }]
    }

    /// Every file, grouped by place in the order the places come: each plan's files, then those no plan covers.
    pub fn rows(&self) -> Vec<PlacedFile> {
        (self.places.iter())
            .flat_map(|p| {
                let plan = p.plan.as_ref().map(|d| d.id);
                p.files().map(move |row| PlacedFile {
                    place: p.place.clone(),
                    plan,
                    row: row.clone(),
                })
            })
            .collect()
    }

    /// What the job approving these plans reports, and whether it has `ended`: each file's outcome under its place, a
    /// place refused or not reached with why, and, once it has ended, every file still without an outcome left kept,
    /// saying why, except in a place the service finishes when it next starts.
    pub fn reported(&mut self, report: &KeptApproval, ended: bool) {
        for at in &report.places {
            let kind = PlaceKind::of_api(at.place);
            let Some(part) = self.places.iter_mut().find(|p| {
                p.place.place_kind() == kind && p.plan.as_ref().is_some_and(|d| d.id == at.plan)
            }) else {
                continue;
            };
            if let Some(plan) = &mut part.plan {
                for outcome in &at.outcomes {
                    if let Some(row) = plan.rows.iter_mut().find(|r| r.id == outcome.id) {
                        if outcome.done {
                            row.finish(outcome.detail.clone());
                        } else {
                            row.leave(
                                outcome
                                    .detail
                                    .clone()
                                    .unwrap_or_else(|| "It was left kept.".to_string()),
                            );
                        }
                    }
                }
            }
            let why = at.why.clone();
            match at.state {
                KeptPlaceState::Refused => {
                    part.refuse(why.unwrap_or_else(|| "it gave no reason".to_string()))
                }
                KeptPlaceState::NotReached => {
                    part.not_reach(why.unwrap_or_else(|| {
                        "the job ended before it reached this place".to_string()
                    }))
                }
                KeptPlaceState::Unfinished => {
                    part.unfinished = Some(why.unwrap_or_else(|| {
                        "the service finishes it when it next starts".to_string()
                    }))
                }
                KeptPlaceState::Finished => part.leave("The job recorded nothing for it."),
                KeptPlaceState::Waiting | KeptPlaceState::Running => {}
            }
        }
        if ended {
            for part in self.places.iter_mut().filter(|p| p.unfinished.is_none()) {
                part.leave("The job ended before it got to this file.");
            }
        }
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

    use stage_select_api::kept::{KeptApprovalPlace, KeptFileOutcome};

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
        let discarded = KeptRow::ingest("My Drop", 6, ingest_file(4, Some(6)));
        let found = KeptRow::ingest("My Drop", 6, ingest_file(5, None));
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
                Some(("Addition #8".into(), "/ingest?tab=additions&row=8".into())),
                Some((
                    "Plan #6".into(),
                    "/ingest?folder=My%20Drop&view=plan&plan=6".into()
                )),
                None,
            ]
        );
        assert_eq!(discarded.reason, "you discarded it");
    }

    #[test]
    fn kept_files_of_every_folder_are_keyed_apart_and_link_to_their_folders() {
        let rows = newest_first(vec![
            KeptRow::library(3, "roms/Atari", library_file(1)),
            KeptRow::source("Atari 2600", source_file(1, None, None)),
            KeptRow::ingest("My Drop", 6, ingest_file(1, None)),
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
                    "/systems/Atari%202600".into()
                ),
                (
                    "additions-set-1".into(),
                    "No-Intro/Atari - 2600".into(),
                    "/ingest?tab=additions&system=No-Intro%2FAtari%20-%202600".into()
                ),
                (
                    "library-folder-1".into(),
                    "roms/Atari".into(),
                    "/libraries/3".into()
                ),
                (
                    "ingest-folder-1".into(),
                    "My Drop".into(),
                    "/ingest?folder=My%20Drop".into()
                ),
            ]
        );
    }

    #[test]
    fn the_view_leads_with_how_many_kept_files_and_their_total_size() {
        let one = KeptRow::source("A", source_file(1, None, None));
        let big = KeptRow::ingest("B", 6, ingest_file(2, None));
        assert_eq!(summary(&[]), "No kept files");
        assert_eq!(summary(std::slice::from_ref(&one)), "1 kept file, 4 bytes");
        assert_eq!(summary(&[one, big]), "2 kept files, 2.0 MB");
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
        assert_eq!(
            KeptPlan::from(planned.clone()).summary(),
            "Deletes 2 kept files, 8 bytes."
        );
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
            KeptPlan::from(done.clone()).summary(),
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
        assert_eq!(KeptPlan::from(every).summary(), "Deleted 2 kept files.");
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
        assert_eq!(
            KeptPlan::from(shown.clone()).summary(),
            "Deletes 1 kept file, 1.5 KB."
        );
        assert_eq!(
            shown.recovery_error.as_deref(),
            Some("its folder is missing")
        );
        assert_eq!(
            shown.rows[0].kept_path(),
            ".stage-select/retained/2/Pong (USA).zip"
        );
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
    fn a_restore_says_what_it_will_put_back_then_what_it_did_a_file_left_kept_first() {
        let planned = Restore::from(source_restore(false, vec![]));
        assert_eq!(
            KeptPlan::from(planned.clone()).summary(),
            "Restores 2 kept files, 8 bytes."
        );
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
            KeptPlan::from(Restore::from(source_restore(true, vec![]))).summary(),
            "Restoring 2 kept files."
        );

        let taken = "Combat.a26 is taken in the source set, so its kept file can't go back there";
        let done = Restore::from(source_restore(
            true,
            vec![restored(1, true, None), restored(2, false, Some(taken))],
        ));
        assert_eq!(
            KeptPlan::from(done.clone()).summary(),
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
        assert_eq!(KeptPlan::from(every).summary(), "Restored 2 kept files.");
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
            KeptPlan::from(shown.clone()).summary(),
            "Restores 1 kept file, 4 bytes. 1 is refused."
        );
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
        let every = KeptPlan::from(Restore::from(every));
        assert_eq!(every.summary(), "Restores no kept files. 2 are refused.");
        let plans = KeptPlans::new(
            KeptOperation::Restore,
            vec![PlacePlan::planned(atari(), every)],
        );
        assert!(
            plans.to_approve().plans.is_empty(),
            "nothing of it to approve"
        );
        assert!(
            plans
                .blockers()
                .iter()
                .any(|b| b.what == "Nothing to restore here"),
            "{:?}",
            plans.blockers()
        );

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
            KeptPlan::from(done.clone()).summary(),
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
    fn an_approved_deletion_still_under_way_says_so() {
        let deletion = Deletion::from(source_deletion(true, vec![]));
        assert_eq!(
            KeptPlan::from(deletion.clone()).summary(),
            "Deleting 2 kept files."
        );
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
            owner: 4,
            may_change: true,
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

    fn additions() -> KeptPlace {
        KeptPlace::AdditionsSet("No-Intro/Atari 2600".into())
    }

    /// `every_place()`'s rows, each with its place's id: the source set 4, the library folder 3, the ingest folder 6
    /// and the additions set 8.
    fn owned() -> Vec<KeptRow> {
        every_place()
            .into_iter()
            .map(|row| {
                let owner = match row.place.place_kind() {
                    PlaceKind::SourceSet => 4,
                    PlaceKind::LibraryFolder => 3,
                    PlaceKind::IngestFolder => 6,
                    PlaceKind::AdditionsSet => 8,
                };
                KeptRow { owner, ..row }
            })
            .collect()
    }

    #[test]
    fn restore_is_refused_in_the_bar_only_when_none_of_the_checked_files_can_go_back() {
        let rows = owned();
        assert_eq!(
            restore_refusal(&rows),
            None,
            "every place's file can go back somehow"
        );
        let locked = KeptRow {
            may_change: false,
            ..rows[0].clone()
        };
        let built = kept(
            additions(),
            9,
            1,
            "2026-11-02T00:00:00Z",
            Some(SetAsideBy::Build(30)),
        );
        let may_not = "Stage Select may not change the source set Atari 2600, so nothing goes back into it. Allow \
                       it in the system's settings first.";
        let by_build = "A build kept it, not a retired addition, so no addition brings it back.";
        assert_eq!(locked.restore_refusal().as_deref(), Some(may_not));
        assert_eq!(built.restore_refusal().as_deref(), Some(by_build));
        assert_eq!(
            rows[4].restore_refusal(),
            None,
            "a retired addition's file comes back with it"
        );
        assert_eq!(
            restore_refusal(&[locked.clone(), locked.clone()]).as_deref(),
            Some(may_not),
            "each reason once"
        );
        assert_eq!(
            restore_refusal(&[locked.clone(), built.clone()]),
            Some(format!("None of these can go back. {may_not} {by_build}"))
        );
        assert_eq!(
            restore_refusal(&[locked, rows[3].clone()]),
            None,
            "one that can go back lets you review the rest, each saying why"
        );
    }

    #[test]
    fn a_restore_says_what_it_does_for_each_kind_of_place() {
        assert_eq!(
            atari().restore_does(),
            "Each goes back in place of what the repair wrote, only while that name is free. The source set is \
             then stale until your next audit reads what came back."
        );
        assert_eq!(
            drop_folder().restore_does(),
            "Each goes back into the ingest folder, only while that name is free, and your next scan assesses it \
             again."
        );
        assert_eq!(
            play().restore_does(),
            "Each goes back into the library folder through its cleanup, which a build carries out."
        );
        assert_eq!(
            additions().restore_does(),
            "Each comes back by restoring its addition, which puts its file back into your builds."
        );
        assert!(atari().restored_here() && drop_folder().restored_here());
        assert!(!play().restored_here() && !additions().restored_here());

        let restore = KeptPlan::from(Restore::from(source_restore(false, vec![])));
        let line = PlacePlan::planned(atari(), restore).line();
        assert_eq!(
            line,
            format!("Restores 2 kept files, 8 bytes. {}", atari().restore_does()),
            "its place's line says it before approval"
        );
        let deletion = KeptPlan::from(Deletion::from(source_deletion(false, vec![])));
        assert_eq!(
            PlacePlan::planned(atari(), deletion).line(),
            "Deletes 2 kept files, 8 bytes."
        );
    }

    #[test]
    fn checked_files_split_into_one_pick_per_place_and_those_that_go_back_their_own_way() {
        let rows = owned();
        let deleting = split(KeptOperation::Delete, &rows);
        let picks: Vec<(String, Place, i64, Vec<i64>)> = (deleting.picks.iter())
            .map(|p| (p.place.slug(), p.pick.place, p.pick.id, p.pick.ids.clone()))
            .collect();
        assert_eq!(
            picks,
            [
                (
                    "source-set:Atari 2600".into(),
                    Place::SourceSet,
                    4,
                    vec![1, 3]
                ),
                ("library-folder:3".into(), Place::LibraryFolder, 3, vec![2]),
                (
                    "ingest-folder:My Drop".into(),
                    Place::IngestFolder,
                    6,
                    vec![4]
                ),
                (
                    "additions-set:No-Intro/Atari 2600".into(),
                    Place::AdditionsSet,
                    8,
                    vec![5]
                ),
            ]
        );
        assert!(deleting.elsewhere.is_empty() && deleting.refused.is_empty());
        assert!(
            deleting
                .picks
                .iter()
                .all(|p| p.pick.operation == KeptOperation::Delete && !p.pick.all)
        );
        assert_eq!(deleting.request().picks.len(), 4);

        let mut checked = rows.clone();
        checked[2].may_change = false;
        let restoring = split(KeptOperation::Restore, &checked);
        let picks: Vec<(String, Vec<i64>)> = (restoring.picks.iter())
            .map(|p| (p.place.slug(), p.pick.ids.clone()))
            .collect();
        assert_eq!(
            picks,
            [
                ("source-set:Atari 2600".into(), vec![1]),
                ("ingest-folder:My Drop".into(), vec![4]),
            ],
            "only a source set's and an ingest folder's go through planning, and a file that can't go back doesn't"
        );
        assert!(
            restoring
                .picks
                .iter()
                .all(|p| p.pick.operation == KeptOperation::Restore)
        );
        let elsewhere: Vec<(String, Vec<i64>)> = (restoring.elsewhere.iter())
            .map(|e| (e.place.slug(), e.rows.iter().map(|r| r.id).collect()))
            .collect();
        assert_eq!(
            elsewhere,
            [
                ("library-folder:3".into(), vec![2]),
                ("additions-set:No-Intro/Atari 2600".into(), vec![5]),
            ]
        );
        assert_eq!(
            restoring.elsewhere[0].cleanup(),
            Some((
                3,
                PlanCleanup {
                    restore: vec![2],
                    ..PlanCleanup::default()
                }
            ))
        );
        assert_eq!(restoring.elsewhere[1].cleanup(), None);
        assert_eq!(restoring.elsewhere[1].additions(), [8]);
        assert!(
            restoring.elsewhere[0].line().ends_with(
                "Not approved here: Plan the cleanup that puts them back, then review and approve it with the \
                 folder's plan."
            ),
            "{}",
            restoring.elsewhere[0].line()
        );
        type Files = Vec<(i64, Option<ItemOutcome>)>;
        let refused: Vec<(String, Files)> = (restoring.refused.iter())
            .map(|p| {
                let files = p.unplanned.iter().map(|f| (f.id, f.outcome())).collect();
                (p.place.slug(), files)
            })
            .collect();
        assert_eq!(
            refused,
            [(
                "source-set:Atari 2600".into(),
                vec![(3, Some(ItemOutcome::NotDone))]
            )],
            "a file refused before planning has its outcome already"
        );
        assert!(
            (restoring.refused[0].unplanned[0].detail.as_deref())
                .is_some_and(|why| why.starts_with("Stage Select may not change")),
        );
        assert!(split(KeptOperation::Restore, &[]).is_empty());
    }

    #[test]
    fn the_files_no_plan_covers_go_in_the_url_and_come_back_from_it() {
        let rows = owned();
        let locked = KeptRow {
            may_change: false,
            ..rows[0].clone()
        };
        let checked = vec![
            locked.clone(),
            rows[1].clone(),
            rows[3].clone(),
            rows[4].clone(),
        ];
        let split = split(KeptOperation::Restore, &checked);
        // The library folder's and the additions set's go back their own way; the locked source set's is refused;
        // the ingest folder's is planned, and planning refused it.
        let mut unplanned = split.refused.clone();
        unplanned.push(PlacePlan::unplanned(
            KeptOperation::Restore,
            split.picks[0].place.clone(),
            &split.picks[0].rows,
            Some("the folder is unreadable".into()),
        ));
        let files = files_token(&unplanned, &split.elsewhere);
        assert_eq!(
            files,
            "source-set-1,ingest-folder-4,library-folder-2,additions-set-5"
        );

        // Coming back: the files still kept, in the list's order, rebuild what the URL's plans don't name.
        let mut listed = rows.clone();
        listed[0] = locked;
        let back = named_files(&files, &listed);
        assert_eq!(back.iter().map(|r| r.id).collect::<Vec<_>>(), [1, 2, 4, 5]);
        let (refused, elsewhere) = unnamed(KeptOperation::Restore, &back);
        type Reasons = Vec<(i64, Option<String>)>;
        let refused: Vec<(String, Reasons)> = (refused.iter())
            .map(|p| {
                let files = p
                    .unplanned
                    .iter()
                    .map(|f| (f.id, f.detail.clone()))
                    .collect();
                (p.place.slug(), files)
            })
            .collect();
        assert_eq!(
            refused,
            [
                (
                    "source-set:Atari 2600".to_string(),
                    vec![(
                        1,
                        Some(
                            "Stage Select may not change the source set Atari 2600, so nothing goes back \
                             into it. Allow it in the system's settings first."
                                .into()
                        )
                    )]
                ),
                (
                    "ingest-folder:My Drop".to_string(),
                    vec![(
                        4,
                        Some("no plan was made for these: check them again to plan them".into())
                    )]
                ),
            ]
        );
        let elsewhere: Vec<(String, Vec<i64>)> = (elsewhere.iter())
            .map(|e| (e.place.slug(), e.rows.iter().map(|r| r.id).collect()))
            .collect();
        assert_eq!(
            elsewhere,
            [
                ("library-folder:3".to_string(), vec![2]),
                ("additions-set:No-Intro/Atari 2600".to_string(), vec![5]),
            ]
        );

        // A file restored since, through its folder's cleanup, is no longer kept: nothing to hand off for it.
        let (_, elsewhere) = unnamed(
            KeptOperation::Restore,
            &named_files(&files, &[listed[0].clone(), listed[3].clone()]),
        );
        assert!(elsewhere.is_empty());
        assert_eq!(files_token(&[], &[]), "");
    }

    #[test]
    fn a_kept_files_jobs_report_rebuilds_its_review() {
        let mut ingest = at(Place::IngestFolder, 31, KeptPlaceState::Finished, None, &[]);
        ingest.operation = KeptOperation::Restore;
        let mut source = at(Place::SourceSet, 30, KeptPlaceState::Running, None, &[]);
        source.operation = KeptOperation::Restore;
        assert_eq!(
            reviewed(&report(vec![source, ingest])),
            Some((
                KeptOperation::Restore,
                "source-set-30,ingest-folder-31".to_string()
            ))
        );
        assert_eq!(reviewed(&report(Vec::new())), None);
        assert_eq!(approval_href(40), "/activity/kept?approval=40");
    }

    #[test]
    fn deleting_every_file_of_a_place_is_one_pick_of_all_its_files() {
        let rows = owned();
        let every = deleting_every(&atari(), &rows).expect("the source set keeps files");
        assert_eq!(
            every.pick,
            KeptPick {
                operation: KeptOperation::Delete,
                place: Place::SourceSet,
                id: 4,
                ids: Vec::new(),
                all: true,
            }
        );
        assert_eq!(every.rows.len(), 2);
        assert_eq!(
            deleting_every(&KeptPlace::SourceSet("Other".into()), &rows),
            None
        );
    }

    fn planning(planned: Vec<(Place, Option<i64>, Option<&str>)>) -> KeptPlanning {
        KeptPlanning {
            id: 1,
            done: planned.len() as u64,
            total: planned.len() as u64,
            planned: planned
                .into_iter()
                .map(|(place, plan, error)| stage_select_api::kept::KeptPlanned {
                    operation: KeptOperation::Delete,
                    place,
                    id: 4,
                    plan,
                    error: error.map(Into::into),
                })
                .collect(),
            ended: true,
            cancelled: false,
        }
    }

    #[test]
    fn what_planning_made_goes_in_the_url_and_a_place_it_refused_keeps_its_files_with_why() {
        let deleting = split(KeptOperation::Delete, &owned()[..4]);
        let (tokens, refused) = made(
            KeptOperation::Delete,
            &deleting.picks,
            &planning(vec![
                (Place::SourceSet, Some(5), None),
                (Place::LibraryFolder, Some(9), None),
                (
                    Place::IngestFolder,
                    None,
                    Some("the folder is busy with a job"),
                ),
            ]),
        );
        assert_eq!(tokens, "source-set-5,library-folder-9");
        assert_eq!(
            parse_plans("source-set-5,library-folder-9,none,ingest-folder-x"),
            [(PlaceKind::SourceSet, 5), (PlaceKind::LibraryFolder, 9)]
        );
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].line(), "Refused: the folder is busy with a job");
        let files: Vec<(i64, Option<ItemOutcome>, Option<String>)> = (refused[0].unplanned.iter())
            .map(|f| (f.id, f.outcome(), f.detail.clone()))
            .collect();
        assert_eq!(
            files,
            [(
                4,
                Some(ItemOutcome::NotDone),
                Some("the folder is busy with a job".into())
            )]
        );
        let (tokens, unreached) = made(
            KeptOperation::Delete,
            &deleting.picks,
            &planning(vec![(Place::SourceSet, Some(5), None)]),
        );
        assert_eq!(tokens, "source-set-5");
        let unreached: Vec<(String, String)> = (unreached.iter())
            .map(|p| (p.place.slug(), p.line()))
            .collect();
        let stopped = "Refused: planning stopped before it reached this place".to_string();
        assert_eq!(
            unreached,
            [
                ("library-folder:3".into(), stopped.clone()),
                ("ingest-folder:My Drop".into(), stopped),
            ],
            "a pick planning never reached keeps its files, saying why"
        );
    }

    fn plan_of(op: KeptOperation, id: i64, owner: i64, files: &[(i64, u64)]) -> KeptPlan {
        KeptPlan {
            op,
            id,
            digest: format!("d{id}"),
            approved: false,
            finished: false,
            recovery_error: None,
            owner: DeletionOwner::Named {
                id: owner,
                name: Some("Atari 2600".into()),
            },
            rows: files
                .iter()
                .map(|(file, size)| PlanFile {
                    id: *file,
                    name: format!("file-{file}"),
                    kept_name: format!("file-{file}.kept"),
                    generation: 1,
                    size: *size,
                    kind: match op {
                        KeptOperation::Delete => KeptFileKind::Deletion(KeptDeletionKind::Delete),
                        KeptOperation::Restore => KeptFileKind::Restore(KeptRestoreKind::Restore),
                    },
                    detail: None,
                    reviewed: None,
                })
                .collect(),
        }
    }

    /// A source set's two files, a library folder's one and an ingest folder's one, each place's plan not yet approved.
    fn three_places(op: KeptOperation) -> KeptPlans {
        KeptPlans::new(
            op,
            vec![
                PlacePlan::planned(atari(), plan_of(op, 5, 4, &[(1, 1_000), (3, 500)])),
                PlacePlan::planned(play(), plan_of(op, 9, 3, &[(2, 2_000)])),
                PlacePlan::planned(drop_folder(), plan_of(op, 2, 6, &[(4, 4)])),
            ],
        )
    }

    #[test]
    fn plans_of_three_places_are_reviewed_together_and_approved_as_one_request() {
        let mut plans = three_places(KeptOperation::Delete);
        plans.places.push(PlacePlan::unplanned(
            KeptOperation::Delete,
            additions(),
            &owned()[4..],
            Some("its folder is missing".into()),
        ));
        assert_eq!(plans.title(), "Delete 5 kept files");
        assert_eq!(
            plans.summary(),
            "Deletes 4 kept files, 3.5 KB, in 3 places. One plan for each place, approved together. 1 is refused, \
             and it says why."
        );
        assert_eq!(
            plans.approve_label(),
            "Approve 3 plans and delete 4 kept files"
        );
        assert_eq!(
            plans.tokens(),
            "source-set-5,library-folder-9,ingest-folder-2"
        );
        let request: Vec<(Place, i64, i64, String)> = (plans.to_approve().plans.into_iter())
            .map(|p| (p.place, p.id, p.plan, p.digest))
            .collect();
        assert_eq!(
            request,
            [
                (Place::SourceSet, 4, 5, "d5".into()),
                (Place::LibraryFolder, 3, 9, "d9".into()),
                (Place::IngestFolder, 6, 2, "d2".into()),
            ],
            "every place's plan in one approval, each by its own id and digest"
        );
        let rows: Vec<String> = plans.rows().iter().map(PlacedFile::key).collect();
        assert_eq!(
            rows,
            [
                "source-set-5-1",
                "source-set-5-3",
                "library-folder-9-2",
                "ingest-folder-2-4",
                "additions-set:No-Intro/Atari 2600-none-5",
            ]
        );
        assert!(plans.blockers().is_empty());

        let mut restoring = three_places(KeptOperation::Restore);
        restoring.places.remove(1);
        restoring.elsewhere = split(KeptOperation::Restore, &owned()).elsewhere;
        assert_eq!(restoring.title(), "Restore 5 kept files");
        assert_eq!(
            restoring.summary(),
            "Restores 3 kept files, 1.5 KB, in 2 places. One plan for each place, approved together. 2 go back \
             their own way, below."
        );
        assert_eq!(
            restoring.approve_label(),
            "Approve 2 plans and restore 3 kept files"
        );
        assert!(
            restoring
                .to_approve()
                .plans
                .iter()
                .all(|p| p.operation == KeptOperation::Restore)
        );
    }

    fn report(places: Vec<KeptApprovalPlace>) -> KeptApproval {
        KeptApproval { job: 40, places }
    }

    fn at(
        place: Place,
        plan: i64,
        state: KeptPlaceState,
        why: Option<&str>,
        outcomes: &[(i64, bool, Option<&str>)],
    ) -> KeptApprovalPlace {
        KeptApprovalPlace {
            operation: KeptOperation::Delete,
            place,
            id: 1,
            plan,
            state,
            why: why.map(Into::into),
            outcomes: outcomes
                .iter()
                .map(|(id, done, detail)| KeptFileOutcome {
                    id: *id,
                    kept_name: format!("file-{id}.kept"),
                    generation: 1,
                    done: *done,
                    detail: detail.map(Into::into),
                })
                .collect(),
        }
    }

    fn outcomes(plans: &KeptPlans) -> Vec<(String, Option<ItemOutcome>, Option<String>)> {
        (plans.rows().into_iter())
            .map(|r| (r.key(), r.row.outcome(), r.row.detail))
            .collect()
    }

    fn approve_all(plans: &mut KeptPlans) {
        for p in &mut plans.places {
            if let Some(plan) = &mut p.plan {
                plan.approved = true;
            }
        }
    }

    #[test]
    fn the_jobs_report_gives_each_file_its_outcome_under_its_place() {
        let mut plans = three_places(KeptOperation::Delete);
        approve_all(&mut plans);
        let running = report(vec![
            at(
                Place::SourceSet,
                5,
                KeptPlaceState::Finished,
                None,
                &[
                    (1, true, None),
                    (3, false, Some("it changed since you planned this")),
                ],
            ),
            at(
                Place::LibraryFolder,
                9,
                KeptPlaceState::Refused,
                Some("a build of the folder is running"),
                &[],
            ),
            at(Place::IngestFolder, 2, KeptPlaceState::Running, None, &[]),
        ]);
        plans.reported(&running, false);
        assert_eq!(
            outcomes(&plans),
            [
                ("source-set-5-1".into(), Some(ItemOutcome::Done), None),
                (
                    "source-set-5-3".into(),
                    Some(ItemOutcome::NotDone),
                    Some("it changed since you planned this".into())
                ),
                (
                    "library-folder-9-2".into(),
                    Some(ItemOutcome::NotDone),
                    Some("Its place refused: a build of the folder is running".into())
                ),
                ("ingest-folder-2-4".into(), None, None),
            ],
            "a refused place leaves its files kept, saying why, and the others go on"
        );
        assert_eq!(
            plans.summary(),
            "Deleting: 1 of 4 kept files done so far. 2 not done, and each says why."
        );
        assert_eq!(
            plans.places[1].line(),
            "Refused: a build of the folder is running"
        );
        assert!(
            plans.to_approve().plans.is_empty(),
            "nothing is approved twice"
        );

        let mut plans = three_places(KeptOperation::Delete);
        approve_all(&mut plans);
        let ended = report(vec![
            at(
                Place::SourceSet,
                5,
                KeptPlaceState::Finished,
                None,
                &[(1, true, None), (3, true, None)],
            ),
            at(
                Place::LibraryFolder,
                9,
                KeptPlaceState::Unfinished,
                Some("its folder can't be read"),
                &[],
            ),
            at(
                Place::IngestFolder,
                2,
                KeptPlaceState::Finished,
                None,
                &[(4, true, None)],
            ),
        ]);
        plans.reported(&ended, true);
        assert_eq!(
            outcomes(&plans)[2],
            ("library-folder-9-2".into(), None, None),
            "the service finishes an unfinished place when it next starts"
        );
        assert!(
            plans.places[1]
                .line()
                .ends_with("Not finished: its folder can't be read")
        );
        assert_eq!(plans.summary(), "Deleting: 3 of 4 kept files done so far.");
    }

    #[test]
    fn a_cancelled_job_leaves_every_file_it_hadnt_reached_kept_and_counts_them() {
        let cancelled = "you cancelled the job before it got to this file";
        let mut plans = three_places(KeptOperation::Restore);
        approve_all(&mut plans);
        plans.reported(
            &report(vec![
                at(
                    Place::SourceSet,
                    5,
                    KeptPlaceState::Finished,
                    None,
                    &[(1, true, None), (3, false, Some(cancelled))],
                ),
                at(
                    Place::LibraryFolder,
                    9,
                    KeptPlaceState::NotReached,
                    Some("you cancelled the job"),
                    &[],
                ),
                at(Place::IngestFolder, 2, KeptPlaceState::Waiting, None, &[]),
            ]),
            true,
        );
        assert_eq!(
            outcomes(&plans),
            [
                ("source-set-5-1".into(), Some(ItemOutcome::Done), None),
                (
                    "source-set-5-3".into(),
                    Some(ItemOutcome::NotDone),
                    Some(cancelled.into())
                ),
                (
                    "library-folder-9-2".into(),
                    Some(ItemOutcome::NotDone),
                    Some("Not reached: you cancelled the job".into())
                ),
                (
                    "ingest-folder-2-4".into(),
                    Some(ItemOutcome::NotDone),
                    Some("The job ended before it got to this file.".into())
                ),
            ]
        );
        assert_eq!(
            plans.places[1].line(),
            "Not reached: you cancelled the job. Nothing of it changed."
        );
        assert_eq!(
            plans.summary(),
            "Restored 1 of 4 kept files. 3 not done, and each says why."
        );
    }

    #[test]
    fn a_file_refused_at_planning_keeps_its_reason_once_the_job_ends() {
        let taken = "Combat.a26 is taken in the source set, so its kept file can't go back there";
        let mut plan = plan_of(KeptOperation::Restore, 5, 4, &[(1, 10), (3, 20)]);
        plan.rows[1].kind = KeptFileKind::Restore(KeptRestoreKind::Refused);
        plan.rows[1].detail = Some(taken.into());
        let mut plans = KeptPlans::new(
            KeptOperation::Restore,
            vec![PlacePlan::planned(atari(), plan)],
        );
        assert_eq!(
            plans.summary(),
            "Restores 1 kept file, 10 bytes, in 1 place. One plan, for its place. 1 is refused, and it says why."
        );
        approve_all(&mut plans);
        plans.reported(
            &report(vec![at(
                Place::SourceSet,
                5,
                KeptPlaceState::Finished,
                None,
                &[(1, true, None)],
            )]),
            true,
        );
        assert_eq!(
            outcomes(&plans)[1],
            (
                "source-set-5-3".into(),
                Some(ItemOutcome::NotDone),
                Some(taken.into())
            )
        );
        assert_eq!(
            plans.summary(),
            "Restored 1 of 2 kept files. 1 not done, and it says why."
        );
    }

    #[test]
    fn a_plan_under_review_finds_its_place_by_its_owner_or_is_refused_here() {
        let plan = plan_of(KeptOperation::Delete, 5, 4, &[(1, 1)]);
        assert_eq!(
            PlacePlan::loaded(PlaceKind::SourceSet, plan.clone(), |_| None),
            PlacePlan::planned(atari(), plan.clone())
        );
        let mut library = plan_of(KeptOperation::Delete, 9, 3, &[(2, 1)]);
        library.owner = DeletionOwner::LibraryFolder(3);
        assert_eq!(
            PlacePlan::loaded(PlaceKind::LibraryFolder, library.clone(), |id| (id == 3)
                .then(|| "play/atari".to_string()))
            .place,
            play()
        );
        assert_eq!(
            PlacePlan::loaded(PlaceKind::LibraryFolder, library, |_| None)
                .place
                .name(),
            "#3"
        );
        let mut forgotten = plan;
        forgotten.owner = DeletionOwner::Named { id: 4, name: None };
        let part = PlacePlan::loaded(PlaceKind::SourceSet, forgotten, |_| None);
        assert_eq!(part.place.label(), "source set #4, unregistered");
        let plans = KeptPlans::new(KeptOperation::Delete, vec![part]);
        assert!(
            plans.to_approve().plans.is_empty(),
            "never approved from here"
        );
        assert_eq!(plans.rows()[0].row.outcome(), Some(ItemOutcome::NotDone));

        let unloaded = PlacePlan::unloaded(
            KeptOperation::Restore,
            PlaceKind::IngestFolder,
            7,
            "not found".into(),
        );
        assert_eq!(
            unloaded.line(),
            "Refused: its plan couldn't be loaded: not found"
        );
        assert_eq!(unloaded.place.name(), "plan #7");
        assert_eq!(
            PlaceKind::SourceSet
                .plan_path(KeptOperation::Restore, 6)
                .as_deref(),
            Some("/source-kept-restores/6")
        );
        assert_eq!(
            PlaceKind::IngestFolder
                .plan_path(KeptOperation::Restore, 6)
                .as_deref(),
            Some("/ingest-kept-restores/6")
        );
        assert_eq!(
            PlaceKind::LibraryFolder.plan_path(KeptOperation::Restore, 6),
            None
        );
        assert_eq!(
            PlaceKind::AdditionsSet
                .plan_path(KeptOperation::Delete, 9)
                .as_deref(),
            Some("/additions-kept-deletions/9")
        );
    }

    #[test]
    fn an_old_link_to_a_places_review_opens_it_in_activity() {
        assert_eq!(
            play().deletion_href(12),
            "/activity/kept?place=library-folder%3A3&deleting=library-folder-12"
        );
        assert_eq!(
            atari().restore_href(6),
            "/activity/kept?place=source-set%3AAtari%202600&restoring=source-set-6"
        );
        assert_eq!(
            drop_folder().restore_href(2),
            "/activity/kept?place=ingest-folder%3AMy%20Drop&restoring=ingest-folder-2"
        );
        assert_eq!(review_key(KeptOperation::Delete), "deleting");
        assert_eq!(review_key(KeptOperation::Restore), "restoring");
    }
}
