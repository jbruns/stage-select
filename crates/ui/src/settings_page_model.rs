//! The Settings page (ADR 0034, "Six pages"): groups of settings, the open group's settings, and a pane for the
//! setting in hand. This module is its pure logic: which group holds each setting, each group's state at a glance,
//! each setting's fixed sentence, the overrides per System and per Root worked out from today's endpoints, the
//! group's path, and where the old Settings paths land.
//!
//! A setting is stored once. Settings edits the default and resets overrides; a System's own Storage Policy value is
//! set on its system page.

use std::collections::{BTreeMap, BTreeSet};

use stage_select_api::SourceSetRecord;
use stage_select_api::permissions::{PermissionPolicy, PermissionSettings};
use stage_select_api::settings::{Pace, SecretUpdate, SettingsView};
use stage_select_api::storage::{StoragePolicy, StorageScope};

use crate::parts::tabs::LIST_KEYS;
use crate::parts::url_state::{encode, query_string};
use crate::settings_model::{CeilingField, Draft, OwnCeilings, ceiling};
use crate::storage_model::{self as storage, Against};

/// A group of settings, in the order the page lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    Storage,
    SourceSets,
    Jobs,
    FetchingDats,
    IngestFolders,
    Romm,
    Notifications,
    Roots,
    About,
}

impl Group {
    pub const ALL: [Group; 9] = [
        Group::Storage,
        Group::SourceSets,
        Group::Jobs,
        Group::FetchingDats,
        Group::IngestFolders,
        Group::Romm,
        Group::Notifications,
        Group::Roots,
        Group::About,
    ];

    /// Its segment in `/settings/:group`.
    pub fn slug(self) -> &'static str {
        match self {
            Group::Storage => "storage",
            Group::SourceSets => "source-sets",
            Group::Jobs => "jobs",
            Group::FetchingDats => "fetching-dats",
            Group::IngestFolders => "ingest-folders",
            Group::Romm => "romm",
            Group::Notifications => "notifications",
            Group::Roots => "roots",
            Group::About => "about",
        }
    }

    pub fn parse(slug: &str) -> Option<Group> {
        Group::ALL.into_iter().find(|g| g.slug() == slug)
    }

    /// Its name in the list of groups.
    pub fn label(self) -> &'static str {
        match self {
            Group::Storage => "Storage",
            Group::SourceSets => "Source sets",
            Group::Jobs => "Jobs",
            Group::FetchingDats => "Fetching DATs",
            Group::IngestFolders => "Ingest folders",
            Group::Romm => "RomM",
            Group::Notifications => "Notifications",
            Group::Roots => "Roots",
            Group::About => "About",
        }
    }

    /// One line under its title on what the group's settings are for.
    pub fn summary(self) -> &'static str {
        match self {
            Group::Storage => {
                "How games are stored. Each is your default; a system can set its own on its page."
            }
            Group::SourceSets => {
                "How source sets are checked, what they keep, and where new ones go."
            }
            Group::Jobs => "How hard jobs work your disks and CPU.",
            Group::FetchingDats => {
                "Whether newer DAT revisions are fetched for you. A fetched revision never starts an audit."
            }
            Group::IngestFolders => "When each ingest folder's items are assessed and scanned.",
            Group::Romm => {
                "Asks your RomM to scan a platform after a build changes it. A RomM that is down never stops a build."
            }
            Group::Notifications => "Posts the events you choose to a URL you choose.",
            Group::Roots => {
                "The folders Stage Select may work in, and the permissions it gives what it writes."
            }
            Group::About => {
                "Where selection comes from, and the licences of what Stage Select is built on."
            }
        }
    }

    /// Its path.
    pub fn href(self) -> String {
        format!("/settings/{}", self.slug())
    }

    /// The settings it holds, in the order it shows them. Each setting is in exactly one group.
    pub fn entries(self) -> &'static [Entry] {
        use Entry::*;
        match self {
            Group::Storage => &[
                SourceSetFormat,
                SourceSetDeleteOriginals,
                SetLayout,
                LibraryFormat,
                LibraryDeleteOriginals,
                DiscLayout,
                SingleCopy,
                PlaceConverted,
                Sbi,
                ChdTimeLimits,
            ],
            Group::SourceSets => &[
                CheckEvery,
                AuditsKept,
                SelectionsKept,
                SourceSetPath,
                LibraryFolderPath,
            ],
            Group::Jobs => &[Pace, Ceilings, ArchiveDictionary, Calibration],
            Group::FetchingDats => &[FetchRedump, FetchMame],
            Group::IngestFolders => &[IngestSettle, IngestScan],
            Group::Romm => &[UseRomm, RommAddress, RommToken, RommRoot, RommConnection],
            Group::Notifications => &[WebhookUrl, SigningSecret, Events, WorkbenchAddress],
            Group::Roots => &[RootList, PermissionPolicy, Unregistered],
            Group::About => &[About],
        }
    }
}

/// One setting of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Entry {
    SourceSetFormat,
    SourceSetDeleteOriginals,
    SetLayout,
    LibraryFormat,
    LibraryDeleteOriginals,
    DiscLayout,
    SingleCopy,
    PlaceConverted,
    Sbi,
    ChdTimeLimits,
    CheckEvery,
    AuditsKept,
    SelectionsKept,
    SourceSetPath,
    LibraryFolderPath,
    Pace,
    Ceilings,
    ArchiveDictionary,
    Calibration,
    FetchRedump,
    FetchMame,
    IngestSettle,
    IngestScan,
    UseRomm,
    RommAddress,
    RommToken,
    RommRoot,
    RommConnection,
    WebhookUrl,
    SigningSecret,
    Events,
    WorkbenchAddress,
    RootList,
    PermissionPolicy,
    Unregistered,
    About,
}

/// Where a setting's overrides are: none, the Storage Policy's per System, or a value per Root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overrides {
    None,
    PerSystem(StorageScope, storage::Setting),
    PerRoot(RootSetting),
}

/// A setting with a value per Root, in place of the one for every root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootSetting {
    Ceilings,
    Permissions,
}

impl Entry {
    pub const ALL: [Entry; 36] = [
        Entry::SourceSetFormat,
        Entry::SourceSetDeleteOriginals,
        Entry::SetLayout,
        Entry::LibraryFormat,
        Entry::LibraryDeleteOriginals,
        Entry::DiscLayout,
        Entry::SingleCopy,
        Entry::PlaceConverted,
        Entry::Sbi,
        Entry::ChdTimeLimits,
        Entry::CheckEvery,
        Entry::AuditsKept,
        Entry::SelectionsKept,
        Entry::SourceSetPath,
        Entry::LibraryFolderPath,
        Entry::Pace,
        Entry::Ceilings,
        Entry::ArchiveDictionary,
        Entry::Calibration,
        Entry::FetchRedump,
        Entry::FetchMame,
        Entry::IngestSettle,
        Entry::IngestScan,
        Entry::UseRomm,
        Entry::RommAddress,
        Entry::RommToken,
        Entry::RommRoot,
        Entry::RommConnection,
        Entry::WebhookUrl,
        Entry::SigningSecret,
        Entry::Events,
        Entry::WorkbenchAddress,
        Entry::RootList,
        Entry::PermissionPolicy,
        Entry::Unregistered,
        Entry::About,
    ];

    /// The group that holds it.
    pub fn group(self) -> Group {
        Group::ALL
            .into_iter()
            .find(|g| g.entries().contains(&self))
            .unwrap_or(Group::About)
    }

    /// Its key in the URL's `setting`.
    pub fn key(self) -> &'static str {
        match self {
            Entry::SourceSetFormat => "source-set-format",
            Entry::SourceSetDeleteOriginals => "source-set-delete-originals",
            Entry::SetLayout => "set-layout",
            Entry::LibraryFormat => "library-format",
            Entry::LibraryDeleteOriginals => "library-delete-originals",
            Entry::DiscLayout => "disc-layout",
            Entry::SingleCopy => "single-copy",
            Entry::PlaceConverted => "place-converted",
            Entry::Sbi => "sbi",
            Entry::ChdTimeLimits => "chd-time-limits",
            Entry::CheckEvery => "check-every",
            Entry::AuditsKept => "audits-kept",
            Entry::SelectionsKept => "selections-kept",
            Entry::SourceSetPath => "source-set-path",
            Entry::LibraryFolderPath => "library-folder-path",
            Entry::Pace => "pace",
            Entry::Ceilings => "ceilings",
            Entry::ArchiveDictionary => "archive-dictionary",
            Entry::Calibration => "calibration",
            Entry::FetchRedump => "fetch-redump",
            Entry::FetchMame => "fetch-mame",
            Entry::IngestSettle => "ingest-settle",
            Entry::IngestScan => "ingest-scan",
            Entry::UseRomm => "use-romm",
            Entry::RommAddress => "romm-address",
            Entry::RommToken => "romm-token",
            Entry::RommRoot => "romm-root",
            Entry::RommConnection => "romm-connection",
            Entry::WebhookUrl => "webhook-url",
            Entry::SigningSecret => "signing-secret",
            Entry::Events => "events",
            Entry::WorkbenchAddress => "workbench-address",
            Entry::RootList => "roots",
            Entry::PermissionPolicy => "permission-policy",
            Entry::Unregistered => "unregistered",
            Entry::About => "about",
        }
    }

    pub fn parse(key: &str) -> Option<Entry> {
        Entry::ALL.into_iter().find(|e| e.key() == key)
    }

    /// Its name, the label of its control.
    pub fn label(self) -> &'static str {
        match self {
            Entry::SourceSetFormat => "Source sets store games as",
            Entry::SourceSetDeleteOriginals => "Source sets: delete originals after conversion",
            Entry::SetLayout => "Set layout, for MAME source sets",
            Entry::LibraryFormat => "Play libraries store games as",
            Entry::LibraryDeleteOriginals => "Play libraries: delete originals after conversion",
            Entry::DiscLayout => "Disc layout, for disc systems",
            Entry::SingleCopy => "Single copy",
            Entry::PlaceConverted => "Place converted games",
            Entry::Sbi => "Put SBI files beside discs",
            Entry::ChdTimeLimits => "CHD time limits",
            Entry::CheckEvery => "Check for changed files every",
            Entry::AuditsKept => "Full audits kept",
            Entry::SelectionsKept => "Full selections kept",
            Entry::SourceSetPath => "Path proposed for a source set",
            Entry::LibraryFolderPath => "Path proposed for a library folder",
            Entry::Pace => "Job pace",
            Entry::Ceilings => "Ceilings",
            Entry::ArchiveDictionary => "Largest 7z dictionary",
            Entry::Calibration => "Calibration",
            Entry::FetchRedump => "Fetch from Redump",
            Entry::FetchMame => "Fetch from MAME",
            Entry::IngestSettle => "Assess an item unchanged for",
            Entry::IngestScan => "Scan on its own every",
            Entry::UseRomm => "Use RomM",
            Entry::RommAddress => "Address",
            Entry::RommToken => "Token",
            Entry::RommRoot => "Root that is RomM's library",
            Entry::RommConnection => "Connection",
            Entry::WebhookUrl => "Webhook URL",
            Entry::SigningSecret => "Signing secret",
            Entry::Events => "Events",
            Entry::WorkbenchAddress => "Your workbench's address",
            Entry::RootList => "Your roots",
            Entry::PermissionPolicy => "Permission policy",
            Entry::Unregistered => "Unregistered folders",
            Entry::About => "About Stage Select",
        }
    }

    /// The line of help under its control: what the setting is.
    pub fn help(self) -> &'static str {
        match self {
            Entry::SourceSetFormat => {
                "The form a repair brings each game to. A disc system's source sets store loose folders unless the system sets its own."
            }
            Entry::SourceSetDeleteOriginals | Entry::LibraryDeleteOriginals => {
                "Off, a converted game's original goes to kept files."
            }
            Entry::SetLayout => "Where a MAME source set keeps the ROMs a family shares.",
            Entry::LibraryFormat => {
                "The form a build writes each game in. Only a disc system's own setting can say CHD."
            }
            Entry::DiscLayout => {
                "Where a disc system's discs and playlists go in its library folders."
            }
            Entry::SingleCopy => {
                "A build places each selected game in the library folder that holds your placed games, instead of copying it."
            }
            Entry::PlaceConverted => "With single copy, also place games a build stores as CHD.",
            Entry::Sbi => "Only a disc system turns this on, on its page. There is no default.",
            Entry::ChdTimeLimits => {
                "The longest chdman may run on one disc: a limit, plus more for each GiB of its tracks."
            }
            Entry::CheckEvery => {
                "How often each audited source set is checked for changed files. 0 checks only when you ask."
            }
            Entry::AuditsKept => {
                "Older full audits are removed after each new one; their summaries stay."
            }
            Entry::SelectionsKept => {
                "Older full selections are removed after each new one; their summaries stay."
            }
            Entry::SourceSetPath => {
                "What registration proposes under a root. Tokens: {provider}, {dat}."
            }
            Entry::LibraryFolderPath => {
                "What a new library folder proposes under its root. Token: {platform}."
            }
            Entry::Pace => "The share of every ceiling that all jobs running at once use.",
            Entry::Ceilings => {
                "The most the pace shares out: yours, else the calibration's, else the CPU count's."
            }
            Entry::ArchiveDictionary => {
                "A 7z in an ingest folder that needs a larger dictionary is reported as unsupported."
            }
            Entry::Calibration => {
                "Measures how fast the host hashes and each root reads, to suggest their ceilings."
            }
            Entry::FetchRedump => {
                "Newer revisions of the Redump DATs your source sets follow, at most once a day each."
            }
            Entry::FetchMame => {
                "Newer MAME releases, with their support files, for the source sets that follow MAME."
            }
            Entry::IngestSettle => {
                "An item still being written waits until its size and times stay unchanged this long."
            }
            Entry::IngestScan => "Empty scans only when you ask.",
            Entry::UseRomm => "Needs the address, the token and the root below.",
            Entry::RommAddress => {
                "With no path after it. Use https unless RomM is on your own network."
            }
            Entry::RommToken => {
                "Write-only: you can replace or clear it, but not read it. Every backup of the store holds it."
            }
            Entry::RommRoot => "The folder whose subfolders RomM reads as platforms.",
            Entry::RommConnection => "Tests the address and token as entered, without saving them.",
            Entry::WebhookUrl => {
                "Write-only once saved: you can replace or clear it, but not read it."
            }
            Entry::SigningSecret => {
                "Each event is signed with it, so the receiver can tell it is yours. Write-only once saved."
            }
            Entry::Events => "Which events are posted.",
            Entry::WorkbenchAddress => {
                "Used for the links in each event. Empty, events carry no links."
            }
            Entry::RootList => {
                "A folder the service may work in. Register a root before anything in it."
            }
            Entry::PermissionPolicy => {
                "The modes and group Stage Select gives what it writes, in every root without its own."
            }
            Entry::Unregistered => {
                "What you unregistered, whose history you can read until you forget it."
            }
            Entry::About => "Where selection comes from, the default orders, and the licences.",
        }
    }

    /// What changing it does and when that takes effect, the same sentence whatever is stored: nothing is projected.
    pub fn effect(self) -> &'static str {
        match self {
            Entry::SourceSetFormat => {
                "Saving changes no file. The next repair of each source set stored the other way proposes converting its games, and nothing is converted until you approve that plan."
            }
            Entry::SourceSetDeleteOriginals | Entry::LibraryDeleteOriginals => {
                "Applies to conversions in plans made after you save. On, a conversion deletes each original once its converted file is verified, and you can't get it back from Stage Select."
            }
            Entry::SetLayout => {
                "Saving changes no file. The next repair of each MAME source set laid out another way proposes repacking its families, and sets a ZIP aside only once every copy written from it is verified."
            }
            Entry::LibraryFormat => {
                "Saving changes no file. The next build plan of each library folder stored the other way proposes writing its games again in the new form."
            }
            Entry::DiscLayout => {
                "Saving changes no file. The next build plan of each disc system's library folders proposes moving its games into the new layout."
            }
            Entry::SingleCopy => {
                "Saving changes no file. The next build plan of each library folder holding placed games proposes placing its games, or returning them to your source set when you turn it off."
            }
            Entry::PlaceConverted => {
                "Has no effect while single copy is off. Saving changes no file; the next build plan proposes placing or copying the games it stores as CHD."
            }
            Entry::Sbi => {
                "Resetting a system here turns it off for that system: its next build plan sets its SBI files aside in kept files."
            }
            Entry::ChdTimeLimits => {
                "Applies to chdman runs that start after you save. A run that takes longer is stopped and its disc fails."
            }
            Entry::CheckEvery => {
                "Applies from the next check after you save. A check reads names, sizes and times, never contents."
            }
            Entry::AuditsKept => {
                "Applies at each source set's next audit, which then removes any full audits beyond the number."
            }
            Entry::SelectionsKept => {
                "Applies at each source set's next selection, which then removes any full selections beyond the number."
            }
            Entry::SourceSetPath => {
                "Applies to the next source set you register. Registered source sets don't move."
            }
            Entry::LibraryFolderPath => {
                "Applies to the next library folder you create. Library folders don't move."
            }
            Entry::Pace => {
                "Reaches running jobs at each worker's next file. A lower pace never stops a running job."
            }
            Entry::Ceilings => {
                "Reaches running jobs at each worker's next file. Clearing your value falls back to the calibration, then the CPU count."
            }
            Entry::ArchiveDictionary => {
                "Applies at each ingest folder's next scan, which reads again any archive it refused before."
            }
            Entry::Calibration => {
                "Calibrating reads files you audited and writes none. It waits for running jobs, and no other job starts until it ends."
            }
            Entry::FetchRedump | Entry::FetchMame => {
                "Takes effect within the hour. A fetched revision makes the source sets that follow it stale, and never starts an audit."
            }
            Entry::IngestSettle => "Applies to items the folder's next scan finds.",
            Entry::IngestScan => "Applies from the folder's next scan.",
            Entry::UseRomm => {
                "Applies to builds that finish after you save. Turning it off stops scan requests and deletes the Additions collection Stage Select keeps in RomM; nothing else in RomM is removed."
            }
            Entry::RommAddress => {
                "Applies to requests after you save. Changing it deletes the Additions collection Stage Select kept at the old address, and asks for the token again, as your saved token is sent only to the address it was saved with."
            }
            Entry::RommToken => {
                "Applies to requests after you save. Clearing it turns RomM off, which stops every request and deletes the Additions collection Stage Select keeps in RomM."
            }
            Entry::RommRoot => {
                "Applies to builds that finish after you save: each library folder directly in this root is the platform its folder name gives. Clearing it turns RomM off, which deletes the Additions collection Stage Select keeps in RomM."
            }
            Entry::RommConnection => "Testing changes nothing, in RomM or here.",
            Entry::WebhookUrl => {
                "Applies to events after you save. Nothing is posted until both a URL and a secret are set."
            }
            Entry::SigningSecret => {
                "Applies to events after you save. Nothing is posted until both a URL and a secret are set."
            }
            Entry::Events => "Applies to events after you save.",
            Entry::WorkbenchAddress => "Applies to events after you save.",
            Entry::RootList => {
                "Registering, editing or unregistering a root applies at once, without a restart."
            }
            Entry::PermissionPolicy => {
                "Applies to files and folders written after you save. Each check compares what it finds with it; nothing is changed until you approve a plan."
            }
            Entry::Unregistered => {
                "Forgetting removes a folder's history from the store and touches no file."
            }
            Entry::About => "Nothing here changes a setting.",
        }
    }

    /// Where its overrides are, if it has any.
    pub fn overrides(self) -> Overrides {
        use StorageScope::{PlayLibraries, SourceSets};
        use storage::Setting as S;
        match self {
            Entry::SourceSetFormat => Overrides::PerSystem(SourceSets, S::Format),
            Entry::SourceSetDeleteOriginals => Overrides::PerSystem(SourceSets, S::DeleteOriginals),
            Entry::SetLayout => Overrides::PerSystem(SourceSets, S::SetLayout),
            Entry::LibraryFormat => Overrides::PerSystem(PlayLibraries, S::Format),
            Entry::LibraryDeleteOriginals => {
                Overrides::PerSystem(PlayLibraries, S::DeleteOriginals)
            }
            Entry::DiscLayout => Overrides::PerSystem(PlayLibraries, S::DiscLayout),
            Entry::SingleCopy => Overrides::PerSystem(PlayLibraries, S::SingleCopy),
            Entry::PlaceConverted => Overrides::PerSystem(PlayLibraries, S::PlaceConverted),
            Entry::Sbi => Overrides::PerSystem(PlayLibraries, S::Sbi),
            Entry::Ceilings => Overrides::PerRoot(RootSetting::Ceilings),
            Entry::PermissionPolicy => Overrides::PerRoot(RootSetting::Permissions),
            _ => Overrides::None,
        }
    }

    /// Where a setting with no overrides applies, or `None` for one that lists its overrides or isn't a value.
    pub fn applies(self) -> Option<&'static str> {
        match self {
            _ if self.overrides() != Overrides::None => None,
            Entry::IngestSettle | Entry::IngestScan => {
                Some("Each ingest folder has its own, set beside its name.")
            }
            Entry::RootList
            | Entry::Unregistered
            | Entry::About
            | Entry::Calibration
            | Entry::RommConnection => None,
            _ => Some("Everywhere. Nothing sets its own."),
        }
    }
}

/// The setting in hand: the URL's `setting` when it is one of `group`'s, else the group's first.
pub fn in_hand(group: Group, setting: Option<&str>) -> Entry {
    setting
        .and_then(Entry::parse)
        .filter(|e| e.group() == group)
        .unwrap_or(group.entries()[0])
}

/// What the page knows when it says how each group stands. Each is `None` until it loads.
#[derive(Debug, Clone, Copy, Default)]
pub struct Facts<'a> {
    pub settings: Option<&'a SettingsView>,
    pub policy: Option<&'a StoragePolicy>,
    /// How many roots are registered.
    pub roots: Option<usize>,
}

/// A group's state at a glance, as saved: a few words under its name.
pub fn glance(group: Group, facts: Facts) -> String {
    let loading = || "Loading…".to_string();
    match group {
        Group::Storage => facts.policy.map_or_else(loading, |p| {
            let systems = systems_with_own(p);
            let format = p.source_sets.format.label();
            match systems {
                0 => format!("{format}; no system differs"),
                1 => format!("{format}; 1 system differs"),
                n => format!("{format}; {n} systems differ"),
            }
        }),
        Group::SourceSets => {
            facts
                .settings
                .map_or_else(loading, |s| match s.source_sets.check_every_minutes {
                    0 => "Checked only when you ask".to_string(),
                    m => format!("Checked every {m} minutes"),
                })
        }
        Group::Jobs => facts.settings.map_or_else(loading, |s| {
            let at_once = s
                .jobs
                .host
                .concurrent
                .ceiling
                .map(|c| s.jobs.pace.of(usize::try_from(c).unwrap_or(usize::MAX)));
            let pace = match s.jobs.pace {
                Pace::Gentle => "Gentle",
                Pace::Default => "Default",
                Pace::Unthrottled => "Unthrottled",
            };
            match at_once {
                Some(n) => format!("{pace} pace, {n} at once"),
                None => format!("{pace} pace"),
            }
        }),
        Group::FetchingDats => {
            facts
                .settings
                .map_or_else(loading, |s| match (s.fetch.redump, s.fetch.mame) {
                    (false, false) => "Off".to_string(),
                    (redump, mame) => {
                        let on = |b: bool| if b { "on" } else { "off" };
                        format!("Redump {}, MAME {}", on(redump), on(mame))
                    }
                })
        }
        Group::IngestFolders => {
            facts
                .settings
                .map_or_else(loading, |s| match s.ingest_folders.len() {
                    0 => "No ingest folders".to_string(),
                    1 => "1 folder".to_string(),
                    n => format!("{n} folders"),
                })
        }
        Group::Romm => facts.settings.map_or_else(loading, |s| {
            let r = &s.romm;
            if !r.enabled {
                "Off".to_string()
            } else if r.base_url.is_none() || !r.token_set || r.root.is_none() {
                "On, not set up".to_string()
            } else {
                "On".to_string()
            }
        }),
        Group::Notifications => facts.settings.map_or_else(loading, |s| {
            let n = &s.notify;
            match (n.url_set, n.secret_set) {
                (false, false) => "Off".to_string(),
                (true, false) => "Needs a secret".to_string(),
                (false, true) => "Needs a URL".to_string(),
                (true, true) => match n.events.len() {
                    0 => "On, no events chosen".to_string(),
                    1 => "On, 1 event".to_string(),
                    e => format!("On, {e} events"),
                },
            }
        }),
        Group::Roots => facts.roots.map_or_else(loading, |n| match n {
            0 => "No roots yet".to_string(),
            1 => "1 root".to_string(),
            n => format!("{n} roots"),
        }),
        Group::About => "Licences, and where selection comes from".to_string(),
    }
}

/// How many Systems set any Storage Policy value of their own, in either scope.
pub fn systems_with_own(policy: &StoragePolicy) -> usize {
    let mut systems: Vec<&String> = policy
        .source_sets
        .systems
        .iter()
        .chain(&policy.play_libraries.systems)
        .filter(|(_, own)| !own.is_empty())
        .map(|(system, _)| system)
        .collect();
    systems.sort_unstable();
    systems.dedup();
    systems.len()
}

/// A System that sets its own value of a Storage Policy setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemOverride {
    /// The System, its DAT as `<provider>/<name>`, as the Storage Policy keys it.
    pub system: String,
    /// Its own value, in words.
    pub value: &'static str,
    /// Whether its value is your default's, kept for it so a change of the default won't reach it.
    pub kept: bool,
    /// Its Source Sets, by name: the override reaches every one of them.
    pub source_sets: Vec<String>,
}

/// The Systems that set their own value of `setting` for their folders of `scope`, by DAT, each with its Source Sets.
/// The Storage Policy keys a System by its DAT, so its Source Sets are those bound to that DAT.
pub fn system_overrides(
    policy: &StoragePolicy,
    scope: StorageScope,
    setting: storage::Setting,
    sets: &[SourceSetRecord],
) -> Vec<SystemOverride> {
    policy
        .scope(scope)
        .systems
        .keys()
        .filter_map(|system| {
            let own = storage::own_of(policy, scope, system, setting)?;
            let mut source_sets: Vec<String> = sets
                .iter()
                .filter(|s| s.dat == *system)
                .map(|s| s.name.clone())
                .collect();
            source_sets.sort_unstable();
            Some(SystemOverride {
                system: system.clone(),
                value: own.short(scope, system),
                kept: storage::against(policy, scope, system, setting) == Against::Kept,
                source_sets,
            })
        })
        .collect()
}

/// The mark on a Storage Policy setting's row: how many Systems set their own value of it, or none when none do.
pub fn differs_line(
    policy: &StoragePolicy,
    scope: StorageScope,
    setting: storage::Setting,
) -> Option<String> {
    let n = policy
        .scope(scope)
        .systems
        .keys()
        .filter(|s| storage::own_of(policy, scope, s, setting).is_some())
        .count();
    match n {
        0 => None,
        1 => Some("1 system differs".to_string()),
        n => Some(format!("{n} systems differ")),
    }
}

/// The line over the pane's list of the Systems that set their own, by `count`.
pub fn overrides_line(count: usize) -> String {
    match count {
        0 => "No system sets its own. A system can set its own on its page.".to_string(),
        1 => "1 system sets its own.".to_string(),
        n => format!("{n} systems set their own."),
    }
}

/// A Root that sets its own value of a setting with one per Root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootOverride {
    pub root: String,
    /// Its own values, in words.
    pub value: String,
}

/// The Roots with Ceilings of their own: your value of a Root's readers, reads or writes, in `ceilings` as typed
/// (`settings_model::Draft::ceilings`), each by its Root.
pub fn ceiling_overrides(
    saved: &SettingsView,
    ceilings: &BTreeMap<crate::settings_model::CeilingKey, String>,
) -> Vec<RootOverride> {
    saved
        .jobs
        .roots
        .iter()
        .filter_map(|r| {
            let values: Vec<String> = CeilingField::ROOT
                .into_iter()
                .filter(|field| ceiling(&saved.jobs, &(Some(r.root.clone()), *field)).is_some())
                .filter_map(|field| {
                    let typed = ceilings.get(&(Some(r.root.clone()), field))?.trim();
                    (!typed.is_empty()).then(|| match field {
                        CeilingField::Readers => format!("{typed} readers"),
                        CeilingField::ReadMibPerS => format!("reads {typed} MiB/s"),
                        _ => format!("writes {typed} MiB/s"),
                    })
                })
                .collect();
            (!values.is_empty()).then(|| RootOverride {
                root: r.root.clone(),
                value: values.join(", "),
            })
        })
        .collect()
}

/// The Roots with a permission policy of their own, in place of every root's.
pub fn permission_overrides(permissions: &PermissionSettings) -> Vec<RootOverride> {
    permissions
        .roots
        .iter()
        .map(
            |(root, policy): (&String, &PermissionPolicy)| RootOverride {
                root: root.clone(),
                value: crate::permissions_model::policy_line(policy),
            },
        )
        .collect()
}

/// The words above a setting's per-Root overrides.
pub fn root_overrides_line(count: usize) -> String {
    match count {
        0 => "No root sets its own. Every root uses this one.".to_string(),
        1 => "1 root sets its own.".to_string(),
        n => format!("{n} roots set their own."),
    }
}

/// The settings your unsaved changes touch: `draft` over `saved` for those stored with the settings, and `policy`
/// over `saved_policy` for the Storage Policy's, a changed default or a System's own value reset.
pub fn changed(
    saved: &SettingsView,
    own: &OwnCeilings,
    draft: &Draft,
    saved_policy: &StoragePolicy,
    policy: &StoragePolicy,
) -> BTreeSet<Entry> {
    let was = Draft::of(saved, own);
    let differs = |entry: Entry| -> bool {
        let (a, b) = (&was, draft);
        match entry {
            Entry::Pace => a.pace != b.pace,
            Entry::Ceilings => {
                let typed = |d: &Draft| -> BTreeMap<_, String> {
                    d.ceilings
                        .iter()
                        .map(|(k, v)| (k.clone(), v.trim().to_owned()))
                        .collect()
                };
                typed(a) != typed(b)
            }
            Entry::ArchiveDictionary => a.max_dictionary_mib.trim() != b.max_dictionary_mib.trim(),
            Entry::AuditsKept => a.audits_keep.trim() != b.audits_keep.trim(),
            Entry::SelectionsKept => a.selections_keep.trim() != b.selections_keep.trim(),
            Entry::SourceSetPath => a.source_set_template.trim() != b.source_set_template.trim(),
            Entry::LibraryFolderPath => {
                a.library_folder_template.trim() != b.library_folder_template.trim()
            }
            Entry::CheckEvery => a.check_every_minutes.trim() != b.check_every_minutes.trim(),
            Entry::FetchRedump => a.fetch.redump != b.fetch.redump,
            Entry::FetchMame => a.fetch.mame != b.fetch.mame,
            Entry::ChdTimeLimits => {
                a.chd_seconds.trim() != b.chd_seconds.trim()
                    || a.chd_seconds_per_gib.trim() != b.chd_seconds_per_gib.trim()
            }
            Entry::IngestSettle => a.ingest_folders.iter().any(|(root, c)| {
                b.ingest_folders
                    .get(root)
                    .is_some_and(|d| d.settle_secs.trim() != c.settle_secs.trim())
            }),
            Entry::IngestScan => a.ingest_folders.iter().any(|(root, c)| {
                b.ingest_folders
                    .get(root)
                    .is_some_and(|d| d.scan_every_minutes.trim() != c.scan_every_minutes.trim())
            }),
            Entry::WebhookUrl => b.url != SecretUpdate::Keep,
            Entry::SigningSecret => b.secret != SecretUpdate::Keep,
            Entry::Events => a.events != b.events,
            Entry::WorkbenchAddress => a.workbench_url.trim() != b.workbench_url.trim(),
            Entry::UseRomm => a.romm_enabled != b.romm_enabled,
            Entry::RommAddress => a.romm_base_url.trim() != b.romm_base_url.trim(),
            Entry::RommToken => b.romm_token != SecretUpdate::Keep,
            Entry::RommRoot => a.romm_root.trim() != b.romm_root.trim(),
            Entry::PermissionPolicy => a.permissions != b.permissions,
            other => match other.overrides() {
                Overrides::PerSystem(scope, setting) => {
                    storage::default_changed(saved_policy, policy, scope, setting)
                        || !storage::resets(saved_policy, policy, scope, setting).is_empty()
                }
                _ => false,
            },
        }
    };
    Entry::ALL.into_iter().filter(|e| differs(*e)).collect()
}

/// The page head's count of unsaved changes.
pub fn unsaved_line(changes: usize) -> String {
    match changes {
        0 => "No unsaved changes".to_string(),
        1 => "1 unsaved change".to_string(),
        n => format!("{n} unsaved changes"),
    }
}

/// The URL key of the setting in hand.
pub const SETTING: &str = "setting";

/// The URL key scoping the Unregistered list, the Roots group's second list.
pub const UNREGISTERED_SCOPE: &str = "unregistered";

/// Where a Settings path lands: `None` when `/settings/{group}` with `pairs` is a page as it is, else the path to
/// replace it with. A path with no group opens Storage; the old tabs land on the group that holds their settings,
/// Operations by its `tab` and the `#` part of the link (`hash`, with or without its `#`).
pub fn landing(group: Option<&str>, pairs: &[(String, String)], hash: &str) -> Option<String> {
    let hash = hash.trim_start_matches('#');
    let to = |group: Group, pairs: Vec<(String, String)>| {
        Some(format!("{}{}", group.href(), query_string(&pairs)))
    };
    let without = |keys: &[&str]| -> Vec<(String, String)> {
        pairs
            .iter()
            .filter(|(k, _)| !keys.contains(&k.as_str()))
            .cloned()
            .collect()
    };
    let with_setting = |mut kept: Vec<(String, String)>, entry: Entry| {
        kept.retain(|(k, _)| k != SETTING);
        kept.push((SETTING.to_string(), entry.key().to_string()));
        kept
    };
    match group {
        None => to(Group::Storage, pairs.to_vec()),
        // A System's own storage settings are set on its page now; its old tab lands on your defaults, with the
        // field its link named in hand.
        Some("storage") => {
            let tab = pairs.iter().any(|(k, _)| k == "tab");
            match old_storage_field(hash) {
                Some(entry) => to(Group::Storage, with_setting(without(&["tab"]), entry)),
                None if tab => to(Group::Storage, without(&["tab"])),
                None => None,
            }
        }
        Some("operations") => {
            let calibration = pairs.iter().any(|(k, v)| k == "tab" && v == "calibration");
            let kept = without(&["tab"]);
            match hash {
                _ if calibration => to(Group::Jobs, with_setting(kept, Entry::Calibration)),
                "fetching" => to(Group::FetchingDats, kept),
                anchor => match old_field(anchor) {
                    Some(entry) => to(entry.group(), with_setting(kept, entry)),
                    None => to(Group::Jobs, kept),
                },
            }
        }
        // The old page's one list is the Roots group's second, so its keys move into its scope.
        Some("unregistered") => {
            let mut kept: Vec<(String, String)> = pairs
                .iter()
                .map(|(k, v)| {
                    if LIST_KEYS.contains(&k.as_str()) {
                        (format!("{UNREGISTERED_SCOPE}-{k}"), v.clone())
                    } else {
                        (k.clone(), v.clone())
                    }
                })
                .collect();
            kept = with_setting(kept, Entry::Unregistered);
            to(Group::Roots, kept)
        }
        Some("roots") if hash == "permission-policy" => to(
            Group::Roots,
            with_setting(pairs.to_vec(), Entry::PermissionPolicy),
        ),
        Some(slug) => match Group::parse(slug) {
            Some(_) => None,
            None => to(Group::Storage, Vec::new()),
        },
    }
}

/// The setting an anchor of the old Storage policy page named, by the id of its field: `g-` on its global tab, `s-`
/// on a System's.
fn old_storage_field(anchor: &str) -> Option<Entry> {
    let (scope, field) = anchor
        .strip_prefix("g-")
        .or_else(|| anchor.strip_prefix("s-"))?
        .split_once('-')?;
    Some(match (scope, field) {
        ("source_sets", "format") => Entry::SourceSetFormat,
        ("play_libraries", "format") => Entry::LibraryFormat,
        ("source_sets", "delete") => Entry::SourceSetDeleteOriginals,
        ("play_libraries", "delete") => Entry::LibraryDeleteOriginals,
        ("source_sets", "set-layout") => Entry::SetLayout,
        ("play_libraries", "layout") => Entry::DiscLayout,
        ("play_libraries", "single-copy") => Entry::SingleCopy,
        ("play_libraries", "place-converted") => Entry::PlaceConverted,
        _ => return None,
    })
}

/// The setting an anchor of the old Operations page named, by the id of its field; its ceilings table's rows were
/// `ceiling-<root or host>-<field>`.
fn old_field(anchor: &str) -> Option<Entry> {
    if anchor.starts_with("ceiling-") {
        return Some(Entry::Ceilings);
    }
    Some(match anchor {
        "job-pace" => Entry::Pace,
        "max-dictionary" => Entry::ArchiveDictionary,
        "calibration-title" => Entry::Calibration,
        "check-every" => Entry::CheckEvery,
        "audits-keep" => Entry::AuditsKept,
        "selections-keep" => Entry::SelectionsKept,
        "source-set-template" => Entry::SourceSetPath,
        "library-folder-template" => Entry::LibraryFolderPath,
        "chd-seconds" | "chd-per-gib" => Entry::ChdTimeLimits,
        "romm-url" => Entry::RommAddress,
        "romm-token" => Entry::RommToken,
        "romm-root" => Entry::RommRoot,
        "webhook-url" => Entry::WebhookUrl,
        "webhook-secret" => Entry::SigningSecret,
        "workbench-url" => Entry::WorkbenchAddress,
        _ => return None,
    })
}

/// The link to `entry` in hand, in its group.
pub fn entry_href(entry: Entry) -> String {
    format!("{}?{SETTING}={}", entry.group().href(), encode(entry.key()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use stage_select_api::storage::{StorageFormat, SystemStorage};

    use crate::storage_model::Value;

    use super::*;

    /// The README's section headed `heading`, up to the next heading of its level or above.
    fn readme_section(heading: &str) -> &'static str {
        const README: &str = include_str!("../../../README.md");
        let start = README
            .find(&format!("\n{heading}\n"))
            .unwrap_or_else(|| panic!("README has no {heading:?}"));
        let level = heading.split(' ').next().unwrap().len();
        let rest = &README[start + heading.len() + 2..];
        let end = rest
            .lines()
            .scan(0usize, |at, line| {
                let here = *at;
                *at += line.len() + 1;
                Some((here, line))
            })
            .find(|(_, line)| {
                let hashes = line.chars().take_while(|c| *c == '#').count();
                hashes > 0 && hashes <= level && line.chars().nth(hashes) == Some(' ')
            })
            .map_or(rest.len(), |(at, _)| at);
        &rest[..end]
    }

    /// Each row of the README's Operations settings table, by its first cell, with the settings that store it.
    fn operations_rows() -> Vec<(&'static str, &'static [Entry])> {
        use Entry::*;
        vec![
            ("Job pace", &[Pace]),
            ("Ceilings", &[Ceilings]),
            ("7z archives", &[ArchiveDictionary]),
            ("Retention", &[AuditsKept, SelectionsKept]),
            ("Path templates", &[SourceSetPath, LibraryFolderPath]),
            ("Checking source sets", &[CheckEvery]),
            ("Fetching DAT revisions", &[FetchRedump, FetchMame]),
            ("CHD time limits", &[ChdTimeLimits]),
            ("Ingest folders", &[IngestSettle, IngestScan]),
            (
                "Webhook",
                &[WebhookUrl, SigningSecret, Events, WorkbenchAddress],
            ),
            ("RomM", &[UseRomm, RommAddress, RommToken, RommRoot]),
        ]
    }

    /// Every setting is in exactly one group, and each group lists its own.
    #[test]
    fn every_setting_is_in_exactly_one_group() {
        for entry in Entry::ALL {
            let holding: Vec<Group> = Group::ALL
                .into_iter()
                .filter(|g| g.entries().contains(&entry))
                .collect();
            assert_eq!(holding.len(), 1, "{entry:?} is in {holding:?}");
            assert_eq!(entry.group(), holding[0]);
        }
        let listed: usize = Group::ALL.iter().map(|g| g.entries().len()).sum();
        assert_eq!(listed, Entry::ALL.len(), "a group lists a setting twice");
        let keys: BTreeSet<_> = Entry::ALL.iter().map(|e| e.key()).collect();
        assert_eq!(keys.len(), Entry::ALL.len(), "two settings share a key");
        for entry in Entry::ALL {
            assert_eq!(Entry::parse(entry.key()), Some(entry));
        }
    }

    /// Every row of the README's Operations settings table is on the page, and the table lists every one of them.
    #[test]
    fn every_operations_setting_in_the_readme_is_on_the_page() {
        let section = readme_section("### Operations settings");
        let in_readme: Vec<&str> = section
            .lines()
            .filter(|l| {
                l.starts_with("| ") && !l.starts_with("| Setting") && !l.starts_with("| ---")
            })
            .map(|l| {
                l.trim_start_matches("| ")
                    .split(" |")
                    .next()
                    .unwrap()
                    .trim()
            })
            .collect();
        let mapped = operations_rows();
        let names: Vec<&str> = mapped.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            in_readme, names,
            "the README's Operations table and the page differ"
        );
        for (name, entries) in mapped {
            assert!(!entries.is_empty(), "{name} has no setting on the page");
            for entry in entries {
                assert!(Entry::ALL.contains(entry), "{name}: {entry:?}");
            }
        }
        assert!(
            section.contains("Calibration"),
            "the README no longer names calibration"
        );
    }

    /// Every setting the README's Storage policy and Single copy sections name is in the Storage group, and every
    /// Storage Policy setting the system page shows is too.
    #[test]
    fn every_storage_policy_setting_in_the_readme_is_in_the_storage_group() {
        // The README wraps its lines, so a phrase is looked for with its spaces and line breaks as one space.
        let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let policy = &flat(readme_section("### Storage policy"));
        let single = &flat(readme_section("### Single copy"));
        let named: [(&str, &str, &[Entry]); 7] = [
            (
                policy,
                "two scopes, source sets and play libraries",
                &[Entry::SourceSetFormat, Entry::LibraryFormat],
            ),
            (
                policy,
                "\"Delete originals after conversion\", set globally and for each system in each scope",
                &[
                    Entry::SourceSetDeleteOriginals,
                    Entry::LibraryDeleteOriginals,
                ],
            ),
            (
                policy,
                "disc layout says, set globally for play libraries and for each system",
                &[Entry::DiscLayout],
            ),
            (policy, "\"Put SBI files beside discs\"", &[Entry::Sbi]),
            (
                policy,
                "Only a system's own setting can say CHD",
                &[Entry::LibraryFormat],
            ),
            (
                policy,
                "A MAME system's source sets have a set layout too",
                &[Entry::SetLayout],
            ),
            (
                single,
                "Single copy is a storage policy setting",
                &[Entry::SingleCopy],
            ),
        ];
        for (section, phrase, entries) in named {
            assert!(
                section.contains(phrase),
                "the README no longer says {phrase:?}"
            );
            for entry in entries {
                assert_eq!(entry.group(), Group::Storage, "{entry:?}");
            }
        }
        assert!(single.contains("**Place converted games**"));
        assert_eq!(Entry::PlaceConverted.group(), Group::Storage);
        // Every setting of the Storage Policy that a System can set is one the page shows, with its scope.
        for scope in [StorageScope::SourceSets, StorageScope::PlayLibraries] {
            for setting in storage::settings(scope, "Redump/Sony - PlayStation", true)
                .into_iter()
                .chain(storage::settings(scope, "MAME/MAME", true))
            {
                let shown = Entry::ALL
                    .into_iter()
                    .any(|e| e.overrides() == Overrides::PerSystem(scope, setting));
                assert!(shown, "{scope:?} {setting:?} isn't on the page");
            }
        }
    }

    /// A setting with no overrides says where it applies: each ingest folder's own for the per-folder ones, everywhere
    /// for a single value, and nothing for what is not a value at all (a list, a calibration, About).
    #[test]
    fn a_setting_without_overrides_says_where_it_applies() {
        assert_eq!(
            Entry::IngestSettle.applies(),
            Some("Each ingest folder has its own, set beside its name.")
        );
        assert_eq!(Entry::IngestScan.applies(), Entry::IngestSettle.applies());
        assert_eq!(
            Entry::CheckEvery.applies(),
            Some("Everywhere. Nothing sets its own.")
        );
        for entry in [
            Entry::RootList,
            Entry::Unregistered,
            Entry::About,
            Entry::Calibration,
            Entry::RommConnection,
        ] {
            assert_eq!(entry.applies(), None, "{entry:?}");
        }
        for entry in Entry::ALL {
            if entry.overrides() != Overrides::None {
                assert_eq!(
                    entry.applies(),
                    None,
                    "{entry:?} lists its overrides instead"
                );
            }
        }
    }

    /// Each setting says what changing it does and when, in one fixed sentence or two that project nothing: no
    /// count of what a plan would propose, no rate.
    #[test]
    fn each_setting_has_a_fixed_sentence_that_projects_nothing() {
        for entry in Entry::ALL {
            let effect = entry.effect();
            assert!(effect.ends_with('.'), "{entry:?}: {effect}");
            assert!(
                !effect.chars().any(|c| c.is_ascii_digit()),
                "{entry:?} projects a number: {effect}"
            );
            assert!(!entry.help().is_empty(), "{entry:?} has no help");
            assert!(
                !effect.contains("Operator") && !effect.contains("Retool"),
                "{entry:?}: {effect}"
            );
        }
        assert_eq!(
            Entry::Pace.effect(),
            "Reaches running jobs at each worker's next file. A lower pace never stops a running job."
        );
        // Turning RomM off, by its switch or by clearing what it needs, or changing its address deletes the
        // Additions collection in RomM: each of those settings says so.
        for entry in [
            Entry::UseRomm,
            Entry::RommAddress,
            Entry::RommToken,
            Entry::RommRoot,
        ] {
            assert!(
                entry.effect().contains("deletes the Additions collection"),
                "{entry:?}: {}",
                entry.effect()
            );
        }
        assert!(
            Entry::SourceSetFormat
                .effect()
                .starts_with("Saving changes no file.")
        );
    }

    fn settings() -> SettingsView {
        serde_json::from_value(json!({
            "jobs": {
                "pace": "default",
                "host": {
                    "concurrent": { "ceiling": 4, "in_force": 4, "source": "cpus" },
                    "hashers": { "ceiling": 8 },
                    "readers": { "ceiling": 2 },
                    "archive_workers": { "ceiling": 2 },
                },
                "roots": [
                    { "root": "play", "readers": { "ceiling": 2, "yours": 3 }, "read_mib_per_s": {}, "write_mib_per_s": { "yours": 100 } },
                    { "root": "sets", "readers": {}, "read_mib_per_s": {}, "write_mib_per_s": {} },
                ],
            },
            "archive": { "max_dictionary_mib": 128 },
            "retention": { "audits_keep": 20, "selections_keep": 20 },
            "path_templates": { "source_set": "{provider}/{dat}", "library_folder": "{platform}" },
            "source_sets": { "check_every_minutes": 360 },
            "fetch": { "redump": true, "mame": false },
            "chd": { "seconds": 600, "seconds_per_gib": 240 },
            "ingest_folders": { "drop": { "settle_secs": 60 } },
            "notify": { "url_set": true, "secret_set": false, "events": ["job.failed"] },
            "romm": { "enabled": false, "token_set": false },
            "permissions": {
                "global": { "file_mode": "0660", "folder_mode": "2770" },
                "roots": { "play": { "file_mode": "0644", "folder_mode": "0755", "group": 1000 } },
            },
        }))
        .unwrap()
    }

    /// Each group says how it stands, as saved, in a few words; a group whose facts haven't loaded says so.
    #[test]
    fn each_group_says_how_it_stands_at_a_glance() {
        let s = settings();
        let mut policy = StoragePolicy::default();
        policy.source_sets.systems.insert(
            "Redump/Sony - PlayStation".into(),
            SystemStorage {
                format: Some(StorageFormat::TorrentZip),
                ..Default::default()
            },
        );
        policy.play_libraries.systems.insert(
            "Redump/Sony - PlayStation".into(),
            SystemStorage {
                format: Some(StorageFormat::Chd),
                ..Default::default()
            },
        );
        policy.play_libraries.systems.insert(
            "No-Intro/Nintendo - Game Boy".into(),
            SystemStorage {
                single_copy: Some(true),
                ..Default::default()
            },
        );
        let facts = Facts {
            settings: Some(&s),
            policy: Some(&policy),
            roots: Some(3),
        };
        let shown: Vec<String> = Group::ALL.into_iter().map(|g| glance(g, facts)).collect();
        assert_eq!(
            shown,
            [
                "TorrentZip; 2 systems differ",
                "Checked every 360 minutes",
                "Default pace, 2 at once",
                "Redump on, MAME off",
                "1 folder",
                "Off",
                "Needs a secret",
                "3 roots",
                "Licences, and where selection comes from",
            ]
        );
        assert_eq!(glance(Group::Jobs, Facts::default()), "Loading…");
        assert_eq!(
            glance(
                Group::Storage,
                Facts {
                    policy: Some(&StoragePolicy::default()),
                    ..Facts::default()
                }
            ),
            "TorrentZip; no system differs"
        );
    }

    fn set(name: &str, dat: &str) -> SourceSetRecord {
        SourceSetRecord {
            dat: dat.into(),
            name: name.into(),
            ..crate::system_model::tests::set()
        }
    }

    /// A Storage Policy setting a System overrides lists that System by its DAT, its own value, whether that only
    /// keeps your default's value, and every Source Set of its DAT, which the override reaches.
    #[test]
    fn a_systems_override_lists_its_value_and_every_source_set_of_its_dat() {
        let disc = "Redump/Sony - PlayStation";
        let gb = "No-Intro/Nintendo - Game Boy";
        let mut policy = StoragePolicy::default();
        let scope = StorageScope::SourceSets;
        storage::set_own(
            &mut policy,
            scope,
            disc,
            storage::Setting::Format,
            Some(Value::Format(StorageFormat::TorrentZip)),
        );
        storage::set_own(
            &mut policy,
            scope,
            gb,
            storage::Setting::Format,
            Some(Value::Format(StorageFormat::TorrentZip)),
        );
        storage::set_own(
            &mut policy,
            scope,
            gb,
            storage::Setting::DeleteOriginals,
            Some(Value::On(true)),
        );
        let sets = [
            set("PlayStation", disc),
            set("Game Boy", gb),
            set("Game Boy (spare)", gb),
            set("NES", "No-Intro/Nintendo - NES"),
        ];
        let overrides = system_overrides(&policy, scope, storage::Setting::Format, &sets);
        assert_eq!(
            overrides,
            [
                SystemOverride {
                    system: gb.into(),
                    value: "TorrentZip",
                    kept: true,
                    source_sets: vec!["Game Boy".into(), "Game Boy (spare)".into()],
                },
                SystemOverride {
                    system: disc.into(),
                    value: "TorrentZip",
                    kept: false,
                    source_sets: vec!["PlayStation".into()],
                },
            ]
        );
        let deleting = system_overrides(&policy, scope, storage::Setting::DeleteOriginals, &sets);
        assert_eq!(deleting.len(), 1);
        assert_eq!((deleting[0].system.as_str(), deleting[0].value), (gb, "on"));
        assert!(
            system_overrides(
                &policy,
                StorageScope::PlayLibraries,
                storage::Setting::Format,
                &sets
            )
            .is_empty()
        );
        assert_eq!(
            differs_line(&policy, scope, storage::Setting::Format).as_deref(),
            Some("2 systems differ")
        );
        assert_eq!(
            differs_line(&policy, scope, storage::Setting::DeleteOriginals).as_deref(),
            Some("1 system differs")
        );
        assert_eq!(
            differs_line(
                &policy,
                StorageScope::PlayLibraries,
                storage::Setting::Format
            ),
            None
        );
        assert_eq!(overrides_line(2), "2 systems set their own.");
        assert_eq!(
            overrides_line(0),
            "No system sets its own. A system can set its own on its page."
        );
        assert_eq!(systems_with_own(&policy), 2);
    }

    /// The settings with a value per Root list the Roots that set their own: a Ceiling typed for a Root, and a Root's
    /// own permission policy.
    #[test]
    fn the_settings_per_root_list_the_roots_that_set_their_own() {
        let s = settings();
        let own: OwnCeilings = [(
            "play".to_owned(),
            crate::settings_model::RootOwn {
                readers: Some(3),
                read_mib_per_s: None,
                write_mib_per_s: Some(100),
            },
        )]
        .into();
        let draft = crate::settings_model::Draft::of(&s, &own);
        assert_eq!(
            ceiling_overrides(&s, &draft.ceilings),
            [RootOverride {
                root: "play".into(),
                value: "3 readers, writes 100 MiB/s".into(),
            }]
        );
        let mut cleared = draft.ceilings.clone();
        cleared.insert((Some("play".into()), CeilingField::Readers), String::new());
        cleared.insert(
            (Some("play".into()), CeilingField::WriteMibPerS),
            " ".into(),
        );
        assert!(ceiling_overrides(&s, &cleared).is_empty());
        assert_eq!(
            permission_overrides(&s.permissions),
            [RootOverride {
                root: "play".into(),
                value: "0644 files, 0755 folders, group 1000".into(),
            }]
        );
        assert_eq!(root_overrides_line(1), "1 root sets its own.");
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// `/settings/:group` opens the group; with no group, Storage. The old tabs land on the group holding their
    /// settings: Operations on Jobs, its calibration and pace as the setting in hand and its fetching on Fetching
    /// DATs; Unregistered on Roots, its list's keys in their scope; a System's old storage tab on your defaults.
    #[test]
    fn the_group_is_in_the_path_and_the_old_paths_redirect() {
        for group in Group::ALL {
            assert_eq!(Group::parse(group.slug()), Some(group));
            assert_eq!(landing(Some(group.slug()), &[], ""), None, "{group:?}");
        }
        assert_eq!(landing(None, &[], "").as_deref(), Some("/settings/storage"));
        assert_eq!(
            landing(Some("operations"), &[], "").as_deref(),
            Some("/settings/jobs")
        );
        assert_eq!(
            landing(Some("operations"), &pairs(&[("tab", "calibration")]), "").as_deref(),
            Some("/settings/jobs?setting=calibration")
        );
        assert_eq!(
            landing(Some("operations"), &[], "#job-pace").as_deref(),
            Some("/settings/jobs?setting=pace")
        );
        assert_eq!(
            landing(Some("operations"), &[], "#fetching").as_deref(),
            Some("/settings/fetching-dats")
        );
        // Every field the old Operations page linked to by its anchor lands in hand, in its group now.
        for (anchor, to) in [
            ("#check-every", "/settings/source-sets?setting=check-every"),
            ("#audits-keep", "/settings/source-sets?setting=audits-kept"),
            (
                "#selections-keep",
                "/settings/source-sets?setting=selections-kept",
            ),
            (
                "#source-set-template",
                "/settings/source-sets?setting=source-set-path",
            ),
            (
                "#library-folder-template",
                "/settings/source-sets?setting=library-folder-path",
            ),
            (
                "#max-dictionary",
                "/settings/jobs?setting=archive-dictionary",
            ),
            ("#calibration-title", "/settings/jobs?setting=calibration"),
            ("#chd-seconds", "/settings/storage?setting=chd-time-limits"),
            ("#chd-per-gib", "/settings/storage?setting=chd-time-limits"),
            ("#romm-url", "/settings/romm?setting=romm-address"),
            ("#romm-token", "/settings/romm?setting=romm-token"),
            ("#romm-root", "/settings/romm?setting=romm-root"),
            (
                "#webhook-url",
                "/settings/notifications?setting=webhook-url",
            ),
            (
                "#webhook-secret",
                "/settings/notifications?setting=signing-secret",
            ),
            (
                "#workbench-url",
                "/settings/notifications?setting=workbench-address",
            ),
        ] {
            assert_eq!(
                landing(Some("operations"), &[], anchor).as_deref(),
                Some(to),
                "{anchor}"
            );
        }
        // The old ceilings table named each row's field by its Root, or `host`.
        for anchor in [
            "#ceiling-host-Hashers",
            "#ceiling-host-HostReaders",
            "#ceiling-sets-Readers",
            "#ceiling-my-root-WriteMibPerS",
        ] {
            assert_eq!(
                landing(Some("operations"), &[], anchor).as_deref(),
                Some("/settings/jobs?setting=ceilings"),
                "{anchor}"
            );
        }
        // The old storage policy's fields, on its global tab (`g-`) and on a system's tab (`s-`, with `?tab=`), land
        // on your default of that setting.
        let tab = pairs(&[("tab", "No-Intro/Nintendo - Game Boy")]);
        for (anchor, on_tab, setting) in [
            ("#g-source_sets-format", false, "source-set-format"),
            ("#g-play_libraries-format", false, "library-format"),
            ("#g-source_sets-set-layout", false, "set-layout"),
            ("#g-play_libraries-layout", false, "disc-layout"),
            ("#s-source_sets-format", true, "source-set-format"),
            ("#s-play_libraries-format", true, "library-format"),
            ("#s-source_sets-delete", true, "source-set-delete-originals"),
            ("#s-play_libraries-delete", true, "library-delete-originals"),
            ("#s-play_libraries-layout", true, "disc-layout"),
            ("#s-source_sets-set-layout", true, "set-layout"),
            ("#s-play_libraries-single-copy", true, "single-copy"),
            ("#s-play_libraries-place-converted", true, "place-converted"),
        ] {
            let query: &[(String, String)] = if on_tab { &tab } else { &[] };
            assert_eq!(
                landing(Some("storage"), query, anchor),
                Some(format!("/settings/storage?setting={setting}")),
                "{anchor}"
            );
        }
        assert_eq!(
            landing(Some("storage"), &pairs(&[("setting", "sbi")]), ""),
            None,
            "a link to the group now stays"
        );
        assert_eq!(
            landing(
                Some("unregistered"),
                &pairs(&[("row", "source_set-4"), ("q", "nes")]),
                ""
            )
            .as_deref(),
            Some(
                "/settings/roots?unregistered-row=source_set-4&unregistered-q=nes&setting=unregistered"
            )
        );
        assert_eq!(
            landing(
                Some("storage"),
                &pairs(&[("tab", "Redump/Sony - PlayStation")]),
                ""
            )
            .as_deref(),
            Some("/settings/storage")
        );
        assert_eq!(
            landing(
                Some("roots"),
                &pairs(&[("row", "sets")]),
                "#permission-policy"
            )
            .as_deref(),
            Some("/settings/roots?row=sets&setting=permission-policy")
        );
        assert_eq!(landing(Some("roots"), &pairs(&[("row", "sets")]), ""), None);
        assert_eq!(
            landing(Some("nowhere"), &[], "").as_deref(),
            Some("/settings/storage")
        );
        assert_eq!(
            entry_href(Entry::Calibration),
            "/settings/jobs?setting=calibration"
        );
    }

    /// The setting in hand is the URL's when the group holds it, else the group's first.
    #[test]
    fn the_setting_in_hand_is_the_urls_when_the_group_holds_it() {
        assert_eq!(
            in_hand(Group::Jobs, Some("calibration")),
            Entry::Calibration
        );
        assert_eq!(in_hand(Group::Jobs, Some("sbi")), Entry::Pace);
        assert_eq!(in_hand(Group::Jobs, None), Entry::Pace);
        assert_eq!(
            in_hand(Group::Storage, Some("nonsense")),
            Entry::SourceSetFormat
        );
    }

    /// Each setting you changed counts once, whichever group holds it: a typed value that only gains spaces doesn't,
    /// a write-only secret you replace does, and so do a storage default and a System's own value you reset.
    #[test]
    fn each_unsaved_change_counts_once_by_its_setting() {
        let s = settings();
        let mut draft = Draft::of(&s, &OwnCeilings::new());
        let policy = StoragePolicy::default();
        assert!(changed(&s, &OwnCeilings::new(), &draft, &policy, &policy).is_empty());
        draft.audits_keep = " 20 ".into();
        assert!(changed(&s, &OwnCeilings::new(), &draft, &policy, &policy).is_empty());
        draft.audits_keep = "30".into();
        draft.romm_token = SecretUpdate::Set("t".into());
        draft.permissions.root_mut("sets").file_mode = "0600".into();
        let mut saved_policy = policy.clone();
        storage::set_own(
            &mut saved_policy,
            StorageScope::PlayLibraries,
            "Redump/Sony - PlayStation",
            storage::Setting::Sbi,
            Some(Value::On(true)),
        );
        let mut drafted = saved_policy.clone();
        drafted.source_sets.format = StorageFormat::Loose;
        storage::set_own(
            &mut drafted,
            StorageScope::PlayLibraries,
            "Redump/Sony - PlayStation",
            storage::Setting::Sbi,
            None,
        );
        let touched: Vec<Entry> = changed(&s, &OwnCeilings::new(), &draft, &saved_policy, &drafted)
            .into_iter()
            .collect();
        assert_eq!(
            touched,
            [
                Entry::SourceSetFormat,
                Entry::Sbi,
                Entry::AuditsKept,
                Entry::RommToken,
                Entry::PermissionPolicy
            ]
        );
        assert_eq!(unsaved_line(touched.len()), "5 unsaved changes");
        assert_eq!(unsaved_line(0), "No unsaved changes");
    }
}
