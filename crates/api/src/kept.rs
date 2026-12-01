//! Deleting and restoring kept files of several places from one request (#465): one plan per place, made in the
//! background, and one Job that approves and carries out every place's plan, each with its own approval and locks.

use serde::{Deserialize, Serialize};

/// The kind of folder whose kept files a plan covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptPlace {
    LibraryFolder,
    SourceSet,
    IngestFolder,
    AdditionsSet,
}

impl KeptPlace {
    pub fn as_str(self) -> &'static str {
        match self {
            KeptPlace::LibraryFolder => "library_folder",
            KeptPlace::SourceSet => "source_set",
            KeptPlace::IngestFolder => "ingest_folder",
            KeptPlace::AdditionsSet => "additions_set",
        }
    }

    pub fn parse(s: &str) -> Option<KeptPlace> {
        [
            KeptPlace::LibraryFolder,
            KeptPlace::SourceSet,
            KeptPlace::IngestFolder,
            KeptPlace::AdditionsSet,
        ]
        .into_iter()
        .find(|p| p.as_str() == s)
    }

    /// Whether its kept files can be restored: a Source Set's and an Ingest Folder's can.
    pub fn restores(self) -> bool {
        matches!(self, KeptPlace::SourceSet | KeptPlace::IngestFolder)
    }
}

/// What a plan does with the kept files it picks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptOperation {
    Delete,
    Restore,
}

impl KeptOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            KeptOperation::Delete => "delete",
            KeptOperation::Restore => "restore",
        }
    }

    pub fn parse(s: &str) -> Option<KeptOperation> {
        [KeptOperation::Delete, KeptOperation::Restore]
            .into_iter()
            .find(|o| o.as_str() == s)
    }
}

/// One place's kept files to plan deleting or restoring: `place` and its `id` (a Library Folder's, Source Set's,
/// Ingest Folder's or Additions Set's), and the kept files by id. `all` picks every kept file a deletion can delete;
/// a restore names each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptPick {
    pub operation: KeptOperation,
    pub place: KeptPlace,
    pub id: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
}

/// The request to plan deleting or restoring kept files of several places: one plan is made for each pick.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanKept {
    pub picks: Vec<KeptPick>,
}

/// One pick's plan: its id once made, under that place's own plans (`/kept-deletions/{plan}`,
/// `/source-kept-deletions/{plan}`, `/source-kept-restores/{plan}`, …), or why none was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptPlanned {
    pub operation: KeptOperation,
    pub place: KeptPlace,
    pub id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Plans of kept files being made in the background: `done` of `total` picks are planned so far, each pick's plan or
/// error in `planned` in the order asked. It has `ended` once every pick is planned, or once you cancelled it, when the
/// picks it hadn't reached have no plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptPlanning {
    pub id: u64,
    pub done: u64,
    pub total: u64,
    pub planned: Vec<KeptPlanned>,
    pub ended: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
}

/// One place's plan to approve, by the digest you reviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptApprove {
    pub operation: KeptOperation,
    pub place: KeptPlace,
    pub id: i64,
    pub plan: i64,
    pub digest: String,
}

/// The request to approve the plans of several places together, as one Job. Each place is approved and carried out
/// in turn, with its own locks: one that refuses says why and doesn't stop the others.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApproveKept {
    pub plans: Vec<KeptApprove>,
}

/// Where one place's plan stands in a Job approving it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptPlaceState {
    /// Not reached yet.
    Waiting,
    /// Approved and being carried out.
    Running,
    /// Carried out: each file has its outcome.
    Finished,
    /// Approved, but not finished: the service finishes it when it next starts.
    Unfinished,
    /// Not approved: `why` says why. Nothing of it was changed.
    Refused,
    /// The Job ended before it reached this place. Nothing of it was changed.
    NotReached,
}

/// What a Job did to one kept file: whether it was deleted or restored, as its place's plan says, and why not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptFileOutcome {
    pub id: i64,
    pub kept_name: String,
    pub generation: u64,
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// One place's plan in a Job approving plans of kept files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptApprovalPlace {
    pub operation: KeptOperation,
    pub place: KeptPlace,
    pub id: i64,
    pub plan: i64,
    pub state: KeptPlaceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outcomes: Vec<KeptFileOutcome>,
}

/// A Job approving plans of kept files of several places, and where each place's plan stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptApproval {
    pub job: i64,
    pub places: Vec<KeptApprovalPlace>,
}
