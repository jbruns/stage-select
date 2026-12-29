//! The settings stored with `/settings` as the Operator edits them on the Settings page: a draft of every field, as typed, turned into the change
//! `PATCH /settings` takes. Only the sections that changed are sent, so a save never touches a section someone else
//! changed meanwhile, and the webhook's URL and secret and the RomM token are sent only when replaced or cleared.

use std::collections::BTreeMap;

use stage_select_api::paths::PathTemplate;
use stage_select_api::romm::{RommCheck, RommPlatform, RommUpdate, TESTED_RELEASES};
use stage_select_api::settings::{
    ArchiveLimits, Ceiling, CeilingSource, CeilingsUpdate, DVD_IMAGE_LIMIT, FetchSettings,
    IngestCadence, JobsView, LARGE_CHD_HUNKS, LARGE_CHD_MIB, NotifyEvent, NotifyUpdate, Pace,
    PathTemplates, Retention, RootCeilingsUpdate, SecretUpdate, SettingsUpdate, SettingsView,
    SourceSetChecks,
};

use crate::parts::status::Tone;
use crate::permissions_model::PolicyDrafts;

/// An Ingest Folder's cadence as typed: an empty `scan_every_minutes` scans only when asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CadenceDraft {
    pub settle_secs: String,
    pub scan_every_minutes: String,
}

/// One Ceiling the workbench shows: five of the Host's, and three of each Root's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CeilingField {
    Concurrent,
    Hashers,
    /// The readers of each Root that sets none of its own.
    HostReaders,
    ArchiveWorkers,
    /// Large CHDs in the making at once, across every Job.
    LargeChds,
    Readers,
    ReadMibPerS,
    WriteMibPerS,
}

impl CeilingField {
    pub const HOST: [CeilingField; 5] = [
        CeilingField::Concurrent,
        CeilingField::Hashers,
        CeilingField::HostReaders,
        CeilingField::ArchiveWorkers,
        CeilingField::LargeChds,
    ];
    pub const ROOT: [CeilingField; 3] = [
        CeilingField::Readers,
        CeilingField::ReadMibPerS,
        CeilingField::WriteMibPerS,
    ];

    /// Its row's name.
    pub fn label(self) -> &'static str {
        match self {
            CeilingField::Concurrent => "Jobs at once",
            CeilingField::Hashers => "Hash workers",
            CeilingField::HostReaders => "Readers on each root without its own",
            CeilingField::ArchiveWorkers => "Archive workers",
            CeilingField::LargeChds => "Large CHDs at once",
            CeilingField::Readers => "Readers",
            CeilingField::ReadMibPerS => "Reads, MiB/s",
            CeilingField::WriteMibPerS => "Writes, MiB/s",
        }
    }

    /// Whether it is a byte rate, which `unthrottled` lifts, rather than a worker count.
    pub fn is_rate(self) -> bool {
        matches!(self, CeilingField::ReadMibPerS | CeilingField::WriteMibPerS)
    }

    /// Whether a calibration measures it, so that its row shows the curve and whether that is stale.
    pub fn calibrated(self) -> bool {
        matches!(
            self,
            CeilingField::Hashers | CeilingField::Readers | CeilingField::ReadMibPerS
        )
    }
}

/// A Ceiling's place: the Host's when `root` is none, else that Root's.
pub type CeilingKey = (Option<String>, CeilingField);

/// The Ceiling at `key` in `jobs`, if the Host or that Root has it.
pub fn ceiling<'a>(jobs: &'a JobsView, (root, field): &CeilingKey) -> Option<&'a Ceiling> {
    match root {
        None => match field {
            CeilingField::Concurrent => Some(&jobs.host.concurrent),
            CeilingField::Hashers => Some(&jobs.host.hashers),
            CeilingField::HostReaders => Some(&jobs.host.readers),
            CeilingField::ArchiveWorkers => Some(&jobs.host.archive_workers),
            CeilingField::LargeChds => Some(&jobs.host.large_chds),
            _ => None,
        },
        Some(root) => {
            let r = jobs.roots.iter().find(|r| r.root == *root)?;
            match field {
                CeilingField::Readers => Some(&r.readers),
                CeilingField::ReadMibPerS => Some(&r.read_mib_per_s),
                CeilingField::WriteMibPerS => Some(&r.write_mib_per_s),
                _ => None,
            }
        }
    }
}

/// A Root's own Ceilings, as `/roots` has them: in the settings, a Root's readers are also what it inherits from the
/// Host, so the settings alone can't say which are its own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RootOwn {
    pub readers: Option<u64>,
    pub read_mib_per_s: Option<u64>,
    pub write_mib_per_s: Option<u64>,
}

impl RootOwn {
    fn of(self, field: CeilingField) -> Option<u64> {
        match field {
            CeilingField::Readers => self.readers,
            CeilingField::ReadMibPerS => self.read_mib_per_s,
            CeilingField::WriteMibPerS => self.write_mib_per_s,
            _ => None,
        }
    }
}

/// Each Root's own Ceilings, by name.
pub type OwnCeilings = BTreeMap<String, RootOwn>;

/// The own Ceilings of each of `roots`.
pub fn own_ceilings(roots: &[stage_select_api::roots::Root]) -> OwnCeilings {
    roots
        .iter()
        .map(|r| {
            (
                r.name.clone(),
                RootOwn {
                    readers: r.readers,
                    read_mib_per_s: r.read_mib_per_s,
                    write_mib_per_s: r.write_mib_per_s,
                },
            )
        })
        .collect()
}

/// The value saved for `key`: the Host's from the settings, a Root's from `own`.
fn saved_ceiling(jobs: &JobsView, own: &OwnCeilings, key: &CeilingKey) -> Option<u64> {
    match key {
        (None, _) => ceiling(jobs, key).and_then(|c| c.yours),
        (Some(root), field) => own.get(root).and_then(|o| o.of(*field)),
    }
}

/// Every Ceiling in `jobs`, the Host's first, then each Root's by name.
pub fn ceiling_keys(jobs: &JobsView) -> Vec<CeilingKey> {
    let mut keys: Vec<CeilingKey> = CeilingField::HOST.map(|f| (None, f)).into();
    for root in &jobs.roots {
        keys.extend(CeilingField::ROOT.map(|f| (Some(root.root.clone()), f)));
    }
    keys
}

/// What `pace` makes of a Ceiling of `ceiling`: its share of workers, or of a byte rate, which `unthrottled` lifts.
pub fn at_pace(pace: Pace, field: CeilingField, ceiling: Option<u64>) -> String {
    if field.is_rate() {
        return match pace.rate(ceiling) {
            Some(rate) => rate.to_string(),
            None => "No limit".into(),
        };
    }
    match ceiling {
        Some(c) => pace
            .of(usize::try_from(c).unwrap_or(usize::MAX))
            .to_string(),
        None => "–".into(),
    }
}

/// A Ceiling's measured curve, as its row shows it: a read rate's is its readers', shown on their row.
pub fn ceiling_curve(
    field: CeilingField,
    curve: &[stage_select_api::calibration::CurvePoint],
) -> Option<String> {
    (field != CeilingField::ReadMibPerS && !curve.is_empty())
        .then(|| crate::calibration_model::curve(curve))
}

/// Where a Ceiling's value comes from, as its source column says it.
pub fn source_label(source: Option<CeilingSource>) -> &'static str {
    match source {
        Some(CeilingSource::Yours) => "yours",
        Some(CeilingSource::Calibration) => "calibration",
        Some(CeilingSource::Cpus) => "CPU count",
        Some(CeilingSource::Default) => "default",
        None => "none",
    }
}

/// Every setting stored with `/settings`, as typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub pace: Pace,
    /// Your own value of each Ceiling as typed, empty for none.
    pub ceilings: BTreeMap<CeilingKey, String>,
    /// The largest 7z dictionary an archive may declare, in MiB.
    pub max_dictionary_mib: String,
    pub audits_keep: String,
    pub selections_keep: String,
    pub source_set_template: String,
    pub library_folder_template: String,
    pub check_every_minutes: String,
    pub fetch: FetchSettings,
    pub ingest_folders: BTreeMap<String, CadenceDraft>,
    pub url: SecretUpdate,
    pub secret: SecretUpdate,
    pub events: Vec<NotifyEvent>,
    pub workbench_url: String,
    pub romm_enabled: bool,
    pub romm_base_url: String,
    pub romm_token: SecretUpdate,
    /// The Root RomM's library is in, or empty for none.
    pub romm_root: String,
    /// The permission policy, for every root and each root's own.
    pub permissions: PolicyDrafts,
}

/// What the editor does with the settings fetched again while it shows `saved`, with your unsaved changes when
/// `dirty`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refreshed {
    /// Nothing changed.
    Same,
    /// Show them. Your draft is replaced only when you have no unsaved changes: with them, only what you can't edit
    /// changed, such as a calibration's measurements and the ceilings in force, so your changes stay.
    Show,
    /// Someone changed something you can edit: kept aside until you save or discard yours.
    Newer,
}

pub fn refreshed(
    saved: &SettingsView,
    now: &SettingsView,
    own: &OwnCeilings,
    dirty: bool,
) -> Refreshed {
    if saved == now {
        Refreshed::Same
    } else if !dirty || Draft::of(saved, own) == Draft::of(now, own) {
        Refreshed::Show
    } else {
        Refreshed::Newer
    }
}

impl Draft {
    /// The settings as saved, untouched, with each Root's own Ceilings from `own`.
    pub fn of(saved: &SettingsView, own: &OwnCeilings) -> Draft {
        Draft {
            pace: saved.jobs.pace,
            ceilings: ceiling_keys(&saved.jobs)
                .into_iter()
                .map(|key| {
                    let yours = saved_ceiling(&saved.jobs, own, &key);
                    (key, yours.map(|v| v.to_string()).unwrap_or_default())
                })
                .collect(),
            max_dictionary_mib: saved.archive.max_dictionary_mib.to_string(),
            audits_keep: saved.retention.audits_keep.to_string(),
            selections_keep: saved.retention.selections_keep.to_string(),
            source_set_template: saved.path_templates.source_set.as_str().to_owned(),
            library_folder_template: saved.path_templates.library_folder.as_str().to_owned(),
            check_every_minutes: saved.source_sets.check_every_minutes.to_string(),
            fetch: saved.fetch,
            ingest_folders: saved
                .ingest_folders
                .iter()
                .map(|(root, c)| {
                    (
                        root.clone(),
                        CadenceDraft {
                            settle_secs: c.settle_secs.to_string(),
                            scan_every_minutes: c
                                .scan_every_minutes
                                .map(|m| m.to_string())
                                .unwrap_or_default(),
                        },
                    )
                })
                .collect(),
            url: SecretUpdate::Keep,
            secret: SecretUpdate::Keep,
            events: saved.notify.events.clone(),
            workbench_url: saved.notify.workbench_url.clone().unwrap_or_default(),
            romm_enabled: saved.romm.enabled,
            romm_base_url: saved.romm.base_url.clone().unwrap_or_default(),
            romm_token: SecretUpdate::Keep,
            romm_root: saved.romm.root.clone().unwrap_or_default(),
            permissions: PolicyDrafts::of(&saved.permissions),
        }
    }

    /// Turns `event` on or off, keeping the events in their usual order.
    pub fn set_event(&mut self, event: NotifyEvent, on: bool) {
        self.events.retain(|e| *e != event);
        if on {
            self.events.push(event);
        }
        self.events
            .sort_by_key(|e| NotifyEvent::ALL.iter().position(|a| a == e));
    }

    /// Clears your value of every Ceiling a calibration measured, so that the measurement applies.
    pub fn use_measured(&mut self, jobs: &JobsView) {
        for (key, text) in &mut self.ceilings {
            if ceiling(jobs, key).is_some_and(|c| c.measured.is_some()) {
                text.clear();
            }
        }
    }

    /// Clears your value of every Ceiling, so that each falls back to the calibration or the CPU count.
    pub fn reset_ceilings(&mut self, jobs: &JobsView) {
        for (key, text) in &mut self.ceilings {
            if ceiling(jobs, key).is_some() {
                text.clear();
            }
        }
    }

    /// Your Ceilings as `PATCH /settings` takes them, when any differs from those saved: the Host's whole, as the
    /// API replaces them, and only each Root whose own changed, with all of its own (none clears them), as the API
    /// keeps a Root left out.
    fn ceilings_update(
        &self,
        jobs: &JobsView,
        own: &OwnCeilings,
    ) -> Result<Option<CeilingsUpdate>, String> {
        let mut update = CeilingsUpdate::default();
        let mut changed = false;
        let mut roots: BTreeMap<String, (bool, RootCeilingsUpdate)> = BTreeMap::new();
        for (key, text) in &self.ceilings {
            if ceiling(jobs, key).is_none() {
                continue;
            }
            let value: Option<u64> = match text.trim() {
                "" => None,
                text => Some(whole(&ceiling_name(key), text)?),
            };
            let differs = value != saved_ceiling(jobs, own, key);
            let value = value.map(serde_json::Value::from);
            match key {
                (None, field) => {
                    changed |= differs;
                    match field {
                        CeilingField::Concurrent => update.host.concurrent = value,
                        CeilingField::Hashers => update.host.hashers = value,
                        CeilingField::HostReaders => update.host.readers = value,
                        CeilingField::ArchiveWorkers => update.host.archive_workers = value,
                        CeilingField::LargeChds => update.host.large_chds = value,
                        _ => {}
                    }
                }
                (Some(root), field) => {
                    let (root_changed, r) = roots.entry(root.clone()).or_default();
                    *root_changed |= differs;
                    match field {
                        CeilingField::Readers => r.readers = value,
                        CeilingField::ReadMibPerS => r.read_mib_per_s = value,
                        CeilingField::WriteMibPerS => r.write_mib_per_s = value,
                        _ => {}
                    }
                }
            }
        }
        for (root, (root_changed, r)) in roots {
            if root_changed {
                changed = true;
                update.roots.insert(root, r);
            }
        }
        Ok(changed.then_some(update))
    }

    /// The change that saves this draft over `saved`: only the sections that differ. A field that isn't a whole
    /// number, or a template that doesn't parse, refuses the save and says which.
    pub fn update(
        &self,
        saved: &SettingsView,
        own: &OwnCeilings,
    ) -> Result<SettingsUpdate, String> {
        let archive = ArchiveLimits {
            max_dictionary_mib: whole("The largest 7z dictionary", &self.max_dictionary_mib)?,
        };
        let retention = Retention {
            audits_keep: whole("Audits kept", &self.audits_keep)?,
            selections_keep: whole("Selections kept", &self.selections_keep)?,
        };
        let path_templates = PathTemplates {
            source_set: template("The source set path template", &self.source_set_template)?,
            library_folder: template(
                "The library folder path template",
                &self.library_folder_template,
            )?,
        };
        let source_sets = SourceSetChecks {
            check_every_minutes: whole("Check for changes every", &self.check_every_minutes)?,
        };
        let mut ingest_folders = BTreeMap::new();
        for (root, draft) in &self.ingest_folders {
            let cadence = IngestCadence {
                settle_secs: whole(&format!("{root}: settle after"), &draft.settle_secs)?,
                scan_every_minutes: match draft.scan_every_minutes.trim() {
                    "" => None,
                    every => Some(whole(&format!("{root}: scan every"), every)?),
                },
            };
            if saved.ingest_folders.get(root) != Some(&cadence) {
                ingest_folders.insert(root.clone(), cadence);
            }
        }
        let workbench_url = Some(self.workbench_url.trim().trim_end_matches('/'))
            .filter(|u| !u.is_empty())
            .map(str::to_owned);
        let notify = NotifyUpdate {
            url: self.url.clone(),
            secret: self.secret.clone(),
            events: self.events.clone(),
            workbench_url,
        };
        let notify_changed = notify.url != SecretUpdate::Keep
            || notify.secret != SecretUpdate::Keep
            || notify.events != saved.notify.events
            || notify.workbench_url != saved.notify.workbench_url;
        let romm = RommUpdate {
            enabled: self.romm_enabled,
            base_url: Some(self.romm_base_url.trim().trim_end_matches('/'))
                .filter(|u| !u.is_empty())
                .map(str::to_owned),
            token: self.romm_token.clone(),
            root: Some(self.romm_root.trim())
                .filter(|r| !r.is_empty())
                .map(str::to_owned),
        };
        let shown: Vec<String> = saved.jobs.roots.iter().map(|r| r.root.clone()).collect();
        let permissions = self.permissions.read(&shown)?;
        let romm_changed = romm.token != SecretUpdate::Keep
            || romm.enabled != saved.romm.enabled
            || romm.base_url != saved.romm.base_url
            || romm.root != saved.romm.root;
        Ok(SettingsUpdate {
            pace: (self.pace != saved.jobs.pace).then_some(self.pace),
            ceilings: self.ceilings_update(&saved.jobs, own)?,
            archive: (archive != saved.archive).then_some(archive),
            retention: (retention != saved.retention).then_some(retention),
            path_templates: (path_templates != saved.path_templates).then_some(path_templates),
            source_sets: (source_sets != saved.source_sets).then_some(source_sets),
            fetch: (self.fetch != saved.fetch).then_some(self.fetch),
            ingest_folders: (!ingest_folders.is_empty()).then_some(ingest_folders),
            notify: notify_changed.then_some(notify),
            romm: romm_changed.then_some(romm),
            permissions: (permissions != saved.permissions).then_some(permissions),
        })
    }
}

/// What saving deletes in RomM when it turns RomM off or changes its address.
pub const ROMM_RELEASES: &str = "Saving turns RomM off or changes its address, so it deletes the Additions collection \
     Stage Select keeps in RomM. Nothing else in RomM is removed.";

/// Whether saving `draft` deletes the Additions collection Stage Select keeps in RomM: RomM was on, and the draft
/// turns it off, by its switch or by leaving out its address, token or root, or changes its address. Saying so
/// whether or not a collection was made yet is what the workbench can know.
pub fn romm_releases(
    saved: &stage_select_api::romm::RommView,
    draft: &Draft,
) -> Option<&'static str> {
    let address = |a: &str| a.trim().trim_end_matches('/').to_owned();
    let was_on =
        saved.enabled && saved.base_url.is_some() && saved.token_set && saved.root.is_some();
    let now_url = Some(address(&draft.romm_base_url)).filter(|a| !a.is_empty());
    let token = match draft.romm_token {
        SecretUpdate::Keep => saved.token_set,
        SecretUpdate::Set(ref t) => !t.trim().is_empty(),
        SecretUpdate::Clear => false,
    };
    let now_on =
        draft.romm_enabled && now_url.is_some() && token && !draft.romm_root.trim().is_empty();
    let moved = now_url != saved.base_url.as_deref().map(address);
    (was_on && (!now_on || moved)).then_some(ROMM_RELEASES)
}

/// The most a 7z holds beside its dictionary while it decodes: its header's entries and names, its decoder's tables
/// and its buffers, as measured (docs/memory.md).
const BESIDE_DICTIONARY_MIB: u64 = 24;
/// The most a 7z holds while its header is read, before its dictionary is allocated: under a dictionary of less than
/// 8 MiB, the larger.
const HEADER_FLOOR_MIB: u64 = 32;

/// What the archive workers may cost in memory with `draft`'s largest dictionary: the archive workers Ceiling times a
/// 7z's dictionary and what it holds beside it, or the most its header takes where that is more, with the workers you
/// typed or else those in `jobs`. None while either isn't a whole number. Making a CHD takes no archive worker
/// (ADR 0013).
pub fn archive_memory(jobs: &JobsView, draft: &Draft) -> Option<String> {
    let mib: u64 = draft.max_dictionary_mib.trim().parse().ok()?;
    let workers: u64 = match draft
        .ceilings
        .get(&(None, CeilingField::ArchiveWorkers))
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
    {
        Some(typed) => typed.parse().ok()?,
        None => jobs.host.archive_workers.ceiling?,
    };
    let beside = mib.saturating_add(BESIDE_DICTIONARY_MIB);
    let total = workers.saturating_mul(beside.max(HEADER_FLOOR_MIB));
    let amount = if total >= 1024 && total.is_multiple_of(1024) {
        format!("{} GiB", total / 1024)
    } else if total >= 1024 {
        format!("{:.1} GiB", total as f64 / 1024.0)
    } else {
        format!("{total} MiB")
    };
    let noun = if workers == 1 { "worker" } else { "workers" };
    let per_7z = if beside < HEADER_FLOOR_MIB {
        format!("{HEADER_FLOOR_MIB} MiB for a 7z, the most reading its header takes")
    } else {
        format!("({mib} MiB + {BESIDE_DICTIONARY_MIB} MiB for its header and decoder) for a 7z")
    };
    Some(format!(
        "Up to about {amount} of memory: {workers} archive {noun} × {per_7z}."
    ))
}

/// What the large CHDs in the making at once may cost, with the number you typed or else the one in `jobs`: the memory
/// each holds at most, and that they compress on the hash workers. None while the number isn't a whole one.
pub fn large_chd_note(jobs: &JobsView, draft: &Draft) -> Option<String> {
    let chds: u64 = match draft
        .ceilings
        .get(&(None, CeilingField::LargeChds))
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
    {
        Some(typed) => typed.parse().ok()?,
        None => jobs.host.large_chds.ceiling?,
    };
    let each = format!(
        "Each large CHD in the making holds up to {LARGE_CHD_MIB} MiB of memory, measured for a {} GiB DVD image, the largest a build makes a CHD of, and less for a smaller disc",
        DVD_IMAGE_LIMIT >> 30
    );
    let memory = if chds == 1 {
        format!("{each}.")
    } else {
        let total = chds.saturating_mul(LARGE_CHD_MIB);
        let amount = if total >= 1024 {
            format!("{:.1} GiB", total as f64 / 1024.0)
        } else {
            format!("{total} MiB")
        };
        format!("{each}: {chds} at once, up to about {amount}.")
    };
    Some(format!(
        "{memory} Each hash worker compressing one holds about 2.5 MiB more. Memory needs rise with each one you add. CPU needs rise too: each compresses on the hash workers, so more at once add no threads beyond them but compete with audits and other builds for them. A DVD image of {} GiB or less, and any CD or GD-ROM, never waits for a turn.",
        LARGE_CHD_HUNKS * 4096 / (1 << 30)
    ))
}

fn ceiling_name((root, field): &CeilingKey) -> String {
    match root {
        None => field.label().to_owned(),
        Some(root) => format!("{root}: {}", field.label()),
    }
}

fn whole<T: std::str::FromStr>(what: &str, text: &str) -> Result<T, String> {
    text.trim()
        .parse()
        .map_err(|_| format!("{what}: enter a whole number."))
}

fn template(what: &str, text: &str) -> Result<PathTemplate, String> {
    PathTemplate::parse(text.trim()).map_err(|e| format!("{what}: {e}"))
}

/// What a secret's control says: whether it is set, and what saving will do to it.
pub fn secret_state(set: bool, update: &SecretUpdate) -> &'static str {
    match (update, set) {
        (SecretUpdate::Set(_), true) => "Set; replaced when you save",
        (SecretUpdate::Set(_), false) => "Not set; set when you save",
        (SecretUpdate::Clear, true) => "Set; cleared when you save",
        (SecretUpdate::Clear, false) | (SecretUpdate::Keep, false) => "Not set",
        (SecretUpdate::Keep, true) => "Set",
    }
}

/// What a test of the RomM connection found, a line each, in the tone it deserves: the release, the user the token
/// signs in as, its scopes, and what stopped the test if anything did.
pub fn romm_check_lines(check: &RommCheck) -> Vec<(Tone, String)> {
    let mut lines = Vec::new();
    if let Some(version) = &check.version {
        lines.push(if check.version_tested {
            (Tone::Good, format!("RomM {version}, a tested release."))
        } else {
            (
                Tone::Review,
                format!(
                    "RomM {version}, a release not yet tested: stage-select is tested with RomM \
                     {TESTED_RELEASES}."
                ),
            )
        });
    }
    if check.failure.is_none() {
        lines.push(match &check.user {
            Some(user) if user.admin => (
                Tone::Review,
                format!(
                    "Signed in as {}, an admin: a user with only the scopes stage-select needs is safer.",
                    user.username
                ),
            ),
            Some(user) => (Tone::Good, format!("Signed in as {}.", user.username)),
            None => (
                Tone::Neutral,
                "Add the me.read scope to your token to see which user it signs in as.".into(),
            ),
        });
        lines.extend(check.missing_scopes.iter().map(|scope| {
            (
                Tone::Failed,
                format!("Your token is missing the {scope} scope."),
            )
        }));
        if check.missing_scopes.is_empty() {
            lines.push((
                Tone::Good,
                "Your token has every scope stage-select needs.".into(),
            ));
        }
    }
    if let Some(failure) = &check.failure {
        lines.push((Tone::Failed, failure.clone()));
    }
    lines
}

/// The RomM platform a library folder maps to, terse for its cell, and why it maps to none for its tooltip.
pub fn romm_platform_label(platform: &RommPlatform) -> (String, Option<&'static str>) {
    let none = |why| ("No platform".to_owned(), Some(why));
    match platform {
        RommPlatform::Mapped { fs_slug } => (fs_slug.clone(), None),
        RommPlatform::NoRoot => {
            none("Choose the root RomM's library is in to map your library folders.")
        }
        RommPlatform::OutsideRoot => {
            none("This library folder is outside the root RomM's library is in.")
        }
        RommPlatform::Nested => {
            none("RomM sees only the folders directly in its library; this one is nested deeper.")
        }
        RommPlatform::IsRoot => {
            none("This library folder is RomM's whole library, not a platform folder in it.")
        }
        RommPlatform::Unresolved => {
            none("This library folder or the root RomM's library is in can't be found on disk.")
        }
    }
}

/// How `pace` reads.
pub fn pace_label(pace: Pace) -> &'static str {
    match pace {
        Pace::Gentle => "Gentle: a quarter of each ceiling",
        Pace::Default => "Default: half of each ceiling",
        Pace::Unthrottled => "Unthrottled: every ceiling in full",
    }
}

#[cfg(test)]
mod tests {
    use stage_select_api::romm::{RommUser, RommView};
    use stage_select_api::settings::{
        HostCeilings, HostCeilingsUpdate, NotifyView, RootCeilings, RootCeilingsUpdate,
    };

    use super::*;

    fn of(ceiling: u64, source: CeilingSource) -> Ceiling {
        Ceiling {
            ceiling: Some(ceiling),
            in_force: Some(Pace::Default.of(ceiling as usize) as u64),
            source: Some(source),
            yours: (source == CeilingSource::Yours).then_some(ceiling),
            measured: None,
        }
    }

    fn none() -> Ceiling {
        Ceiling {
            ceiling: None,
            in_force: None,
            source: None,
            yours: None,
            measured: None,
        }
    }

    /// The Roots' own Ceilings as `/roots` has them: `sets` sets none.
    fn own() -> OwnCeilings {
        [("sets".to_owned(), RootOwn::default())].into()
    }

    /// Saving deletes the Additions collection Stage Select keeps in RomM when it turns RomM off, whether by the switch
    /// or by clearing what RomM needs, or changes its address; never while RomM was off or stays on at its address.
    #[test]
    fn saving_says_when_it_deletes_romms_additions_collection() {
        let mut on = saved();
        on.romm.enabled = true;
        let own = own();
        let draft = Draft::of(&on, &own);
        assert_eq!(romm_releases(&on.romm, &draft), None);
        let releases = Some(ROMM_RELEASES);
        let mut off = draft.clone();
        off.romm_enabled = false;
        assert_eq!(romm_releases(&on.romm, &off), releases);
        let mut moved = draft.clone();
        moved.romm_base_url = "http://other.example:8080".into();
        moved.romm_token = SecretUpdate::Set("t".into());
        assert_eq!(romm_releases(&on.romm, &moved), releases);
        let mut slash = draft.clone();
        slash.romm_base_url = "http://romm.example:8080/ ".into();
        assert_eq!(romm_releases(&on.romm, &slash), None, "the same address");
        let mut no_token = draft.clone();
        no_token.romm_token = SecretUpdate::Clear;
        assert_eq!(romm_releases(&on.romm, &no_token), releases);
        let mut no_root = draft.clone();
        no_root.romm_root = " ".into();
        assert_eq!(romm_releases(&on.romm, &no_root), releases);
        let was_off = saved();
        assert_eq!(romm_releases(&was_off.romm, &off), None);
    }

    /// Two Roots inheriting the Host's 8 readers, and `play` writing at its own 100 MiB/s.
    fn inheriting() -> (SettingsView, OwnCeilings) {
        let mut saved = saved();
        saved.jobs.host.readers = of(8, CeilingSource::Yours);
        let root = |name: &str, write: Ceiling| RootCeilings {
            root: name.into(),
            readers: of(8, CeilingSource::Yours),
            read_mib_per_s: none(),
            write_mib_per_s: write,
            observed_write_mib_per_s: None,
        };
        saved.jobs.roots = vec![
            root("play", of(100, CeilingSource::Yours)),
            root("sets", none()),
        ];
        let own = [
            (
                "play".to_owned(),
                RootOwn {
                    write_mib_per_s: Some(100),
                    ..RootOwn::default()
                },
            ),
            ("sets".to_owned(), RootOwn::default()),
        ]
        .into();
        (saved, own)
    }

    /// A Root's readers in the settings are what it inherits from the Host too; the draft holds only its own, so
    /// saving one Root's Ceiling never turns the Host's readers into every Root's own.
    #[test]
    fn a_root_inheriting_the_hosts_readers_keeps_inheriting_them_after_a_save() {
        let (saved, own) = inheriting();
        let mut draft = Draft::of(&saved, &own);
        assert_eq!(
            draft.ceilings[&(Some("sets".into()), CeilingField::Readers)],
            ""
        );
        assert_eq!(
            draft.ceilings[&(Some("play".into()), CeilingField::Readers)],
            ""
        );
        assert_eq!(draft.update(&saved, &own), Ok(SettingsUpdate::default()));
        draft.ceilings.insert(
            (Some("sets".into()), CeilingField::WriteMibPerS),
            "50".into(),
        );
        assert_eq!(
            draft.update(&saved, &own).unwrap().ceilings,
            Some(CeilingsUpdate {
                host: HostCeilingsUpdate {
                    hashers: Some(12.into()),
                    readers: Some(8.into()),
                    ..Default::default()
                },
                roots: [(
                    "sets".to_owned(),
                    RootCeilingsUpdate {
                        write_mib_per_s: Some(50.into()),
                        ..Default::default()
                    }
                )]
                .into(),
            }),
            "only the Root that changed is sent, and its readers stay inherited"
        );
    }

    /// Clearing a Root's last Ceiling sends the Root with none, which the API saves as none: a Root left out keeps
    /// its own.
    #[test]
    fn resetting_a_roots_last_ceiling_sends_it_with_none() {
        let (saved, own) = inheriting();
        let mut draft = Draft::of(&saved, &own);
        draft.ceilings.insert(
            (Some("play".into()), CeilingField::WriteMibPerS),
            String::new(),
        );
        assert_eq!(
            draft
                .update(&saved, &own)
                .unwrap()
                .ceilings
                .map(|c| c.roots),
            Some([("play".to_owned(), RootCeilingsUpdate::default())].into())
        );
    }

    fn saved() -> SettingsView {
        SettingsView {
            jobs: JobsView {
                pace: Pace::Default,
                host: HostCeilings {
                    concurrent: of(4, CeilingSource::Cpus),
                    hashers: Ceiling {
                        measured: Some(6),
                        ..of(12, CeilingSource::Yours)
                    },
                    readers: none(),
                    archive_workers: of(2, CeilingSource::Default),
                    large_chds: of(1, CeilingSource::Default),
                },
                roots: vec![RootCeilings {
                    root: "sets".into(),
                    readers: Ceiling {
                        measured: Some(3),
                        ..of(3, CeilingSource::Calibration)
                    },
                    read_mib_per_s: Ceiling {
                        measured: Some(410),
                        ..of(410, CeilingSource::Calibration)
                    },
                    write_mib_per_s: none(),
                    observed_write_mib_per_s: Some(95),
                }],
            },
            archive: ArchiveLimits::default(),
            retention: Retention::default(),
            path_templates: PathTemplates::default(),
            source_sets: SourceSetChecks::default(),
            fetch: FetchSettings::default(),
            ingest_folders: [("drop".to_owned(), IngestCadence::default())].into(),
            notify: NotifyView {
                url_set: true,
                secret_set: true,
                events: NotifyEvent::ALL.to_vec(),
                workbench_url: Some("https://ts.example".into()),
            },
            romm: RommView {
                enabled: false,
                base_url: Some("http://romm.example:8080".into()),
                token_set: true,
                root: Some("romm".into()),
            },
            permissions: Default::default(),
        }
    }

    #[test]
    fn an_untouched_draft_changes_nothing() {
        let saved = saved();
        assert_eq!(
            Draft::of(&saved, &own()).update(&saved, &own()),
            Ok(SettingsUpdate::default())
        );
    }

    #[test]
    fn only_the_sections_you_changed_are_sent() {
        let saved = saved();
        let mut draft = Draft::of(&saved, &own());
        draft.pace = Pace::Unthrottled;
        draft.audits_keep = " 5 ".into();
        draft
            .ingest_folders
            .get_mut("drop")
            .unwrap()
            .scan_every_minutes = "30".into();
        let update = draft.update(&saved, &own()).unwrap();
        assert_eq!(update.pace, Some(Pace::Unthrottled));
        assert_eq!(
            update.retention,
            Some(Retention {
                audits_keep: 5,
                selections_keep: 20
            })
        );
        assert_eq!(
            update.ingest_folders,
            Some(
                [(
                    "drop".to_owned(),
                    IngestCadence {
                        settle_secs: 60,
                        scan_every_minutes: Some(30)
                    }
                )]
                .into()
            )
        );
        assert_eq!(update.path_templates, None);
        assert_eq!(update.fetch, None);
        assert_eq!(update.notify, None);
    }

    #[test]
    fn your_ceilings_are_sent_all_together_when_one_changes() {
        let saved = saved();
        let mut draft = Draft::of(&saved, &own());
        assert_eq!(draft.ceilings[&(None, CeilingField::Hashers)], "12");
        draft.ceilings.insert(
            (Some("sets".into()), CeilingField::WriteMibPerS),
            " 95 ".into(),
        );
        draft
            .ceilings
            .insert((None, CeilingField::HostReaders), "9".into());
        let update = draft.update(&saved, &own()).unwrap();
        assert_eq!(update.pace, None);
        assert_eq!(
            update.ceilings,
            Some(CeilingsUpdate {
                host: HostCeilingsUpdate {
                    hashers: Some(12.into()),
                    readers: Some(9.into()),
                    ..Default::default()
                },
                roots: [(
                    "sets".to_owned(),
                    RootCeilingsUpdate {
                        write_mib_per_s: Some(95.into()),
                        ..Default::default()
                    }
                )]
                .into(),
            }),
            "every one of yours"
        );

        draft
            .ceilings
            .insert((Some("sets".into()), CeilingField::Readers), "many".into());
        assert_eq!(
            draft.update(&saved, &own()),
            Err("sets: Readers: enter a whole number.".into())
        );
    }

    #[test]
    fn the_large_chds_at_once_show_what_they_may_cost_with_the_number_you_typed() {
        let saved = saved();
        let mut draft = Draft::of(&saved, &own());
        assert_eq!(
            large_chd_note(&saved.jobs, &draft).as_deref(),
            Some(
                "Each large CHD in the making holds up to 199 MiB of memory, measured for a 9 GiB DVD image, the largest a build makes a CHD of, and less for a smaller disc. Each hash worker compressing one holds about 2.5 MiB more. Memory needs rise with each one you add. CPU needs rise too: each compresses on the hash workers, so more at once add no threads beyond them but compete with audits and other builds for them. A DVD image of 1 GiB or less, and any CD or GD-ROM, never waits for a turn."
            )
        );
        draft
            .ceilings
            .insert((None, CeilingField::LargeChds), "3".into());
        let note = large_chd_note(&saved.jobs, &draft).unwrap();
        assert!(
            note.starts_with("Each large CHD in the making holds up to 199 MiB of memory, measured for a 9 GiB DVD image, the largest a build makes a CHD of, and less for a smaller disc: 3 at once, up to about 597 MiB. "),
            "{note}"
        );
        draft
            .ceilings
            .insert((None, CeilingField::LargeChds), "5".into());
        let note = large_chd_note(&saved.jobs, &draft).unwrap();
        assert!(note.contains("5 at once, up to about 995 MiB."), "{note}");
        draft
            .ceilings
            .insert((None, CeilingField::LargeChds), "6".into());
        let note = large_chd_note(&saved.jobs, &draft).unwrap();
        assert!(note.contains("6 at once, up to about 1.2 GiB."), "{note}");
        draft
            .ceilings
            .insert((None, CeilingField::LargeChds), "some".into());
        assert_eq!(large_chd_note(&saved.jobs, &draft), None);
        draft
            .ceilings
            .insert((None, CeilingField::LargeChds), "2".into());
        assert_eq!(
            draft
                .update(&saved, &own())
                .unwrap()
                .ceilings
                .map(|c| c.host),
            Some(HostCeilingsUpdate {
                hashers: Some(12.into()),
                large_chds: Some(2.into()),
                ..Default::default()
            })
        );
    }

    /// The 7z term the setting's help states is the one the memory rule states, in `docs/memory.md` and the README,
    /// and the worked example of each adds it up from the same defaults.
    #[test]
    fn the_7z_term_shown_is_the_one_the_memory_rule_states() {
        const MEMORY: &str = include_str!("../../../docs/memory.md");
        const README: &str = include_str!("../../../README.md");
        let flat = |s: &str| {
            s.lines()
                .map(|l| l.trim_start_matches('>').trim())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let term = format!(
            "`archive_workers` × (`max_dictionary_mib` + {BESIDE_DICTIONARY_MIB} MiB, at least {HEADER_FLOOR_MIB} MiB)"
        );
        assert!(flat(MEMORY).contains(&term), "docs/memory.md states {term}");
        assert!(flat(README).contains(&term), "the README states {term}");
        let saved = saved();
        let shown = archive_memory(&saved.jobs, &Draft::of(&saved, &own())).unwrap();
        let mib: u64 = shown
            .strip_prefix("Up to about ")
            .and_then(|s| s.split(' ').next())
            .unwrap()
            .parse()
            .unwrap();
        let example = format!("2 × (128 + {BESIDE_DICTIONARY_MIB})");
        let row = MEMORY
            .lines()
            .find(|l| l.starts_with(&format!("| 7z: {example} ")))
            .expect("docs/memory.md's worked example has a 7z row");
        assert_eq!(
            row.split('|').nth(2).map(str::trim),
            Some(mib.to_string().as_str())
        );
        assert!(flat(README).contains(&format!("{mib} MiB for 7z ({example})")));
    }

    #[test]
    fn the_largest_dictionary_shows_what_it_may_cost_with_the_archive_workers_you_typed() {
        let saved = saved();
        let mut draft = Draft::of(&saved, &own());
        assert_eq!(
            archive_memory(&saved.jobs, &draft).as_deref(),
            Some(
                "Up to about 304 MiB of memory: 2 archive workers × (128 MiB + 24 MiB for its header and decoder) for a 7z."
            )
        );
        draft
            .ceilings
            .insert((None, CeilingField::ArchiveWorkers), "8".into());
        draft.max_dictionary_mib = "1024".into();
        assert_eq!(
            archive_memory(&saved.jobs, &draft).as_deref(),
            Some(
                "Up to about 8.2 GiB of memory: 8 archive workers × (1024 MiB + 24 MiB for its header and decoder) for a 7z."
            )
        );
        // A small dictionary is no longer held up to an estimate for making a CHD.
        draft.max_dictionary_mib = "64".into();
        assert_eq!(
            archive_memory(&saved.jobs, &draft).as_deref(),
            Some(
                "Up to about 704 MiB of memory: 8 archive workers × (64 MiB + 24 MiB for its header and decoder) for a 7z."
            )
        );
        // Under 8 MiB, reading the largest header holds more than the dictionary and the rest.
        draft.max_dictionary_mib = "4".into();
        assert_eq!(
            archive_memory(&saved.jobs, &draft).as_deref(),
            Some(
                "Up to about 256 MiB of memory: 8 archive workers × 32 MiB for a 7z, the most reading its header takes."
            )
        );
        draft.max_dictionary_mib = "8".into();
        assert_eq!(
            archive_memory(&saved.jobs, &draft).as_deref(),
            Some(
                "Up to about 256 MiB of memory: 8 archive workers × (8 MiB + 24 MiB for its header and decoder) for a 7z."
            )
        );
        draft.max_dictionary_mib = "lots".into();
        assert_eq!(archive_memory(&saved.jobs, &draft), None);
        draft.max_dictionary_mib = "1024".into();
        assert_eq!(
            draft.update(&saved, &own()).unwrap().archive,
            Some(ArchiveLimits {
                max_dictionary_mib: 1024
            })
        );
    }

    #[test]
    fn a_ceilings_curve_is_on_its_workers_row_not_its_read_rate() {
        let curve = [stage_select_api::calibration::CurvePoint {
            workers: 2,
            bytes: 1 << 20,
            duration_ms: 1000,
            bytes_per_s: (1 << 20) as f64,
        }];
        assert!(ceiling_curve(CeilingField::Readers, &curve).is_some_and(|c| c.starts_with("2: ")));
        assert_eq!(ceiling_curve(CeilingField::ReadMibPerS, &curve), None);
        assert_eq!(ceiling_curve(CeilingField::Hashers, &[]), None);
    }

    #[test]
    fn a_calibration_ending_while_you_edit_shows_its_measurements_and_keeps_your_changes() {
        let saved = saved();
        let mut calibrated = saved.clone();
        calibrated.jobs.host.hashers.measured = None;
        let readers = &mut calibrated.jobs.roots[0].readers;
        readers.measured = Some(9);
        readers.ceiling = Some(9);
        assert_eq!(
            refreshed(&saved, &calibrated, &own(), true),
            Refreshed::Show,
            "nothing you can edit changed"
        );
        assert_eq!(
            refreshed(&saved, &calibrated, &own(), false),
            Refreshed::Show
        );
        assert_eq!(
            refreshed(&saved, &saved.clone(), &own(), true),
            Refreshed::Same
        );
        let mut edited = calibrated.clone();
        edited.retention.audits_keep += 1;
        assert_eq!(refreshed(&saved, &edited, &own(), true), Refreshed::Newer);

        // You typed hash workers, then use the latest measurements, which measure none: yours stay.
        let mut draft = Draft::of(&saved, &own());
        let hashers = (None, CeilingField::Hashers);
        draft.audits_keep = "7".into();
        draft.ceilings.insert(hashers.clone(), "2".into());
        draft.use_measured(&calibrated.jobs);
        assert_eq!(draft.ceilings[&hashers], "2");
        assert_eq!(draft.audits_keep, "7");
    }

    #[test]
    fn using_measured_values_clears_yours_that_were_measured_and_resetting_clears_all_of_yours() {
        let saved = saved();
        let mut draft = Draft::of(&saved, &own());
        draft
            .ceilings
            .insert((None, CeilingField::ArchiveWorkers), "4".into());
        draft.use_measured(&saved.jobs);
        assert_eq!(draft.ceilings[&(None, CeilingField::Hashers)], "");
        assert_eq!(
            draft.ceilings[&(None, CeilingField::ArchiveWorkers)],
            "4",
            "nothing measures 7z archive workers"
        );
        assert_eq!(
            draft.update(&saved, &own()).unwrap().ceilings,
            Some(CeilingsUpdate {
                host: HostCeilingsUpdate {
                    archive_workers: Some(4.into()),
                    ..Default::default()
                },
                roots: Default::default(),
            })
        );
        draft.reset_ceilings(&saved.jobs);
        assert!(
            draft.ceilings.values().all(String::is_empty),
            "{:?}",
            draft.ceilings
        );
        assert_eq!(
            draft.update(&saved, &own()).unwrap().ceilings,
            Some(CeilingsUpdate::default())
        );
    }

    #[test]
    fn a_pace_scales_worker_ceilings_and_lifts_byte_rates_only_when_unthrottled() {
        assert_eq!(at_pace(Pace::Gentle, CeilingField::Hashers, Some(8)), "2");
        assert_eq!(at_pace(Pace::Gentle, CeilingField::Readers, Some(2)), "1");
        assert_eq!(
            at_pace(Pace::Default, CeilingField::ReadMibPerS, Some(400)),
            "200"
        );
        assert_eq!(
            at_pace(Pace::Unthrottled, CeilingField::ReadMibPerS, Some(400)),
            "No limit"
        );
        assert_eq!(
            at_pace(Pace::Default, CeilingField::WriteMibPerS, None),
            "No limit"
        );
    }

    #[test]
    fn the_webhook_is_sent_whole_but_its_secrets_only_when_replaced_or_cleared() {
        let saved = saved();
        let mut draft = Draft::of(&saved, &own());
        draft.set_event(NotifyEvent::JobFinished, false);
        draft.workbench_url = "https://ts.example/".into();
        let notify = draft.update(&saved, &own()).unwrap().notify.unwrap();
        assert_eq!(
            (notify.url, notify.secret),
            (SecretUpdate::Keep, SecretUpdate::Keep)
        );
        assert_eq!(notify.events, &NotifyEvent::ALL[1..]);
        assert_eq!(notify.workbench_url.as_deref(), Some("https://ts.example"));

        draft.set_event(NotifyEvent::JobFinished, true);
        assert_eq!(draft.events, NotifyEvent::ALL, "back in their usual order");
        draft.secret = SecretUpdate::Clear;
        assert_eq!(
            draft.update(&saved, &own()).unwrap().notify.unwrap().secret,
            SecretUpdate::Clear
        );
    }

    #[test]
    fn a_field_that_isnt_a_whole_number_or_a_template_that_doesnt_parse_is_named() {
        let saved = saved();
        let mut draft = Draft::of(&saved, &own());
        draft.check_every_minutes = "ten".into();
        assert_eq!(
            draft.update(&saved, &own()),
            Err("Check for changes every: enter a whole number.".into())
        );
        let mut draft = Draft::of(&saved, &own());
        draft.source_set_template = "{nope}".into();
        assert!(
            draft
                .update(&saved, &own())
                .unwrap_err()
                .starts_with("The source set path template: ")
        );
    }

    #[test]
    fn romm_is_sent_whole_when_changed_but_its_token_only_when_replaced_or_cleared() {
        let saved = saved();
        let mut draft = Draft::of(&saved, &own());
        draft.romm_enabled = true;
        draft.romm_base_url = " http://romm.example:8080/ ".into();
        assert_eq!(
            draft.update(&saved, &own()).unwrap().romm,
            Some(RommUpdate {
                enabled: true,
                base_url: Some("http://romm.example:8080".into()),
                token: SecretUpdate::Keep,
                root: Some("romm".into()),
            })
        );

        let mut draft = Draft::of(&saved, &own());
        draft.romm_root = String::new();
        draft.romm_token = SecretUpdate::Set("rmm_new".into());
        let romm = draft.update(&saved, &own()).unwrap().romm.unwrap();
        assert_eq!(romm.root, None, "no root chosen");
        assert_eq!(romm.token, SecretUpdate::Set("rmm_new".into()));
    }

    #[test]
    fn a_romm_test_says_what_it_found_and_what_to_fix() {
        let check = RommCheck {
            version: Some("5.5.0".into()),
            version_tested: false,
            user: Some(RommUser {
                username: "svc".into(),
                admin: true,
            }),
            missing_scopes: vec!["tasks.run".into()],
            failure: None,
        };
        let lines = romm_check_lines(&check);
        assert_eq!(
            lines[0],
            (
                Tone::Review,
                "RomM 5.5.0, a release not yet tested: stage-select is tested with RomM 5.4."
                    .into()
            )
        );
        assert_eq!(lines[1], (Tone::Review, "Signed in as svc, an admin: a user with only the scopes stage-select needs is safer.".into()));
        assert_eq!(
            lines[2],
            (
                Tone::Failed,
                "Your token is missing the tasks.run scope.".into()
            )
        );

        let fine = RommCheck {
            version: Some("5.4.1".into()),
            version_tested: true,
            user: None,
            missing_scopes: vec![],
            failure: None,
        };
        assert_eq!(
            romm_check_lines(&fine),
            [
                (Tone::Good, "RomM 5.4.1, a tested release.".into()),
                (
                    Tone::Neutral,
                    "Add the me.read scope to your token to see which user it signs in as.".into()
                ),
                (
                    Tone::Good,
                    "Your token has every scope stage-select needs.".into()
                ),
            ]
        );
        let failed = RommCheck {
            failure: Some("RomM refused the token.".into()),
            ..fine
        };
        assert_eq!(
            romm_check_lines(&failed).last(),
            Some(&(Tone::Failed, "RomM refused the token.".into()))
        );
    }

    #[test]
    fn each_mapping_names_its_platform_or_says_why_it_has_none() {
        let label = |p| romm_platform_label(&p);
        assert_eq!(
            label(RommPlatform::Mapped {
                fs_slug: "gba".into()
            }),
            ("gba".into(), None)
        );
        for none in [
            RommPlatform::NoRoot,
            RommPlatform::OutsideRoot,
            RommPlatform::Nested,
            RommPlatform::IsRoot,
            RommPlatform::Unresolved,
        ] {
            let (cell, why) = label(none);
            assert_eq!(cell, "No platform");
            assert!(why.is_some_and(|w| w.ends_with('.')));
        }
    }

    #[test]
    fn a_secret_says_whether_it_is_set_and_what_saving_does() {
        assert_eq!(secret_state(true, &SecretUpdate::Keep), "Set");
        assert_eq!(secret_state(false, &SecretUpdate::Keep), "Not set");
        assert_eq!(
            secret_state(true, &SecretUpdate::Set("s".into())),
            "Set; replaced when you save"
        );
        assert_eq!(
            secret_state(true, &SecretUpdate::Clear),
            "Set; cleared when you save"
        );
    }
}
