//! Fetching newer DAT Revisions from DAT Providers, as the workbench shows it: pure, and tested on the host.

use std::time::Duration;

use stage_select_api::fetch::{
    FetchArtifact, FetchArtifactStatus, FetchOutcome, FetchProvider, FetchProviderStatus,
    FetchStatus, FetchSupport, FetchSystem,
};

use crate::parts::status::{FetchState, highest};

/// Where one artifact stands, for a provider that is `enabled` and `running` or not.
pub fn artifact_state(status: &FetchArtifactStatus, enabled: bool, running: bool) -> FetchState {
    let last = status.last_attempt.as_ref();
    if running && last.is_some_and(|a| a.finished_at.is_none()) {
        FetchState::Running
    } else if last.is_some_and(|a| a.outcome == Some(FetchOutcome::Failed)) {
        FetchState::Failed
    } else if !enabled {
        FetchState::Off
    } else if status.last_success.is_some() {
        FetchState::Fetched
    } else {
        FetchState::NotFetched
    }
}

/// Where `artifacts` of `provider` stand together: the worst of them, or off when their provider is.
fn artifacts_state(
    provider: &FetchProviderStatus,
    artifacts: &[FetchArtifactStatus],
) -> FetchState {
    let states = artifacts
        .iter()
        .map(|a| artifact_state(a, provider.enabled, provider.running));
    match highest(states) {
        Some(state) => state,
        None if !provider.enabled => FetchState::Off,
        None => FetchState::NotFetched,
    }
}

/// Where a system stands: its worst artifact, or off when its provider is.
pub fn system_state(provider: &FetchProviderStatus, system: &FetchSystem) -> FetchState {
    artifacts_state(provider, &system.artifacts)
}

/// Where MAME's support files stand: their worst request, or off when MAME is.
pub fn support_state(provider: &FetchProviderStatus, support: &FetchSupport) -> FetchState {
    artifacts_state(provider, &support.artifacts)
}

/// Where a provider stands as a whole.
pub fn provider_state(provider: &FetchProviderStatus) -> FetchState {
    if provider.running {
        return FetchState::Running;
    }
    if !provider.enabled {
        return FetchState::Off;
    }
    let release = provider
        .release
        .iter()
        .map(|r| artifact_state(r, true, false));
    let systems = provider.systems.iter().map(|s| system_state(provider, s));
    let support = provider.support.iter().map(|s| support_state(provider, s));
    highest(release.chain(systems).chain(support)).unwrap_or(FetchState::NotFetched)
}

/// What an artifact is called, in a sentence.
pub fn artifact_name(artifact: FetchArtifact) -> &'static str {
    match artifact {
        FetchArtifact::Release => "release check",
        FetchArtifact::Dat => "DAT",
        FetchArtifact::Cues => "cue pack",
        FetchArtifact::Sbi => "SBI pack",
        FetchArtifact::SupportCommit => "commit check",
        FetchArtifact::Catver => "catver.ini",
        FetchArtifact::Languages => "languages.ini",
        FetchArtifact::Bestgames => "bestgames.ini",
    }
}

/// The latest time any of `artifacts` was fetched, if one was.
pub fn last_fetched(artifacts: &[FetchArtifactStatus]) -> Option<String> {
    artifacts
        .iter()
        .filter_map(|a| a.last_success.as_ref())
        .map(|a| {
            a.finished_at
                .clone()
                .unwrap_or_else(|| a.started_at.clone())
        })
        .max()
}

/// The earliest time the next request for any of `artifacts` may be sent, if one may not be sent now.
pub fn next_fetch(artifacts: &[FetchArtifactStatus]) -> Option<String> {
    artifacts.iter().filter_map(|a| a.next_at.clone()).min()
}

/// When a fetch is next sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NextFetch {
    Now,
    At(String),
}

/// When MAME's support files are next fetched: none while MAME is off or they're fetched for every newest ListXML
/// DAT revision, else when the store says every request of theirs may be sent.
pub fn support_next(provider: &FetchProviderStatus, support: &FetchSupport) -> Option<NextFetch> {
    if !provider.enabled || support.fetched_for_listxml {
        return None;
    }
    Some(
        support
            .next_at
            .clone()
            .map_or(NextFetch::Now, NextFetch::At),
    )
}

/// Each failed artifact's latest error, as `(artifact, error)`.
pub fn failures(artifacts: &[FetchArtifactStatus]) -> Vec<(FetchArtifact, String)> {
    artifacts
        .iter()
        .filter_map(|a| a.last_attempt.as_ref())
        .filter(|a| a.outcome == Some(FetchOutcome::Failed))
        .map(|a| (a.artifact, a.error.clone().unwrap_or_default()))
        .collect()
}

/// A provider as each of its rows needs it: which it is, and whether it is on and fetching now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider {
    pub provider: FetchProvider,
    pub enabled: bool,
    pub running: bool,
}

impl Provider {
    fn of(p: &FetchProviderStatus) -> Provider {
        Provider {
            provider: p.provider,
            enabled: p.enabled,
            running: p.running,
        }
    }

    /// Its name, as the DATs it publishes give it ("Redump", "MAME").
    pub fn name(self) -> &'static str {
        self.provider.dat_provider()
    }
}

/// What one thing a provider fetches is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// MAME's check for its latest release.
    Release(Box<FetchArtifactStatus>),
    /// A system's DAT, and its cue and SBI packs, for the Source Sets that follow its DAT.
    System(FetchSystem),
    /// MAME's support files from progetto-SNAPS.
    Support(FetchSupport),
    /// Nothing: no Source Set follows one of the provider's DATs.
    Nothing,
}

/// One thing a provider fetches: a DAT on the DATs screen's Revisions list carries it, and the rest are rows of
/// their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchRow {
    pub provider: Provider,
    pub fetched: Fetched,
}

impl FetchRow {
    /// Stable and unique: the provider's key, then the system's DAT, or what else the row fetches.
    pub fn key(&self) -> String {
        let p = self.provider.provider.as_str();
        match &self.fetched {
            Fetched::Release(_) => format!("{p}:release"),
            Fetched::System(system) => format!("{p}:{}", system.dat),
            Fetched::Support(_) => format!("{p}:support"),
            Fetched::Nothing => p.to_string(),
        }
    }

    /// What the row is, as its DAT cell says it: the system's DAT, or what else it fetches.
    pub fn what(&self) -> &str {
        match &self.fetched {
            Fetched::Release(_) => "Release check",
            Fetched::System(system) => &system.dat,
            Fetched::Support(_) => "Support files",
            Fetched::Nothing => "Nothing to fetch",
        }
    }

    /// Its requests and their latest attempts.
    pub fn artifacts(&self) -> &[FetchArtifactStatus] {
        match &self.fetched {
            Fetched::Release(release) => std::slice::from_ref(release),
            Fetched::System(system) => &system.artifacts,
            Fetched::Support(support) => &support.artifacts,
            Fetched::Nothing => &[],
        }
    }

    /// Where it stands: its worst request, or off when its provider is.
    pub fn state(&self) -> FetchState {
        let p = self.provider;
        let states = self
            .artifacts()
            .iter()
            .map(|a| artifact_state(a, p.enabled, p.running));
        match highest(states) {
            Some(state) => state,
            None if !p.enabled => FetchState::Off,
            None if p.running => FetchState::Running,
            None => FetchState::NotFetched,
        }
    }

    /// What it fetches, as its cell says it.
    pub fn fetches(&self) -> String {
        match &self.fetched {
            Fetched::System(system) if system.system.is_none() => "Can't fetch".into(),
            Fetched::Nothing => String::new(),
            _ => self
                .artifacts()
                .iter()
                .map(|a| artifact_name(a.artifact))
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    /// The Source Sets it is fetched for.
    pub fn source_sets(&self) -> &[String] {
        match &self.fetched {
            Fetched::System(system) => &system.source_sets,
            Fetched::Support(support) => &support.source_sets,
            Fetched::Release(_) | Fetched::Nothing => &[],
        }
    }

    /// When it is next fetched: none while its provider is off, or when nothing is owed or it can't be fetched.
    pub fn next(&self) -> Option<NextFetch> {
        if !self.provider.enabled {
            return None;
        }
        match &self.fetched {
            Fetched::Support(support) => {
                if support.fetched_for_listxml {
                    None
                } else {
                    Some(
                        support
                            .next_at
                            .clone()
                            .map_or(NextFetch::Now, NextFetch::At),
                    )
                }
            }
            Fetched::System(system) if system.system.is_none() => None,
            Fetched::Nothing => None,
            _ => Some(next_fetch(self.artifacts()).map_or(NextFetch::Now, NextFetch::At)),
        }
    }

    /// The latest time it was fetched, if it was.
    pub fn last_fetched(&self) -> Option<String> {
        last_fetched(self.artifacts())
    }

    /// Each failed request's latest error.
    pub fn failures(&self) -> Vec<(FetchArtifact, String)> {
        failures(self.artifacts())
    }

    /// The provider's key, to fetch from it now; or why you can't.
    pub fn fetch_now(&self) -> Result<&'static str, String> {
        let p = self.provider;
        if !p.enabled {
            Err(format!("Fetching from {} is off", p.name()))
        } else if p.running {
            Err(format!("{} is fetching now", p.name()))
        } else {
            Ok(p.provider.as_str())
        }
    }
}

/// What each provider fetches, provider by provider: its release check, each system it fetches for the Source Sets that
/// follow its DAT, then its support files. A provider with none of them has one row saying it fetches nothing.
pub fn fetch_rows(status: &FetchStatus) -> Vec<FetchRow> {
    let mut rows = Vec::new();
    for p in &status.providers {
        let provider = Provider::of(p);
        let before = rows.len();
        let row = |fetched| FetchRow { provider, fetched };
        rows.extend(
            p.release
                .clone()
                .map(|r| Fetched::Release(Box::new(r)))
                .map(row),
        );
        rows.extend(p.systems.iter().cloned().map(Fetched::System).map(row));
        rows.extend(p.support.clone().map(Fetched::Support).map(row));
        if rows.len() == before {
            rows.push(row(Fetched::Nothing));
        }
    }
    rows
}

/// Every request that brought what the store holds now, by its id, in order: it changes when a fetch brings
/// something, so what the other tabs list from it reloads.
pub fn succeeded(status: &FetchStatus) -> Vec<i64> {
    let mut ids: Vec<i64> = status
        .providers
        .iter()
        .flat_map(|p| {
            let systems = p.systems.iter().flat_map(|s| s.artifacts.iter());
            let support = p.support.iter().flat_map(|s| s.artifacts.iter());
            p.release.iter().chain(systems).chain(support)
        })
        .filter_map(|a| a.last_success.as_ref().map(|a| a.id))
        .collect();
    ids.sort_unstable();
    ids
}

/// How soon the panel refreshes while a provider is fetching, so it shows each request as it finishes.
pub const RUNNING_REFRESH: Duration = Duration::from_secs(3);
/// How soon the panel refreshes while a provider may fetch on its schedule.
pub const IDLE_REFRESH: Duration = Duration::from_secs(60);

/// How soon the panel should load `status` again: quickly while any provider is fetching, slowly while any is on,
/// and never when none is.
pub fn refresh_after(status: &FetchStatus) -> Option<Duration> {
    if status.providers.iter().any(|p| p.running) {
        Some(RUNNING_REFRESH)
    } else if status.providers.iter().any(|p| p.enabled) {
        Some(IDLE_REFRESH)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use stage_select_api::fetch::{FetchAttempt, FetchTrigger};

    use super::*;

    fn attempt(artifact: FetchArtifact, outcome: Option<FetchOutcome>, at: &str) -> FetchAttempt {
        FetchAttempt {
            id: 1,
            provider: FetchProvider::Redump,
            system: "psx".into(),
            artifact,
            trigger: FetchTrigger::Schedule,
            url: String::new(),
            started_at: at.into(),
            finished_at: outcome.map(|_| at.into()),
            outcome,
            error: (outcome == Some(FetchOutcome::Failed)).then(|| "HTTP 503".into()),
            dat_revision: None,
            version: None,
            pack: None,
            release: None,
            commit: None,
            support_file: None,
        }
    }

    fn status(
        artifact: FetchArtifact,
        last: Option<FetchAttempt>,
        success: Option<FetchAttempt>,
    ) -> FetchArtifactStatus {
        FetchArtifactStatus {
            artifact,
            last_attempt: last,
            last_success: success,
            next_at: None,
        }
    }

    fn provider(
        enabled: bool,
        running: bool,
        artifacts: Vec<FetchArtifactStatus>,
    ) -> FetchProviderStatus {
        FetchProviderStatus {
            provider: FetchProvider::Redump,
            enabled,
            running,
            release: None,
            support: None,
            systems: vec![FetchSystem {
                system: Some("psx".into()),
                dat: "Redump/Sony - PlayStation".into(),
                source_sets: vec!["PSX".into()],
                artifacts,
            }],
        }
    }

    #[test]
    fn a_failure_outranks_an_older_success_and_shows_its_error() {
        let ok = attempt(
            FetchArtifact::Dat,
            Some(FetchOutcome::Added),
            "2026-01-01T00:00:00Z",
        );
        let failed = attempt(
            FetchArtifact::Cues,
            Some(FetchOutcome::Failed),
            "2026-01-02T00:00:00Z",
        );
        let p = provider(
            true,
            false,
            vec![
                status(FetchArtifact::Dat, Some(ok.clone()), Some(ok)),
                status(FetchArtifact::Cues, Some(failed), None),
            ],
        );
        let system = &p.systems[0];
        assert_eq!(system_state(&p, system), FetchState::Failed);
        assert_eq!(provider_state(&p), FetchState::Failed);
        assert_eq!(
            failures(&system.artifacts),
            [(FetchArtifact::Cues, "HTTP 503".to_string())]
        );
        assert_eq!(
            last_fetched(&system.artifacts).as_deref(),
            Some("2026-01-01T00:00:00Z")
        );
    }

    #[test]
    fn a_failed_support_file_fails_its_provider_and_shows_its_error() {
        let mut p = provider(true, false, vec![]);
        p.systems.clear();
        let failed = attempt(
            FetchArtifact::Languages,
            Some(FetchOutcome::Failed),
            "2026-01-02T00:00:00Z",
        );
        let support = FetchSupport {
            source_sets: vec!["Arcade".into()],
            listxml: "ab".into(),
            fetched_for_listxml: false,
            artifacts: vec![
                status(FetchArtifact::SupportCommit, None, None),
                status(FetchArtifact::Languages, Some(failed), None),
            ],
            next_at: None,
        };
        assert_eq!(support_state(&p, &support), FetchState::Failed);
        assert_eq!(
            failures(&support.artifacts),
            [(FetchArtifact::Languages, "HTTP 503".to_string())]
        );
        p.support = Some(support);
        assert_eq!(provider_state(&p), FetchState::Failed);
    }

    #[test]
    fn the_support_files_are_next_fetched_once_every_request_is_due_and_not_at_all_when_nothing_is_owed()
     {
        let mut support = FetchSupport {
            source_sets: vec!["Arcade".into()],
            listxml: "ab".into(),
            fetched_for_listxml: false,
            artifacts: vec![FetchArtifactStatus {
                next_at: Some("2026-01-02T00:00:00Z".into()),
                ..status(FetchArtifact::SupportCommit, None, None)
            }],
            next_at: Some("2026-01-02T00:00:03Z".into()),
        };
        let on = provider(true, false, vec![]);
        assert_eq!(
            support_next(&on, &support),
            Some(NextFetch::At("2026-01-02T00:00:03Z".into())),
            "when every request is due, not the first"
        );
        support.next_at = None;
        assert_eq!(support_next(&on, &support), Some(NextFetch::Now));
        let off = provider(false, false, vec![]);
        assert_eq!(
            support_next(&off, &support),
            None,
            "nothing is sent while MAME is off"
        );
        support.fetched_for_listxml = true;
        assert_eq!(support_next(&on, &support), None, "nothing is owed");
    }

    #[test]
    fn a_provider_turned_off_shows_off_unless_a_failure_is_recorded() {
        let ok = attempt(
            FetchArtifact::Dat,
            Some(FetchOutcome::Unchanged),
            "2026-01-01T00:00:00Z",
        );
        let p = provider(
            false,
            false,
            vec![status(FetchArtifact::Dat, Some(ok.clone()), Some(ok))],
        );
        assert_eq!(system_state(&p, &p.systems[0]), FetchState::Off);
        assert_eq!(provider_state(&p), FetchState::Off);
        let never = provider(true, false, vec![status(FetchArtifact::Dat, None, None)]);
        assert_eq!(
            system_state(&never, &never.systems[0]),
            FetchState::NotFetched
        );
    }

    #[test]
    fn an_unfinished_request_shows_running_only_while_its_provider_runs() {
        let open = attempt(FetchArtifact::Dat, None, "2026-01-01T00:00:00Z");
        let running = provider(
            true,
            true,
            vec![status(FetchArtifact::Dat, Some(open.clone()), None)],
        );
        assert_eq!(
            system_state(&running, &running.systems[0]),
            FetchState::Running
        );
        let stopped = provider(
            true,
            false,
            vec![status(FetchArtifact::Dat, Some(open), None)],
        );
        assert_eq!(
            system_state(&stopped, &stopped.systems[0]),
            FetchState::NotFetched
        );
    }

    fn mame(enabled: bool, running: bool) -> FetchProviderStatus {
        FetchProviderStatus {
            provider: FetchProvider::Mame,
            enabled,
            running,
            release: None,
            support: None,
            systems: vec![],
        }
    }

    #[test]
    fn each_provider_lists_its_release_check_then_its_systems_then_its_support_files() {
        let ok = attempt(
            FetchArtifact::Release,
            Some(FetchOutcome::Unchanged),
            "2026-01-01T00:00:00Z",
        );
        let mut mame = mame(true, false);
        mame.release = Some(status(FetchArtifact::Release, Some(ok.clone()), Some(ok)));
        mame.systems = vec![FetchSystem {
            system: Some("mame".into()),
            dat: "MAME/MAME".into(),
            source_sets: vec!["Arcade".into()],
            artifacts: vec![status(FetchArtifact::Dat, None, None)],
        }];
        mame.support = Some(FetchSupport {
            source_sets: vec!["Arcade".into()],
            listxml: "ab".into(),
            fetched_for_listxml: true,
            artifacts: vec![],
            next_at: None,
        });
        let redump = provider(true, false, vec![status(FetchArtifact::Dat, None, None)]);

        let rows = fetch_rows(&FetchStatus {
            providers: vec![redump, mame],
        });

        let keys: Vec<String> = rows.iter().map(FetchRow::key).collect();
        assert_eq!(
            keys,
            [
                "redump:Redump/Sony - PlayStation",
                "mame:release",
                "mame:MAME/MAME",
                "mame:support",
            ]
        );
        assert_eq!(rows[1].state(), FetchState::Fetched);
        assert_eq!(rows[2].state(), FetchState::NotFetched);
        assert_eq!(rows[2].source_sets(), ["Arcade"]);
        assert_eq!(rows[3].next(), None, "nothing is owed");
        assert_eq!(rows[0].next(), Some(NextFetch::Now));
    }

    #[test]
    fn a_provider_with_nothing_to_fetch_still_has_a_row_saying_so() {
        let rows = fetch_rows(&FetchStatus {
            providers: vec![mame(false, false), mame(true, false)],
        });
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].state(), FetchState::Off);
        assert_eq!(rows[1].state(), FetchState::NotFetched);
        assert_eq!(rows[0].what(), "Nothing to fetch");
        assert_eq!(rows[0].next(), None, "nothing is sent while it's off");
    }

    #[test]
    fn a_row_says_what_it_fetches_and_why_its_last_fetch_failed() {
        let failed = attempt(
            FetchArtifact::Cues,
            Some(FetchOutcome::Failed),
            "2026-01-02T00:00:00Z",
        );
        let p = provider(
            true,
            false,
            vec![
                status(FetchArtifact::Dat, None, None),
                status(FetchArtifact::Cues, Some(failed), None),
            ],
        );
        let mut cannot = p.clone();
        cannot.systems[0].system = None;
        let row = &fetch_rows(&FetchStatus { providers: vec![p] })[0];
        assert_eq!(row.state(), FetchState::Failed);
        assert_eq!(row.fetches(), "DAT, cue pack");
        assert_eq!(
            row.failures(),
            [(FetchArtifact::Cues, "HTTP 503".to_string())]
        );
        let row = &fetch_rows(&FetchStatus {
            providers: vec![cannot],
        })[0];
        assert_eq!(row.fetches(), "Can't fetch");
        assert_eq!(row.next(), None, "a system it can't fetch is never fetched");
    }

    #[test]
    fn fetching_now_is_offered_only_while_its_provider_is_on_and_idle() {
        let rows = fetch_rows(&FetchStatus {
            providers: vec![mame(true, false), mame(true, true), mame(false, false)],
        });
        assert_eq!(rows[0].fetch_now(), Ok("mame"));
        assert_eq!(rows[1].fetch_now(), Err("MAME is fetching now".to_string()));
        assert_eq!(
            rows[2].fetch_now(),
            Err("Fetching from MAME is off".to_string())
        );
    }

    #[test]
    fn the_panel_refreshes_quickly_while_a_fetch_runs_slowly_while_one_may_and_never_when_none_can()
    {
        let at = |enabled, running| FetchStatus {
            providers: vec![
                provider(false, false, vec![]),
                provider(enabled, running, vec![]),
            ],
        };
        assert_eq!(refresh_after(&at(true, true)), Some(RUNNING_REFRESH));
        assert_eq!(refresh_after(&at(true, false)), Some(IDLE_REFRESH));
        assert_eq!(refresh_after(&at(false, false)), None);
        assert!(
            RUNNING_REFRESH >= Duration::from_secs(2) && RUNNING_REFRESH <= Duration::from_secs(5)
        );
    }

    #[test]
    fn what_the_store_holds_changes_when_a_fetch_brings_something() {
        let ok = |id| {
            let mut a = attempt(
                FetchArtifact::Dat,
                Some(FetchOutcome::Added),
                "2026-01-01T00:00:00Z",
            );
            a.id = id;
            a
        };
        let held = |dat: Option<FetchAttempt>, cues: Option<FetchAttempt>| FetchStatus {
            providers: vec![provider(
                true,
                false,
                vec![
                    status(FetchArtifact::Dat, dat.clone(), dat),
                    status(FetchArtifact::Cues, cues.clone(), cues),
                ],
            )],
        };
        let before = held(Some(ok(4)), None);
        assert_eq!(succeeded(&before), [4]);
        assert_eq!(succeeded(&before), succeeded(&held(Some(ok(4)), None)));
        assert_ne!(
            succeeded(&before),
            succeeded(&held(Some(ok(4)), Some(ok(5))))
        );
        assert_ne!(succeeded(&before), succeeded(&held(Some(ok(6)), None)));
        let failed = attempt(
            FetchArtifact::Cues,
            Some(FetchOutcome::Failed),
            "2026-01-02T00:00:00Z",
        );
        let mut after_failure = before.clone();
        after_failure.providers[0].systems[0].artifacts[1].last_attempt = Some(failed);
        assert_eq!(
            succeeded(&before),
            succeeded(&after_failure),
            "a failure brings nothing"
        );
    }
}
