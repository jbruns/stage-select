//! The settings stored with `/settings` as the Operator edits them on the Settings page: a draft of every field, as typed, turned into the change
//! `PATCH /settings` takes. Only the sections that changed are sent, so a save never touches a section someone else
//! changed meanwhile, and the webhook's URL and secret and the RomM token are sent only when replaced or cleared.

use std::collections::BTreeMap;

use stage_select_api::paths::PathTemplate;
use stage_select_api::romm::{RommCheck, RommPlatform, RommUpdate, TESTED_RELEASES};
use stage_select_api::settings::{
    ArchiveLimits, Ceiling, CeilingSource, CeilingsUpdate, ChdTimeouts, FetchSettings,
    IngestCadence, JobsView, NotifyEvent, NotifyUpdate, Pace, PathTemplates, Retention,
    SecretUpdate, SettingsUpdate, SettingsView, SourceSetChecks,
};

use crate::parts::status::Tone;
use crate::permissions_model::PolicyDrafts;

/// An Ingest Folder's cadence as typed: an empty `scan_every_minutes` scans only when asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CadenceDraft {
    pub settle_secs: String,
    pub scan_every_minutes: String,
}

/// One Ceiling the workbench shows: four of the Host's, and three of each Root's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CeilingField {
    Concurrent,
    Hashers,
    /// The readers of each Root that sets none of its own.
    HostReaders,
    ArchiveWorkers,
    Readers,
    ReadMibPerS,
    WriteMibPerS,
}

impl CeilingField {
    pub const HOST: [CeilingField; 4] = [
        CeilingField::Concurrent,
        CeilingField::Hashers,
        CeilingField::HostReaders,
        CeilingField::ArchiveWorkers,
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
            CeilingField::ArchiveWorkers => "7z archive workers",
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
    pub chd_seconds: String,
    pub chd_seconds_per_gib: String,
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

pub fn refreshed(saved: &SettingsView, now: &SettingsView, dirty: bool) -> Refreshed {
    if saved == now {
        Refreshed::Same
    } else if !dirty || Draft::of(saved) == Draft::of(now) {
        Refreshed::Show
    } else {
        Refreshed::Newer
    }
}

impl Draft {
    /// The settings as saved, untouched.
    pub fn of(saved: &SettingsView) -> Draft {
        Draft {
            pace: saved.jobs.pace,
            ceilings: ceiling_keys(&saved.jobs)
                .into_iter()
                .map(|key| {
                    let yours = ceiling(&saved.jobs, &key).and_then(|c| c.yours);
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
            chd_seconds: saved.chd.seconds.to_string(),
            chd_seconds_per_gib: saved.chd.seconds_per_gib.to_string(),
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

    /// Your Ceilings as `PATCH /settings` takes them, all of them, when any differs from those saved.
    fn ceilings_update(&self, jobs: &JobsView) -> Result<Option<CeilingsUpdate>, String> {
        let mut update = CeilingsUpdate::default();
        let mut changed = false;
        for (key, text) in &self.ceilings {
            let Some(saved) = ceiling(jobs, key) else {
                continue;
            };
            let value: Option<u64> = match text.trim() {
                "" => None,
                text => Some(whole(&ceiling_name(key), text)?),
            };
            changed |= value != saved.yours;
            let Some(value) = value else { continue };
            let value = Some(serde_json::Value::from(value));
            match key {
                (None, CeilingField::Concurrent) => update.host.concurrent = value,
                (None, CeilingField::Hashers) => update.host.hashers = value,
                (None, CeilingField::HostReaders) => update.host.readers = value,
                (None, CeilingField::ArchiveWorkers) => update.host.archive_workers = value,
                (Some(root), field) => {
                    let r = update.roots.entry(root.clone()).or_default();
                    match field {
                        CeilingField::Readers => r.readers = value,
                        CeilingField::ReadMibPerS => r.read_mib_per_s = value,
                        CeilingField::WriteMibPerS => r.write_mib_per_s = value,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(changed.then_some(update))
    }

    /// The change that saves this draft over `saved`: only the sections that differ. A field that isn't a whole
    /// number, or a template that doesn't parse, refuses the save and says which.
    pub fn update(&self, saved: &SettingsView) -> Result<SettingsUpdate, String> {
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
        let chd = ChdTimeouts {
            seconds: whole("Each chdman run's time limit", &self.chd_seconds)?,
            seconds_per_gib: whole("The time added for each GiB", &self.chd_seconds_per_gib)?,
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
            ceilings: self.ceilings_update(&saved.jobs)?,
            archive: (archive != saved.archive).then_some(archive),
            retention: (retention != saved.retention).then_some(retention),
            path_templates: (path_templates != saved.path_templates).then_some(path_templates),
            source_sets: (source_sets != saved.source_sets).then_some(source_sets),
            fetch: (self.fetch != saved.fetch).then_some(self.fetch),
            chd: (chd != saved.chd).then_some(chd),
            ingest_folders: (!ingest_folders.is_empty()).then_some(ingest_folders),
            notify: notify_changed.then_some(notify),
            romm: romm_changed.then_some(romm),
            permissions: (permissions != saved.permissions).then_some(permissions),
        })
    }
}

/// The most a 7z's header may take while it is read, beside its dictionary.
const HEADER_MIB: u64 = 24;

/// What decoding 7z archives may cost in memory with `draft`'s largest dictionary: about the archive workers Ceiling
/// times it and the header's room, with the workers you typed or else those in `jobs`. None while either isn't a
/// whole number.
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
    let total = workers.saturating_mul(mib.saturating_add(HEADER_MIB));
    let amount = if total >= 1024 && total.is_multiple_of(1024) {
        format!("{} GiB", total / 1024)
    } else if total >= 1024 {
        format!("{:.1} GiB", total as f64 / 1024.0)
    } else {
        format!("{total} MiB")
    };
    let noun = if workers == 1 { "worker" } else { "workers" };
    Some(format!(
        "Up to about {amount} of memory: {workers} archive {noun} × ({mib} MiB + {HEADER_MIB} MiB for its header)."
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
            chd: ChdTimeouts::default(),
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
            Draft::of(&saved).update(&saved),
            Ok(SettingsUpdate::default())
        );
    }

    #[test]
    fn only_the_sections_you_changed_are_sent() {
        let saved = saved();
        let mut draft = Draft::of(&saved);
        draft.pace = Pace::Unthrottled;
        draft.audits_keep = " 5 ".into();
        draft
            .ingest_folders
            .get_mut("drop")
            .unwrap()
            .scan_every_minutes = "30".into();
        let update = draft.update(&saved).unwrap();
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
        let mut draft = Draft::of(&saved);
        assert_eq!(draft.ceilings[&(None, CeilingField::Hashers)], "12");
        draft.ceilings.insert(
            (Some("sets".into()), CeilingField::WriteMibPerS),
            " 95 ".into(),
        );
        draft
            .ceilings
            .insert((None, CeilingField::HostReaders), "9".into());
        let update = draft.update(&saved).unwrap();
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
            draft.update(&saved),
            Err("sets: Readers: enter a whole number.".into())
        );
    }

    #[test]
    fn the_largest_dictionary_shows_what_it_may_cost_with_the_archive_workers_you_typed() {
        let saved = saved();
        let mut draft = Draft::of(&saved);
        assert_eq!(
            archive_memory(&saved.jobs, &draft).as_deref(),
            Some(
                "Up to about 304 MiB of memory: 2 archive workers × (128 MiB + 24 MiB for its header)."
            )
        );
        draft
            .ceilings
            .insert((None, CeilingField::ArchiveWorkers), "8".into());
        draft.max_dictionary_mib = "1024".into();
        assert_eq!(
            archive_memory(&saved.jobs, &draft).as_deref(),
            Some(
                "Up to about 8.2 GiB of memory: 8 archive workers × (1024 MiB + 24 MiB for its header)."
            )
        );
        draft.max_dictionary_mib = "lots".into();
        assert_eq!(archive_memory(&saved.jobs, &draft), None);
        draft.max_dictionary_mib = "1024".into();
        assert_eq!(
            draft.update(&saved).unwrap().archive,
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
            refreshed(&saved, &calibrated, true),
            Refreshed::Show,
            "nothing you can edit changed"
        );
        assert_eq!(refreshed(&saved, &calibrated, false), Refreshed::Show);
        assert_eq!(refreshed(&saved, &saved.clone(), true), Refreshed::Same);
        let mut edited = calibrated.clone();
        edited.retention.audits_keep += 1;
        assert_eq!(refreshed(&saved, &edited, true), Refreshed::Newer);

        // You typed hash workers, then use the latest measurements, which measure none: yours stay.
        let mut draft = Draft::of(&saved);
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
        let mut draft = Draft::of(&saved);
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
            draft.update(&saved).unwrap().ceilings,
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
            draft.update(&saved).unwrap().ceilings,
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
        let mut draft = Draft::of(&saved);
        draft.set_event(NotifyEvent::JobFinished, false);
        draft.workbench_url = "https://ts.example/".into();
        let notify = draft.update(&saved).unwrap().notify.unwrap();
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
            draft.update(&saved).unwrap().notify.unwrap().secret,
            SecretUpdate::Clear
        );
    }

    #[test]
    fn a_field_that_isnt_a_whole_number_or_a_template_that_doesnt_parse_is_named() {
        let saved = saved();
        let mut draft = Draft::of(&saved);
        draft.chd_seconds = "ten".into();
        assert_eq!(
            draft.update(&saved),
            Err("Each chdman run's time limit: enter a whole number.".into())
        );
        let mut draft = Draft::of(&saved);
        draft.source_set_template = "{nope}".into();
        assert!(
            draft
                .update(&saved)
                .unwrap_err()
                .starts_with("The source set path template: ")
        );
    }

    #[test]
    fn romm_is_sent_whole_when_changed_but_its_token_only_when_replaced_or_cleared() {
        let saved = saved();
        let mut draft = Draft::of(&saved);
        draft.romm_enabled = true;
        draft.romm_base_url = " http://romm.example:8080/ ".into();
        assert_eq!(
            draft.update(&saved).unwrap().romm,
            Some(RommUpdate {
                enabled: true,
                base_url: Some("http://romm.example:8080".into()),
                token: SecretUpdate::Keep,
                root: Some("romm".into()),
            })
        );

        let mut draft = Draft::of(&saved);
        draft.romm_root = String::new();
        draft.romm_token = SecretUpdate::Set("rmm_new".into());
        let romm = draft.update(&saved).unwrap().romm.unwrap();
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
