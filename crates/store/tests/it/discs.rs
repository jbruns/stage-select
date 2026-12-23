//! The disc layout of Play Libraries: a disc stored as one file directly in the system folder, a single disc of
//! several files in a folder named for its `.cue`, and a Multi-disc Game in `<release>.m3u/`, holding an `.m3u`
//! named for the release that lists its discs in disc order, and every file of every disc beside it; or every file flat. SBI files go beside their disc's `.cue` or
//! `.chd` when the system opts in.
//!
//! The CHD test finds chdman as the store does; where it is missing it is skipped, except in CI, where it fails.

use stage_select_api::roots::RootSpec;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::common::*;
use stage_select_api::JobState;
use stage_select_api::build::{
    AddLibraryFolder, CleanupAction, DriftKind, FileOutcome, FolderCheck, ItemKind, ItemState,
    LibraryFolder, Plan, PlanBuild, PlanCleanup, RETENTION, RemovalKind, STATE,
};
use stage_select_api::selection::{
    ChoiceStatus, CoverageDrift, GroupChoice, KeptGame, LeftOutGame, Rule, Selection,
    SelectionGroup, SelectionPins, SelectionProfile, SelectionSummary,
};
use stage_select_api::storage::{DiscLayout, StorageFormat, SystemStorage};
use stage_select_store::{Store, Workers};

const SET: &str = "Test - System";
const SYSTEM: &str = "Redump/Test - System";
const PROFILE: &str = "Mine";
const WORKERS: Workers = Workers {
    readers: 1,
    hashers: 1,
};
/// A CD of a cue sheet and two tracks.
const CD: &str = "Orbit (USA)";
/// A DVD of one image.
const DVD: &str = "Atlas (USA)";
/// A game released on two CDs.
const SAGA: [&str; 2] = ["Saga (USA) (Disc 1)", "Saga (USA) (Disc 2)"];
/// The folder Saga's discs and `.m3u` go in, in the ES-DE layout.
const MULTIDISC: &str = "Saga (USA).m3u";
const M3U: &str = "Saga (USA).m3u/Saga (USA).m3u";

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// Disc `n` of Saga: a cue sheet and one data track.
fn saga(n: usize) -> Vec<RomSpec> {
    let game = SAGA[n - 1];
    let cue = format!(
        "FILE \"{game} (Track 1).bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n"
    );
    vec![
        rom(leak(format!("{game}.cue")), cue.as_bytes()),
        rom(
            leak(format!("{game} (Track 1).bin")),
            &noise(10 + n as u64, 2352 * 100),
        ),
    ]
}

fn cd() -> Vec<RomSpec> {
    let cue = format!(
        "FILE \"{CD} (Track 1).bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
         FILE \"{CD} (Track 2).bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n"
    );
    vec![
        rom("Orbit (USA).cue", cue.as_bytes()),
        rom("Orbit (USA) (Track 1).bin", &noise(1, 2352 * 300)),
        rom("Orbit (USA) (Track 2).bin", &noise(2, 2352 * 200)),
    ]
}

fn games() -> Vec<(&'static str, Vec<RomSpec>)> {
    vec![
        (CD, cd()),
        (DVD, vec![rom("Atlas (USA).iso", &noise(3, 2048 * 400))]),
        (SAGA[0], saga(1)),
        (SAGA[1], saga(2)),
    ]
}

const ALL: [&str; 4] = [CD, DVD, SAGA[0], SAGA[1]];

/// The files of the flat layout, loose.
const FLAT_LOOSE: [&str; 8] = [
    "Atlas (USA).iso",
    "Orbit (USA) (Track 1).bin",
    "Orbit (USA) (Track 2).bin",
    "Orbit (USA).cue",
    "Saga (USA) (Disc 1) (Track 1).bin",
    "Saga (USA) (Disc 1).cue",
    "Saga (USA) (Disc 2) (Track 1).bin",
    "Saga (USA) (Disc 2).cue",
];

/// A game released on two DVDs, each one image.
const DUO: [&str; 2] = ["Duo (USA) (Disc 1)", "Duo (USA) (Disc 2)"];

fn duo() -> Vec<(&'static str, Vec<RomSpec>)> {
    vec![
        (
            DUO[0],
            vec![rom("Duo (USA) (Disc 1).iso", &noise(20, 2048 * 50))],
        ),
        (
            DUO[1],
            vec![rom("Duo (USA) (Disc 2).iso", &noise(21, 2048 * 50))],
        ),
    ]
}

/// The files of the ES-DE layout, loose.
const ES_DE_LOOSE: [&str; 9] = [
    "Atlas (USA).iso",
    "Orbit (USA).cue/Orbit (USA) (Track 1).bin",
    "Orbit (USA).cue/Orbit (USA) (Track 2).bin",
    "Orbit (USA).cue/Orbit (USA).cue",
    "Saga (USA).m3u/Saga (USA) (Disc 1) (Track 1).bin",
    "Saga (USA).m3u/Saga (USA) (Disc 1).cue",
    "Saga (USA).m3u/Saga (USA) (Disc 2) (Track 1).bin",
    "Saga (USA).m3u/Saga (USA) (Disc 2).cue",
    M3U,
];

fn chdman() -> Option<PathBuf> {
    match stage_select_engine::chd::locate(None) {
        Ok(path) if path.is_file() => Some(path),
        found if std::env::var_os("CI").is_some() => {
            panic!("CI runs these tests with chdman: {found:?}")
        }
        _ => {
            eprintln!("skipped: chdman isn't here; set STAGE_SELECT_CHDMAN to run this test");
            None
        }
    }
}

/// A store with the Redump disc system's Source Set as loose folders, its games stored in play libraries as
/// `format`, and a writable Root `play`.
struct Env {
    tmp: tempfile::TempDir,
    store: Store,
    sha256: String,
}

impl Env {
    fn new(format: StorageFormat) -> Env {
        Env::with(format, Vec::new)
    }

    /// As [`Env::new`], with `more` games in the DAT and the source set besides; a game whose name no folder could
    /// have is in the DAT only.
    fn with(format: StorageFormat, more: fn() -> Vec<(&'static str, Vec<RomSpec>)>) -> Env {
        Env::under(format, more, None)
    }

    /// As [`Env::with`], with a DAT whose header names the Header Rule `rule`, if any.
    fn under(
        format: StorageFormat,
        more: fn() -> Vec<(&'static str, Vec<RomSpec>)>,
        rule: Option<&str>,
    ) -> Env {
        let all = || games().into_iter().chain(more()).collect::<Vec<_>>();
        let tmp = tempfile::tempdir().unwrap();
        let sets = tmp.path().join("roots/sets");
        std::fs::create_dir_all(sets.join(SET)).unwrap();
        std::fs::create_dir_all(tmp.path().join("roots/play")).unwrap();
        std::fs::create_dir_all(tmp.path().join("in")).unwrap();
        let store = Store::open(&tmp.path().join("store")).unwrap();
        crate::register(
            &store,
            &[
                RootSpec::new("sets", &sets),
                RootSpec::new("play", tmp.path().join("roots/play")).library(),
            ],
        );
        let dat = match rule {
            Some(rule) => {
                write_dat_with_header_from(&tmp.path().join("in"), rule, "Redump", &all())
            }
            None => write_dat_from(&tmp.path().join("in"), "test.dat", "1", "Redump", &all()),
        };
        let (revision, _) = store.import_dat(&dat, None).unwrap();
        store.add_source_set("sets", SET, SYSTEM).unwrap();
        store
            .save_profile(
                PROFILE,
                &SelectionProfile::default(),
                None,
                "Operator",
                &[],
                WORKERS,
            )
            .unwrap();
        for (game, roms) in all().into_iter().filter(|(g, _)| !g.contains('/')) {
            write_loose_folder(&sets.join(SET), game, &roms);
        }
        store
            .audit_source_set(SET, None, stage_select_engine::AuditEvidence::Full)
            .unwrap();
        let env = Env {
            tmp,
            store,
            sha256: revision.sha256,
        };
        env.set(SystemStorage {
            format: Some(format),
            ..Default::default()
        });
        env
    }

    /// Stores the system's games in play libraries as `storage` says.
    fn set(&self, storage: SystemStorage) {
        let mut policy = self.store.storage_policy().unwrap();
        policy.play_libraries.systems.insert(SYSTEM.into(), storage);
        self.store.set_storage_policy(&policy, "Operator").unwrap();
    }

    /// Turns Single Copy for play libraries `on` or off.
    fn single_copy(&self, on: bool) {
        let mut policy = self.store.storage_policy().unwrap();
        policy.play_libraries.single_copy = on;
        self.store.set_storage_policy(&policy, "Operator").unwrap();
    }

    fn dir(&self) -> PathBuf {
        self.tmp.path().join("roots/play/discs")
    }

    fn folder(&self) -> LibraryFolder {
        self.store
            .add_library_folder(&AddLibraryFolder {
                root: "play".into(),
                path: Some("discs".into()),
                template: None,
                source_set: SET.into(),
                profile: PROFILE.into(),
            })
            .unwrap()
    }

    /// A Selection of `titles`.
    fn selection(&self, titles: &[&str]) -> i64 {
        self.selection_of(titles.iter().map(|t| group(t)).collect())
    }

    /// A Selection of `groups`, after the disc passes Selection runs before and after it applies the
    /// Operator's choices.
    fn selection_of(&self, groups: Vec<SelectionGroup>) -> i64 {
        self.store
            .enqueue_selection(SET, None, PROFILE, None, "Operator", WORKERS)
            .unwrap();
        let job = self.store.claim_job().unwrap().unwrap();
        let mut selection = Selection {
            pins: SelectionPins::default(),
            dat_sha256: self.sha256.clone(),
            system: SET.into(),
            system_settings: false,
            summary: SelectionSummary::default(),
            coverage_drift: CoverageDrift::default(),
            groups,
            stale_choices: Default::default(),
        };
        stage_select_api::discs::mark_unresolved(&mut selection);
        stage_select_api::discs::mark_uncovered_choices(&mut selection);
        self.store
            .record_selection(job.id, &selection)
            .unwrap()
            .selection
            .unwrap()
    }

    fn plan(&self, folder: &LibraryFolder, selection: i64) -> Plan {
        self.store.plan_build(folder.id, selection).unwrap()
    }

    /// Approves and runs `plan`, whatever becomes of it.
    fn run(&self, plan: &Plan) -> stage_select_api::Job {
        let job = self
            .store
            .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        self.store.claim_job().unwrap().unwrap();
        self.store.run_build_job(job.id, None).unwrap()
    }

    /// The items of `job`'s Build.
    fn items(&self, job: &stage_select_api::Job) -> Vec<stage_select_api::build::BuildItem> {
        let build = self.store.build_of_job(job.id).unwrap().unwrap();
        self.store.build(build.id).unwrap().items
    }

    /// Builds `plan`, cancelling it, and waiting until the cancel is recorded, at the first fault `at` matches.
    fn build_cancelled_at(
        &self,
        plan: &Plan,
        at: impl Fn(stage_select_store::Fault) -> bool + Send + Sync + 'static,
    ) -> stage_select_api::Job {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Mutex, mpsc};
        let job = self
            .store
            .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        self.store.claim_job().unwrap().unwrap();
        let (reached, reached_rx) = mpsc::channel();
        let (go, go_rx) = mpsc::channel::<()>();
        let (reached, go_rx) = (Mutex::new(reached), Mutex::new(go_rx));
        let fired = AtomicBool::new(false);
        self.store
            .hook_faults(Some(std::sync::Arc::new(move |fault| {
                if at(fault) && !fired.swap(true, Ordering::SeqCst) {
                    reached.lock().unwrap().send(()).unwrap();
                    go_rx.lock().unwrap().recv().unwrap();
                }
            })));
        let ended = std::thread::scope(|scope| {
            let running = scope.spawn(|| self.store.run_build_job(job.id, None));
            reached_rx
                .recv_timeout(std::time::Duration::from_secs(120))
                .expect("the build reached the fault");
            self.store.cancel_job(job.id).unwrap();
            go.send(()).unwrap();
            running.join().unwrap().unwrap()
        });
        self.store.hook_faults(None);
        ended
    }

    fn build(&self, plan: &Plan) {
        let job = self
            .store
            .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        self.store.claim_job().unwrap().unwrap();
        let ended = self.store.run_build_job(job.id, None).unwrap();
        assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
        let build = self.store.build_of_job(ended.id).unwrap().unwrap();
        for item in self.store.build(build.id).unwrap().items {
            assert!(item.error.is_none(), "{item:?}");
        }
    }

    /// Plans and builds `selection` into `folder`, and returns the plan.
    fn built(&self, folder: &LibraryFolder, selection: i64) -> Plan {
        let plan = self.plan(folder, selection);
        assert!(
            plan.content.blockers.is_empty(),
            "{:?}",
            plan.content.blockers
        );
        self.build(&plan);
        plan
    }

    fn check(&self, folder: &LibraryFolder) -> FolderCheck {
        let job = self.store.enqueue_check(folder.id, "Operator").unwrap();
        self.store.claim_job().unwrap().unwrap();
        let done = self.store.run_check_job(job.id, None).unwrap();
        assert_eq!(done.state, JobState::Succeeded, "{:?}", done.error);
        self.store.latest_check(folder.id).unwrap().unwrap()
    }

    /// Every file in the folder, by its path in it, other than Stage Select's own.
    fn files(&self) -> Vec<String> {
        files_in(&self.dir())
    }

    fn kept(&self, folder: &LibraryFolder) -> Vec<String> {
        let mut kept: Vec<String> = self
            .store
            .kept_files(folder.id)
            .unwrap()
            .into_iter()
            .map(|k| k.name)
            .collect();
        kept.sort();
        kept
    }
}

/// Every file in `dir`, by its path in it, other than Stage Select's own.
fn files_in(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            if prefix.is_empty() && name == STATE {
                continue;
            }
            let path = format!("{prefix}{name}");
            match entry.file_type().unwrap().is_dir() {
                true => walk(&entry.path(), &format!("{path}/"), out),
                false => out.push(path),
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out);
    out.sort();
    out
}

fn group(title: &str) -> SelectionGroup {
    SelectionGroup {
        dependencies: Vec::new(),
        group: title.to_lowercase(),
        unresolved: false,
        kept: vec![KeptGame {
            title: title.into(),
            rule: Rule {
                stage: "Parent selection".into(),
                reference: Some("REF0001".into()),
                message: "m".into(),
            },
            unresolved: false,
        }],
        clones: vec![],
        left_out: vec![],
        choice: None,
        drift: false,
    }
}

/// Each file's outcome in `check`, by its target.
fn outcomes(check: &FolderCheck) -> BTreeMap<String, FileOutcome> {
    check
        .files
        .iter()
        .map(|f| (f.target.clone(), f.outcome))
        .collect()
}

fn read(env: &Env, target: &str) -> String {
    std::fs::read_to_string(env.dir().join(target)).unwrap()
}

/// An SBI pack holding SBI files for Orbit and Saga's Disc 1.
fn sbi_pack() -> Vec<u8> {
    sbi_pack_of(&[
        ("Orbit (USA).sbi", b"SBI\0orbit"),
        ("Saga (USA) (Disc 1).sbi", b"SBI\0saga"),
    ])
}

fn sbi_pack_of(members: &[(&str, &[u8])]) -> Vec<u8> {
    let path = tempfile::tempdir().unwrap();
    let zip = path.path().join("sbi.zip");
    write_zip(&zip, members);
    std::fs::read(zip).unwrap()
}

/// The plan's items for `game`.
fn items_of<'p>(plan: &'p Plan, game: &str) -> Vec<&'p stage_select_api::build::PlanItem> {
    plan.content
        .items
        .iter()
        .filter(|i| i.game == game)
        .collect()
}

#[test]
fn a_loose_build_lays_discs_out_as_es_de_reads_them_with_an_m3u_listing_each_disc_in_order() {
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);

    assert_eq!(env.files(), ES_DE_LOOSE);
    assert_eq!(
        read(&env, M3U),
        "Saga (USA) (Disc 1).cue\nSaga (USA) (Disc 2).cue\n"
    );
    // Every file, the m3u too, is the folder's: a check finds each as it was built, and a plan again changes nothing.
    let check = env.check(&folder);
    let found = outcomes(&check);
    assert_eq!(
        found.keys().map(String::as_str).collect::<Vec<_>>(),
        ES_DE_LOOSE
    );
    assert!(
        found.values().all(|o| *o == FileOutcome::Unchanged),
        "{found:?}"
    );
    assert!(check.drift.is_empty(), "{:?}", check.drift);
    let again = env.plan(&folder, selection);
    assert!(
        again
            .content
            .items
            .iter()
            .all(|i| i.kind == ItemKind::Unchanged),
        "{:?}",
        again.content.items
    );
    assert!(
        again.content.removals.is_empty(),
        "{:?}",
        again.content.removals
    );
}

/// Rival's discs, which its regions number differently: USA's Arcade Disc is Disc 1, Europe's Disc 2.
const RIVAL: [&str; 4] = [
    "Rival (USA) (Disc 1) (Arcade Disc)",
    "Rival (USA) (Disc 2) (Evolution Disc)",
    "Rival (Europe) (Disc 1) (Evolution Disc)",
    "Rival (Europe) (Disc 2) (Arcade Disc)",
];

fn rival() -> Vec<(&'static str, Vec<RomSpec>)> {
    RIVAL
        .iter()
        .enumerate()
        .map(|(n, game)| {
            let iso = leak(format!("{game}.iso"));
            (*game, vec![rom(iso, &noise(30 + n as u64, 2048 * 50))])
        })
        .collect()
}

/// A group the clone list makes for one disc, as Selection names it: the Operator's choice of `usa` applied, and `europe` outside
/// the Source Set's Coverage.
fn per_disc_group(name: &str, usa: &str, europe: &str) -> SelectionGroup {
    let mut g = group(usa);
    g.group = name.into();
    g.kept[0].rule = Rule::choice();
    g.left_out = vec![LeftOutGame {
        title: europe.into(),
        rule: Rule::coverage(),
        reason: "Coverage".into(),
    }];
    g.choice = Some(GroupChoice {
        checked: [usa.to_owned()].into(),
        status: ChoiceStatus::Applied,
        picks: vec![usa.into()],
        engine_unresolved: true,
        problems: vec![],
    });
    g
}

#[test]
fn per_disc_groups_whose_regions_number_the_disc_differently_build_each_chosen_disc_as_its_own_game()
 {
    let env = Env::with(StorageFormat::LooseFolder, rival);
    let folder = env.folder();
    let selection = env.selection_of(vec![
        per_disc_group("rival (disc 1) (arcade disc)", RIVAL[0], RIVAL[3]),
        per_disc_group("rival (disc 2) (evolution disc)", RIVAL[1], RIVAL[2]),
    ]);

    let plan = env.built(&folder, selection);
    for disc in &RIVAL[..2] {
        assert_eq!(items_of(&plan, disc).len(), 1, "{:?}", plan.content.items);
    }
    // Their releases differ by subtitle, so each is a game of one disc, laid out with no .m3u: one multi-disc game of
    // both would need its discs' releases to be one.
    assert_eq!(
        env.files(),
        [
            "Rival (USA) (Disc 1) (Arcade Disc).iso",
            "Rival (USA) (Disc 2) (Evolution Disc).iso",
        ]
    );
}

#[test]
fn a_chd_build_lays_each_disc_out_as_one_file_with_an_m3u_listing_its_chds() {
    let Some(_) = chdman() else { return };
    let env = Env::new(StorageFormat::Chd);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    let play = env.store.meter().root("play");
    env.built(&folder, selection);

    // Each CHD is copied from what chdman made and read back from the folder once, to hash what was copied: that and
    // the m3u are all that is read back.
    let play = env.store.meter().root("play") - play;
    let m3u = std::fs::metadata(env.dir().join(M3U)).unwrap().len();
    let chds: u64 = [
        "Atlas (USA).chd",
        "Orbit (USA).chd",
        "Saga (USA).m3u/Saga (USA) (Disc 1).chd",
        "Saga (USA).m3u/Saga (USA) (Disc 2).chd",
    ]
    .iter()
    .map(|chd| std::fs::metadata(env.dir().join(chd)).unwrap().len())
    .sum();
    assert_eq!(
        play.read,
        chds + m3u,
        "each CHD and the m3u are read back once: {play:?}"
    );
    assert_eq!(
        env.files(),
        [
            "Atlas (USA).chd",
            "Orbit (USA).chd",
            "Saga (USA).m3u/Saga (USA) (Disc 1).chd",
            "Saga (USA).m3u/Saga (USA) (Disc 2).chd",
            M3U,
        ]
    );
    assert_eq!(
        read(&env, M3U),
        "Saga (USA) (Disc 1).chd\nSaga (USA) (Disc 2).chd\n"
    );
    let found = outcomes(&env.check(&folder));
    assert!(
        found.values().all(|o| *o == FileOutcome::Unchanged),
        "{found:?}"
    );
}

#[test]
fn a_loose_build_puts_a_release_of_isos_in_its_m3u_folder_listing_each_disc_in_order() {
    let env = Env::with(StorageFormat::LooseFolder, duo);
    let folder = env.folder();
    env.built(&folder, env.selection(&DUO));

    assert_eq!(
        env.files(),
        [
            "Duo (USA).m3u/Duo (USA) (Disc 1).iso",
            "Duo (USA).m3u/Duo (USA) (Disc 2).iso",
            "Duo (USA).m3u/Duo (USA).m3u",
        ]
    );
    assert_eq!(
        read(&env, "Duo (USA).m3u/Duo (USA).m3u"),
        "Duo (USA) (Disc 1).iso\nDuo (USA) (Disc 2).iso\n"
    );
}

/// Audits `env`'s Source Set against a revision of its DAT that marks each of `roms`, a game and one of its ROMs,
/// optional, with no file holding any of them, and makes it the revision `env` selects from.
fn audit_with_absent_optional(env: &mut Env, roms: &[(&str, &str)]) {
    let mut xml = std::fs::read_to_string(env.tmp.path().join("in/test.dat"))
        .unwrap()
        .replace("<version>1</version>", "<version>2</version>");
    let set = env.tmp.path().join("roots/sets").join(SET);
    for (game, rom) in roms {
        xml = xml.replace(
            &format!(r#"<rom name="{rom}""#),
            &format!(r#"<rom optional="yes" name="{rom}""#),
        );
        std::fs::remove_file(set.join(game).join(rom)).unwrap();
    }
    let dat = env.tmp.path().join("in/test-2.dat");
    std::fs::write(&dat, xml).unwrap();
    env.sha256 = env.store.import_dat(&dat, None).unwrap().0.sha256;
    env.store
        .audit_source_set(
            SET,
            Some(&env.sha256),
            stage_select_engine::AuditEvidence::Full,
        )
        .unwrap();
}

#[test]
fn a_release_whose_disc_lists_only_an_absent_optional_rom_lists_its_other_discs_in_its_m3u() {
    let mut env = Env::with(StorageFormat::LooseFolder, duo);
    audit_with_absent_optional(&mut env, &[(DUO[1], "Duo (USA) (Disc 2).iso")]);
    let folder = env.folder();
    env.built(&folder, env.selection(&DUO));

    assert_eq!(
        env.files(),
        [
            "Duo (USA).m3u/Duo (USA) (Disc 1).iso",
            "Duo (USA).m3u/Duo (USA).m3u",
        ]
    );
    assert_eq!(
        read(&env, "Duo (USA).m3u/Duo (USA).m3u"),
        "Duo (USA) (Disc 1).iso\n"
    );
    let folder = env.store.library_folder(folder.id).unwrap();
    assert_eq!(folder.incomplete, None);
}

#[test]
fn discs_built_before_that_now_have_nothing_to_build_stay_in_their_releases_m3u() {
    let mut env = Env::with(StorageFormat::LooseFolder, duo);
    let folder = env.folder();
    env.built(&folder, env.selection(&DUO));
    audit_with_absent_optional(
        &mut env,
        &[
            (DUO[0], "Duo (USA) (Disc 1).iso"),
            (DUO[1], "Duo (USA) (Disc 2).iso"),
        ],
    );
    let plan = env.built(&folder, env.selection(&DUO));

    assert!(
        plan.content
            .items
            .iter()
            .all(|i| i.kind == ItemKind::Unchanged),
        "{:?}",
        plan.content.items
    );
    assert_eq!(
        read(&env, "Duo (USA).m3u/Duo (USA).m3u"),
        "Duo (USA) (Disc 1).iso\nDuo (USA) (Disc 2).iso\n"
    );
}

#[test]
fn a_release_none_of_whose_discs_has_anything_to_build_has_no_m3u() {
    let mut env = Env::with(StorageFormat::LooseFolder, duo);
    audit_with_absent_optional(
        &mut env,
        &[
            (DUO[0], "Duo (USA) (Disc 1).iso"),
            (DUO[1], "Duo (USA) (Disc 2).iso"),
        ],
    );
    let folder = env.folder();
    let plan = env.built(&folder, env.selection(&DUO));

    assert!(plan.content.items.is_empty(), "{:?}", plan.content.items);
    assert!(env.files().is_empty(), "{:?}", env.files());
    let folder = env.store.library_folder(folder.id).unwrap();
    assert_eq!(folder.incomplete, None);
}

#[test]
fn a_disc_built_before_whose_track_is_gone_is_left_out_of_its_releases_m3u() {
    let mut env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    env.built(&folder, env.selection(&SAGA));
    audit_with_absent_optional(
        &mut env,
        &[
            (SAGA[0], "Saga (USA) (Disc 1).cue"),
            (SAGA[0], "Saga (USA) (Disc 1) (Track 1).bin"),
        ],
    );
    std::fs::remove_file(
        env.dir()
            .join("Saga (USA).m3u/Saga (USA) (Disc 1) (Track 1).bin"),
    )
    .unwrap();
    env.built(&folder, env.selection(&SAGA));

    assert_eq!(read(&env, M3U), "Saga (USA) (Disc 2).cue\n");
}

#[test]
fn a_disc_built_before_that_now_has_nothing_to_build_keeps_its_sbi_file_and_holds_none_of_its_release_back()
 {
    let mut env = Env::new(StorageFormat::LooseFolder);
    env.store.keep_sbi_pack(&sbi_pack(), SYSTEM).unwrap();
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        sbi: Some(true),
        ..Default::default()
    });
    let folder = env.folder();
    env.built(&folder, env.selection(&SAGA));
    let before = env.files();
    // Saga's Disc 1, which the pack has an SBI file for, now lists only optional ROMs, and no file holds them.
    audit_with_absent_optional(
        &mut env,
        &[
            (SAGA[0], "Saga (USA) (Disc 1).cue"),
            (SAGA[0], "Saga (USA) (Disc 1) (Track 1).bin"),
        ],
    );
    let plan = env.built(&folder, env.selection(&SAGA));

    assert!(
        plan.content
            .items
            .iter()
            .all(|i| i.kind == ItemKind::Unchanged),
        "{:?}",
        plan.content.items
    );
    assert_eq!(env.files(), before);
    assert_eq!(
        read(&env, M3U),
        "Saga (USA) (Disc 1).cue\nSaga (USA) (Disc 2).cue\n"
    );
}

#[test]
fn a_disc_with_nothing_to_build_has_no_sbi_file_and_holds_none_of_its_release_back() {
    let mut env = Env::new(StorageFormat::LooseFolder);
    env.store.keep_sbi_pack(&sbi_pack(), SYSTEM).unwrap();
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        sbi: Some(true),
        ..Default::default()
    });
    // Saga's Disc 1, which the pack has an SBI file for, lists only optional ROMs, and no file holds them.
    audit_with_absent_optional(
        &mut env,
        &[
            (SAGA[0], "Saga (USA) (Disc 1).cue"),
            (SAGA[0], "Saga (USA) (Disc 1) (Track 1).bin"),
        ],
    );
    let folder = env.folder();
    env.built(&folder, env.selection(&SAGA));

    assert_eq!(
        env.files(),
        [
            "Saga (USA).m3u/Saga (USA) (Disc 2) (Track 1).bin",
            "Saga (USA).m3u/Saga (USA) (Disc 2).cue",
            M3U,
        ]
    );
    assert_eq!(read(&env, M3U), "Saga (USA) (Disc 2).cue\n");
    let folder = env.store.library_folder(folder.id).unwrap();
    assert_eq!(folder.incomplete, None);
}

#[test]
fn a_cue_that_now_has_nothing_to_build_stays_with_its_track_and_in_its_releases_m3u() {
    let mut env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    env.built(&folder, env.selection(&SAGA));
    let before = env.files();
    // Only the cue sheet of Saga's Disc 1 is optional and gone from the source set: its track still builds.
    audit_with_absent_optional(&mut env, &[(SAGA[0], "Saga (USA) (Disc 1).cue")]);
    let plan = env.built(&folder, env.selection(&SAGA));

    assert!(
        plan.content
            .removals
            .iter()
            .all(|r| r.kind == RemovalKind::Leave),
        "{:?}",
        plan.content.removals
    );
    assert_eq!(env.files(), before);
    assert_eq!(
        read(&env, M3U),
        "Saga (USA) (Disc 1).cue\nSaga (USA) (Disc 2).cue\n"
    );
    assert!(env.kept(&folder).is_empty(), "{:?}", env.kept(&folder));
}

/// Builds Duo as ISOs, then audits it with the images of the discs numbered `absent` optional and gone from the source
/// set, and stores the system's games as `storage` says; returns the store, the folder, the Selection and the files
/// the first build wrote.
fn duo_built_then(
    absent: &[usize],
    storage: SystemStorage,
) -> (Env, LibraryFolder, i64, Vec<String>) {
    let mut env = Env::with(StorageFormat::LooseFolder, duo);
    let folder = env.folder();
    env.built(&folder, env.selection(&DUO));
    let before = env.files();
    let roms: Vec<(&str, String)> = absent
        .iter()
        .map(|&n| (DUO[n - 1], format!("{}.iso", DUO[n - 1])))
        .collect();
    let roms: Vec<(&str, &str)> = roms.iter().map(|(g, r)| (*g, r.as_str())).collect();
    audit_with_absent_optional(&mut env, &roms);
    env.set(storage);
    let selection = env.selection(&DUO);
    (env, folder, selection, before)
}

/// Asserts that building `selection` into `folder` leaves the release as `before` holds it, kept nothing aside, and
/// says why.
fn leaves_duo_as_it_is(env: &Env, folder: &LibraryFolder, selection: i64, before: &[String]) {
    let plan = env.built(folder, selection);
    assert_eq!(env.files(), before);
    assert_eq!(
        read(env, "Duo (USA).m3u/Duo (USA).m3u"),
        "Duo (USA) (Disc 1).iso\nDuo (USA) (Disc 2).iso\n"
    );
    assert!(env.kept(folder).is_empty(), "{:?}", env.kept(folder));
    assert!(
        plan.content
            .removals
            .iter()
            .all(|r| r.kind == RemovalKind::Leave),
        "{:?}",
        plan.content.removals
    );
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("Duo (USA) is left as it is")),
        "{:?}",
        plan.content.notes
    );
}

#[test]
fn a_release_whose_discs_now_have_nothing_to_build_is_left_as_it_is_when_its_format_changes() {
    let (env, folder, selection, before) = duo_built_then(
        &[1, 2],
        SystemStorage {
            format: Some(StorageFormat::Chd),
            ..Default::default()
        },
    );
    leaves_duo_as_it_is(&env, &folder, selection, &before);
}

#[test]
fn a_release_one_of_whose_discs_now_has_nothing_to_build_is_left_as_it_is_when_its_format_changes()
{
    let (env, folder, selection, before) = duo_built_then(
        &[1],
        SystemStorage {
            format: Some(StorageFormat::Chd),
            ..Default::default()
        },
    );
    leaves_duo_as_it_is(&env, &folder, selection, &before);
}

#[test]
fn a_release_with_a_file_gone_is_built_from_what_is_left_when_its_format_changes() {
    let Some(_) = chdman() else { return };
    let (env, folder, selection, _) = duo_built_then(
        &[1],
        SystemStorage {
            format: Some(StorageFormat::Chd),
            ..Default::default()
        },
    );
    std::fs::remove_file(env.dir().join("Duo (USA).m3u/Duo (USA) (Disc 2).iso")).unwrap();
    env.check(&folder);
    let plan = env.built(&folder, selection);

    assert!(
        !plan
            .content
            .notes
            .iter()
            .any(|n| n.contains("Duo (USA) is left as it is")),
        "{:?}",
        plan.content.notes
    );
    assert_eq!(
        env.files(),
        [
            "Duo (USA).m3u/Duo (USA) (Disc 1).iso",
            "Duo (USA).m3u/Duo (USA) (Disc 2).chd",
            "Duo (USA).m3u/Duo (USA).m3u",
        ]
    );
    assert_eq!(
        read(&env, "Duo (USA).m3u/Duo (USA).m3u"),
        "Duo (USA) (Disc 2).chd\n"
    );
}

#[test]
fn a_release_one_of_whose_discs_now_has_nothing_to_build_is_left_as_it_is_when_its_layout_changes()
{
    let mut env = Env::new(StorageFormat::LooseFolder);
    env.store.keep_sbi_pack(&sbi_pack(), SYSTEM).unwrap();
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        sbi: Some(true),
        ..Default::default()
    });
    let folder = env.folder();
    env.built(&folder, env.selection(&SAGA));
    let before = env.files();
    assert!(before.contains(&"Saga (USA).m3u/Saga (USA) (Disc 1).sbi".to_owned()));
    // Saga's Disc 1, which has an SBI file, now lists only optional ROMs, and no file holds them.
    audit_with_absent_optional(
        &mut env,
        &[
            (SAGA[0], "Saga (USA) (Disc 1).cue"),
            (SAGA[0], "Saga (USA) (Disc 1) (Track 1).bin"),
        ],
    );
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(DiscLayout::Flat),
        sbi: Some(true),
        ..Default::default()
    });
    let plan = env.built(&folder, env.selection(&SAGA));

    assert_eq!(env.files(), before);
    assert_eq!(
        read(&env, M3U),
        "Saga (USA) (Disc 1).cue\nSaga (USA) (Disc 2).cue\n"
    );
    assert!(env.kept(&folder).is_empty(), "{:?}", env.kept(&folder));
    assert!(
        items_of(&plan, SAGA[1])
            .iter()
            .all(|i| i.kind == ItemKind::Blocked),
        "{:?}",
        plan.content.items
    );
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("Saga (USA) is left as it is")),
        "{:?}",
        plan.content.notes
    );
}

/// Places Duo's discs in the folder under Single Copy, the Source Set's folder writable; then imports DAT Revision 2,
/// which lists no ROMs for Disc 1 and drops Disc 2, and audits. Returns the store, the folder and the files placed.
fn duo_placed_then_disc_1_romless_and_disc_2_gone() -> (Env, LibraryFolder, Vec<String>) {
    let mut env = Env::with(StorageFormat::LooseFolder, duo);
    crate::let_change(&env.store, SET);
    env.single_copy(true);
    let folder = env.folder();
    let plan = env.built(&folder, env.selection(&DUO));
    assert!(
        plan.content.items.iter().any(|i| i.kind == ItemKind::Place),
        "{:?}",
        plan.content.items
    );
    assert_eq!(env.store.placed_files(SET).unwrap().len(), 2);
    let before = env.files();
    let mut games: Vec<(&str, Vec<RomSpec>)> = games();
    games.push((DUO[0], Vec::new()));
    let dat = write_dat_from(
        &env.tmp.path().join("in"),
        "test-2.dat",
        "2",
        "Redump",
        &games,
    );
    env.sha256 = env.store.import_dat(&dat, None).unwrap().0.sha256;
    env.store
        .audit_source_set(
            SET,
            Some(&env.sha256),
            stage_select_engine::AuditEvidence::Full,
        )
        .unwrap();
    (env, folder, before)
}

/// A held release holds its Placed Games' files too: Disc 2, no longer selected, waits on the hold rather than going
/// home, which would leave the release's `.m3u` naming a file no longer there.
#[test]
fn a_placed_disc_no_longer_selected_stays_with_its_held_release() {
    let (env, folder, before) = duo_placed_then_disc_1_romless_and_disc_2_gone();
    let plan = env.plan(&folder, env.selection(&DUO[..1]));

    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("Duo (USA) is left as it is")),
        "{:?}",
        plan.content.notes
    );
    assert!(
        plan.content.returns.is_empty(),
        "{:?}",
        plan.content.returns
    );
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("Duo (USA) stays placed here")
                && n.contains(
                    "nothing of Duo (USA) moves while Duo (USA) (Disc 1) has nothing to build"
                )
                && n.contains("a later plan returns Duo (USA) to source set")),
        "{:?}",
        plan.content.notes
    );
    env.build(&plan);
    assert_eq!(env.files(), before);
    assert_eq!(
        read(&env, "Duo (USA).m3u/Duo (USA).m3u"),
        "Duo (USA) (Disc 1).iso\nDuo (USA) (Disc 2).iso\n"
    );
    assert_eq!(env.store.placed_files(SET).unwrap().len(), 2);
    assert!(env.kept(&folder).is_empty(), "{:?}", env.kept(&folder));
}

/// With Single Copy off, a held release's placed discs stay placed too: none goes home, nor is kept here as a copy.
#[test]
fn a_held_release_stays_placed_when_single_copy_is_turned_off() {
    let (env, folder, before) = duo_placed_then_disc_1_romless_and_disc_2_gone();
    env.single_copy(false);
    let plan = env.plan(&folder, env.selection(&DUO[..1]));

    assert!(
        plan.content.returns.is_empty(),
        "{:?}",
        plan.content.returns
    );
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("Duo (USA) stays placed here")
                && n.contains(
                    "nothing of Duo (USA) moves while Duo (USA) (Disc 1) has nothing to build"
                )
                && n.contains("a later plan returns Duo (USA) to source set")),
        "{:?}",
        plan.content.notes
    );
    env.build(&plan);
    assert_eq!(env.files(), before);
    assert_eq!(env.store.placed_files(SET).unwrap().len(), 2);
}

#[test]
fn a_disc_left_in_place_with_its_sbi_file_holds_none_of_its_release_back() {
    let mut env = Env::new(StorageFormat::LooseFolder);
    env.store.keep_sbi_pack(&sbi_pack(), SYSTEM).unwrap();
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        sbi: Some(true),
        ..Default::default()
    });
    let folder = env.folder();
    env.built(&folder, env.selection(&SAGA));
    let before = env.files();
    audit_with_absent_optional(
        &mut env,
        &[
            (SAGA[0], "Saga (USA) (Disc 1).cue"),
            (SAGA[0], "Saga (USA) (Disc 1) (Track 1).bin"),
        ],
    );
    // Disc 2's track goes missing from the library: it is built again, beside Disc 1 and its SBI file.
    let track = "Saga (USA).m3u/Saga (USA) (Disc 2) (Track 1).bin";
    std::fs::remove_file(env.dir().join(track)).unwrap();
    env.check(&folder);
    let plan = env.built(&folder, env.selection(&SAGA));

    assert!(
        plan.content
            .items
            .iter()
            .any(|i| i.target == track && i.kind.writes()),
        "{:?}",
        plan.content.items
    );
    assert!(
        !plan
            .content
            .notes
            .iter()
            .any(|n| n.contains("Saga (USA) is left as it is")),
        "{:?}",
        plan.content.notes
    );
    assert_eq!(env.files(), before);
    assert_eq!(
        read(&env, M3U),
        "Saga (USA) (Disc 1).cue\nSaga (USA) (Disc 2).cue\n"
    );
}

#[test]
fn the_flat_layout_puts_every_file_in_the_system_folder_and_writes_no_m3u() {
    let env = Env::new(StorageFormat::LooseFolder);
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(DiscLayout::Flat),
        ..Default::default()
    });
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);

    assert_eq!(
        env.files(),
        [
            "Atlas (USA).iso",
            "Orbit (USA) (Track 1).bin",
            "Orbit (USA) (Track 2).bin",
            "Orbit (USA).cue",
            "Saga (USA) (Disc 1) (Track 1).bin",
            "Saga (USA) (Disc 1).cue",
            "Saga (USA) (Disc 2) (Track 1).bin",
            "Saga (USA) (Disc 2).cue",
        ]
    );
}

#[test]
fn a_changed_m3u_is_drift_and_is_never_overwritten() {
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);
    std::fs::write(
        env.dir().join(M3U),
        "Saga (USA) (Disc 2).cue\nSaga (USA) (Disc 1).cue\n",
    )
    .unwrap();

    let found = outcomes(&env.check(&folder));
    assert_eq!(found[M3U], FileOutcome::Conflict, "{found:?}");
    let plan = env.plan(&folder, selection);
    let m3u = plan.content.items.iter().find(|i| i.target == M3U).unwrap();
    assert_eq!(m3u.kind, ItemKind::Conflict, "{m3u:?}");
}

#[test]
fn a_file_added_to_a_disc_layout_folder_is_found_by_a_check() {
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);
    std::fs::write(env.dir().join("Saga (USA).m3u/stray.txt"), b"stray").unwrap();

    let check = env.check(&folder);
    assert!(
        check
            .drift
            .iter()
            .any(|d| d.name == "Saga (USA).m3u/stray.txt"),
        "{:?}",
        check.drift
    );
}

#[test]
fn a_release_no_longer_selected_has_its_discs_and_m3u_kept_and_its_folders_removed() {
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    env.built(&folder, env.selection(&ALL));

    let fewer = env.selection(&[DVD]);
    let plan = env.plan(&folder, fewer);
    assert!(
        plan.content.blockers.is_empty(),
        "{:?}",
        plan.content.blockers
    );
    env.build(&plan);

    assert_eq!(env.files(), ["Atlas (USA).iso"]);
    let mut expected: Vec<&str> = ES_DE_LOOSE
        .iter()
        .copied()
        .filter(|f| *f != "Atlas (USA).iso")
        .collect();
    expected.sort();
    assert_eq!(env.kept(&folder), expected);
    assert!(env.dir().join(RETENTION).is_dir());
    assert!(!env.dir().join(MULTIDISC).exists());
    assert!(!env.dir().join("Orbit (USA).cue").exists());
}

#[test]
fn a_disc_built_as_torrentzip_is_laid_out_once_the_policy_stores_it_loose() {
    let env = Env::new(StorageFormat::TorrentZip);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);
    assert_eq!(
        env.files(),
        [
            "Atlas (USA).zip",
            "Orbit (USA).zip",
            "Saga (USA) (Disc 1).zip",
            "Saga (USA) (Disc 2).zip",
        ]
    );

    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        ..Default::default()
    });
    let plan = env.plan(&folder, selection);
    assert_converts_each_zip(&plan);
    env.build(&plan);
    assert_eq!(env.files(), ES_DE_LOOSE);
    // Each ZIP is kept aside once the files it was converted to are in place.
    assert_eq!(
        env.kept(&folder),
        [
            "Atlas (USA).zip",
            "Orbit (USA).zip",
            "Saga (USA) (Disc 1).zip",
            "Saga (USA) (Disc 2).zip",
        ]
    );
}

/// Asserts that `plan` converts each disc's TorrentZip to its loose files: the first file of the disc names the ZIP,
/// and no removal sets the ZIP aside as replaced.
fn assert_converts_each_zip(plan: &Plan) {
    for game in [DVD, CD, SAGA[0], SAGA[1]] {
        let zip = format!("{game}.zip");
        let items = items_of(plan, game);
        let converts: Vec<&str> = items
            .iter()
            .flat_map(|i| &i.converts)
            .map(|k| k.name.as_str())
            .collect();
        assert_eq!(converts, [zip.as_str()], "{game}: {items:#?}");
        assert_eq!(
            items[0].converts.len(),
            1,
            "{game}: its first file reads the ZIP"
        );
        assert!(
            !plan.content.removals.iter().any(|r| r.target == zip),
            "{game}: {:#?}",
            plan.content.removals
        );
    }
}

/// The files of a disc, by its game: those of the ES-DE layout, loose.
fn loose_files_of(game: &str) -> Vec<&'static str> {
    ES_DE_LOOSE
        .iter()
        .copied()
        .filter(|f| f.contains(&format!("{game}.")) || f.contains(&format!("{game} (")))
        .collect()
}

#[test]
fn with_delete_originals_on_a_disc_converted_from_torrentzip_to_loose_files_has_its_zip_deleted() {
    let env = Env::new(StorageFormat::TorrentZip);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);

    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        delete_originals: Some(true),
        ..Default::default()
    });
    let plan = env.plan(&folder, selection);
    assert_converts_each_zip(&plan);
    let job = env.run(&plan);

    assert_eq!(job.state, JobState::Succeeded, "{job:?}");
    assert_eq!(env.files(), ES_DE_LOOSE);
    assert!(env.kept(&folder).is_empty(), "{:?}", env.kept(&folder));
    let items = env.items(&job);
    for game in [DVD, CD, SAGA[0], SAGA[1]] {
        let zip = format!("{game}.zip");
        let removal = items.iter().find(|i| i.target == zip).unwrap();
        let note = removal.error.as_deref().unwrap_or_default();
        assert!(note.contains("was deleted once"), "{removal:?}");
        // It names the file it was converted to, or how many of them.
        let files = loose_files_of(game);
        let named = match files.as_slice() {
            [only] => only.to_string(),
            _ => format!("the {} files of {game}", files.len()),
        };
        assert!(note.contains(&named), "{named}: {removal:?}");
    }
}

/// Builds every game as a TorrentZip, then imports a newer revision listing another second track for Orbit, under
/// the same name, which the Source Set now holds, and stores the games loose: Orbit's loose files hold other ROMs than
/// its ZIP, so the ZIP is replaced, not converted. `delete` is Delete Originals After Conversion.
fn built_as_zips_then_orbit_revised(delete: bool) -> (Env, LibraryFolder) {
    let mut env = Env::new(StorageFormat::TorrentZip);
    let folder = env.folder();
    env.built(&folder, env.selection(&ALL));
    let track = rom("Orbit (USA) (Track 2).bin", &noise(40, 2352 * 200));
    write_loose_folder(
        &env.tmp.path().join("roots/sets").join(SET),
        CD,
        std::slice::from_ref(&track),
    );
    let mut newer = games();
    newer.iter_mut().find(|(g, _)| *g == CD).unwrap().1[2] = track;
    let dat = write_dat_from(
        &env.tmp.path().join("in"),
        "test-2.dat",
        "2",
        "Redump",
        &newer,
    );
    env.sha256 = env.store.import_dat(&dat, None).unwrap().0.sha256;
    env.store
        .audit_source_set(
            SET,
            Some(&env.sha256),
            stage_select_engine::AuditEvidence::Full,
        )
        .unwrap();
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        delete_originals: Some(delete),
        ..Default::default()
    });
    (env, folder)
}

/// The Build item seq of each file `plan` writes, by its game, in the order the Build writes them.
fn written_seqs(plan: &Plan) -> Vec<(&str, i64)> {
    plan.content
        .items
        .iter()
        .filter(|i| i.kind.writes())
        .enumerate()
        .map(|(seq, i)| (i.game.as_str(), seq as i64))
        .collect()
}

#[test]
fn a_disc_whose_roms_differ_from_its_torrentzip_is_replaced_not_converted() {
    let (env, folder) = built_as_zips_then_orbit_revised(true);
    let plan = env.plan(&folder, env.selection(&ALL));
    let orbit = items_of(&plan, CD);
    assert!(orbit.iter().all(|i| i.converts.is_empty()), "{orbit:#?}");
    let removal = plan
        .content
        .removals
        .iter()
        .find(|r| r.target == "Orbit (USA).zip")
        .unwrap();
    assert_eq!(
        (removal.kind, removal.converts_to.as_deref()),
        (RemovalKind::Keep, None),
        "{removal:?}"
    );
    let job = env.run(&plan);

    assert_eq!(job.state, JobState::Succeeded, "{job:?}");
    // Delete Originals After Conversion never applies to a replacement: the ZIP is only kept aside.
    assert_eq!(env.kept(&folder), ["Orbit (USA).zip"]);
}

#[test]
fn a_build_cancelled_once_a_games_files_are_in_place_has_set_aside_the_file_they_replace_and_left_the_next_game()
 {
    let (env, folder) = built_as_zips_then_orbit_revised(false);
    let plan = env.plan(&folder, env.selection(&ALL));
    let seqs = written_seqs(&plan);
    let orbit = seqs.iter().filter(|(g, _)| *g == CD).map(|(_, s)| *s);
    let last = orbit.clone().max().unwrap();
    // The games written after Orbit, which the cancel comes before.
    let after: Vec<&str> = seqs
        .iter()
        .filter(|(_, s)| *s > last)
        .map(|(g, _)| *g)
        .collect();
    assert!(!after.is_empty(), "{seqs:?}");
    let ended = env.build_cancelled_at(&plan, move |f| {
        f == stage_select_store::Fault::AfterPublish(last)
    });

    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    // Orbit is wholly new: its loose files are in place, and the ZIP they replace is kept aside.
    let files = env.files();
    assert!(!files.iter().any(|f| f == "Orbit (USA).zip"), "{files:?}");
    assert!(
        files
            .iter()
            .filter(|f| f.starts_with("Orbit (USA).cue/"))
            .count()
            == 3,
        "{files:?}"
    );
    assert!(
        env.kept(&folder).iter().any(|k| k == "Orbit (USA).zip"),
        "{:?}",
        env.kept(&folder)
    );
    // The next game is wholly old.
    for game in after {
        let release = stage_select_api::storage::release_of(game);
        assert!(
            files
                .iter()
                .any(|f| !f.contains('/') && f.starts_with(&release) && f.ends_with(".zip")),
            "{game}: {files:?}"
        );
        assert!(
            !files
                .iter()
                .any(|f| f.contains('/') && f.starts_with(&release)),
            "{game}: {files:?}"
        );
    }
}

#[test]
fn a_build_whose_replaced_file_changed_since_the_plan_ends_failed_and_names_it() {
    let (env, folder) = built_as_zips_then_orbit_revised(false);
    let plan = env.plan(&folder, env.selection(&ALL));
    let first = written_seqs(&plan)
        .into_iter()
        .find(|(g, _)| *g == CD)
        .unwrap()
        .1;
    let zip = env.dir().join("Orbit (USA).zip");
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.claim_job().unwrap().unwrap();
    // Touched once Orbit's first loose file is in place, before the ZIP it replaces is set aside.
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == stage_select_store::Fault::AfterPublish(first) {
                std::fs::File::options()
                    .write(true)
                    .open(&zip)
                    .unwrap()
                    .set_modified(
                        std::time::SystemTime::now() - std::time::Duration::from_secs(3600),
                    )
                    .unwrap();
            }
        })));
    let ended = env.store.run_build_job(job.id, None).unwrap();
    env.store.hook_faults(None);

    assert_eq!(ended.state, JobState::Failed, "{ended:?}");
    let error = ended.error.as_deref().unwrap();
    assert!(
        error.contains("Orbit (USA).zip was not set aside: it changed since you approved the plan"),
        "{error}"
    );
    let build = env.store.build_of_job(ended.id).unwrap().unwrap();
    assert_eq!(build.state, stage_select_api::build::BuildState::Failed);
    // Every other game was still built, and the ZIP is left where it is.
    assert!(env.files().iter().any(|f| f == "Orbit (USA).zip"));
    let items = env.items(&ended);
    assert!(
        items
            .iter()
            .filter(|i| i.target != "Orbit (USA).zip")
            .all(|i| i.state == ItemState::Applied),
        "{items:#?}"
    );
}

#[test]
fn a_disc_converted_from_loose_files_to_torrentzip_has_each_loose_file_deleted() {
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);

    env.set(SystemStorage {
        format: Some(StorageFormat::TorrentZip),
        delete_originals: Some(true),
        ..Default::default()
    });
    let plan = env.plan(&folder, selection);
    let orbit = items_of(&plan, CD);
    assert_eq!(orbit.len(), 1, "{orbit:#?}");
    let mut converts: Vec<&str> = orbit[0].converts.iter().map(|k| k.name.as_str()).collect();
    converts.sort();
    assert_eq!(converts, loose_files_of(CD));
    let job = env.run(&plan);

    assert_eq!(job.state, JobState::Succeeded, "{job:?}");
    assert_eq!(
        env.files(),
        [
            "Atlas (USA).zip",
            "Orbit (USA).zip",
            "Saga (USA) (Disc 1).zip",
            "Saga (USA) (Disc 2).zip",
        ]
    );
    // Only the playlist, which no ZIP holds, is kept aside.
    assert_eq!(env.kept(&folder), [M3U]);
}

#[test]
fn a_build_cancelled_inside_a_disc_converted_to_loose_files_leaves_its_zip_and_the_next_build_finishes_it()
 {
    let env = Env::new(StorageFormat::TorrentZip);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        delete_originals: Some(true),
        ..Default::default()
    });
    let plan = env.plan(&folder, selection);
    // Cancelled once Orbit's first loose file is written, before its second.
    let first = plan
        .content
        .items
        .iter()
        .position(|i| i.game == CD)
        .unwrap() as i64;
    let ended = env.build_cancelled_at(&plan, move |f| {
        f == stage_select_store::Fault::Staged(first)
    });

    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    let files = env.files();
    assert!(files.iter().any(|f| f == "Orbit (USA).zip"), "{files:?}");
    assert!(
        !files.iter().any(|f| f.starts_with("Orbit (USA).cue/")),
        "{files:?}"
    );
    assert!(
        !env.kept(&folder).iter().any(|k| k == "Orbit (USA).zip"),
        "{:?}",
        env.kept(&folder)
    );

    let again = env.plan(&folder, selection);
    let converts: Vec<&str> = items_of(&again, CD)
        .iter()
        .flat_map(|i| &i.converts)
        .map(|k| k.name.as_str())
        .collect();
    assert_eq!(converts, ["Orbit (USA).zip"], "{:#?}", again.content);
    let job = env.run(&again);
    assert_eq!(job.state, JobState::Succeeded, "{job:?}");
    assert_eq!(env.files(), ES_DE_LOOSE);
    assert!(env.kept(&folder).is_empty(), "{:?}", env.kept(&folder));
}

#[test]
fn a_zip_left_by_a_conversion_the_service_stopped_once_its_loose_files_were_in_place_is_deleted_by_the_next_build()
 {
    let env = Env::new(StorageFormat::TorrentZip);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        delete_originals: Some(true),
        ..Default::default()
    });
    let plan = env.plan(&folder, selection);
    let last = plan
        .content
        .items
        .iter()
        .rposition(|i| i.game == CD)
        .unwrap() as i64;
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.claim_job().unwrap().unwrap();
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == stage_select_store::Fault::AfterPublish(last) {
                panic!("killed at {fault:?}");
            }
        })));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.run_build_job(job.id, None)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err(), "{ran:?}");
    // The service starts again, and recovers.
    let Env { tmp, store, sha256 } = env;
    let path = store.dir().to_path_buf();
    drop(store);
    let store = Store::open(&path).unwrap();
    store.recover_jobs(WORKERS).unwrap();
    assert!(store.recover_builds().unwrap().is_empty());
    let env = Env { tmp, store, sha256 };
    let files = env.files();
    assert!(files.iter().any(|f| f == "Orbit (USA).zip"), "{files:?}");
    for file in loose_files_of(CD) {
        assert!(files.iter().any(|f| f == file), "{file}: {files:?}");
    }

    let next = env.plan(&folder, selection);
    assert!(
        items_of(&next, CD)
            .iter()
            .all(|i| i.kind == ItemKind::Unchanged),
        "{:#?}",
        items_of(&next, CD)
    );
    let removal = next
        .content
        .removals
        .iter()
        .find(|r| r.target == "Orbit (USA).zip")
        .unwrap();
    assert_eq!(
        (removal.kind, removal.converts_to.as_deref()),
        (
            RemovalKind::Keep,
            Some(items_of(&next, CD)[0].target.as_str())
        ),
        "{removal:?}"
    );
    let job = env.run(&next);
    assert_eq!(job.state, JobState::Succeeded, "{job:?}");
    assert_eq!(env.files(), ES_DE_LOOSE);
    assert!(env.kept(&folder).is_empty(), "{:?}", env.kept(&folder));
}

/// Places every disc in the folder as TorrentZip under Single Copy, then stores the system loose, as an ES-DE disc
/// layout: each Placed Game is now in a format its folder no longer stores.
fn placed_as_torrentzip_then_loose(delete_originals: bool) -> (Env, LibraryFolder, i64) {
    let env = Env::new(StorageFormat::TorrentZip);
    crate::let_change(&env.store, SET);
    env.single_copy(true);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    let plan = env.built(&folder, selection);
    assert!(
        plan.content.items.iter().all(|i| i.kind == ItemKind::Place),
        "{:#?}",
        plan.content.items
    );
    assert_eq!(placed(&env), ZIPS);
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        delete_originals: Some(delete_originals),
        ..Default::default()
    });
    (env, folder, selection)
}

/// Each disc's TorrentZip, by its path in the folder.
const ZIPS: [&str; 4] = [
    "Atlas (USA).zip",
    "Orbit (USA).zip",
    "Saga (USA) (Disc 1).zip",
    "Saga (USA) (Disc 2).zip",
];

/// The paths of the source set's Placed Games' files.
fn placed(env: &Env) -> Vec<String> {
    let mut placed: Vec<String> = env
        .store
        .placed_files(SET)
        .unwrap()
        .into_iter()
        .map(|p| p.path)
        .collect();
    placed.sort();
    placed
}

/// The ES-DE layout's loose files, but its `.m3u`, which the source set doesn't hold: what each Placed Game is once
/// it is converted where it is placed.
fn placed_loose() -> Vec<String> {
    ES_DE_LOOSE
        .iter()
        .filter(|f| **f != M3U)
        .map(|f| f.to_string())
        .collect()
}

/// A fresh audit of the source set finds every disc Complete, reading each where it is placed.
fn audits_complete(env: &Env) {
    let report = env
        .store
        .audit_source_set(SET, None, stage_select_engine::AuditEvidence::Full)
        .unwrap()
        .report;
    for game in ALL {
        let found = report.games.iter().find(|g| g.name == game).unwrap();
        assert_eq!(
            found.status,
            stage_select_api::report::GameStatus::Complete,
            "{game}: {report:#?}"
        );
    }
    for e in &report.entries {
        assert!(
            e.path.starts_with(".stage-select/placed/"),
            "every disc is read where it is placed: {e:?}"
        );
    }
}

#[test]
fn a_disc_placed_as_torrentzip_is_converted_where_it_is_placed_once_the_policy_stores_it_loose() {
    let (env, folder, selection) = placed_as_torrentzip_then_loose(false);

    let plan = env.plan(&folder, selection);
    assert!(
        !plan
            .content
            .items
            .iter()
            .any(|i| matches!(i.kind, ItemKind::Blocked | ItemKind::Place)),
        "{:#?}",
        plan.content.items
    );
    assert_converts_each_zip(&plan);
    assert!(
        plan.content.returns.is_empty(),
        "{:?}",
        plan.content.returns
    );
    assert!(
        plan.content.notes.iter().any(|n| n.starts_with(
            "4 games placed here from source set Test - System are converted where they are placed"
        )),
        "{:?}",
        plan.content.notes
    );
    env.build(&plan);

    assert_eq!(env.files(), ES_DE_LOOSE);
    // Its Placement follows its new files, and each ZIP is a kept file of the folder.
    assert_eq!(placed(&env), placed_loose());
    assert_eq!(env.kept(&folder), ZIPS);
    all_unchanged(&env, &folder, selection);
    audits_complete(&env);
    all_unchanged(&env, &folder, selection);
}

#[test]
fn a_disc_converted_where_it_is_placed_is_named_by_its_new_files_in_the_latest_audit() {
    let (env, folder, selection) = placed_as_torrentzip_then_loose(false);
    env.built(&folder, selection);

    // Not audited since: the latest audit names each Game's new placed files, not its ZIP.
    latest_audit_names_placed_loose(&env);

    // So a plan that has to write each Game again finds its source where it is placed.
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(DiscLayout::Flat),
        ..Default::default()
    });
    let plan = env.plan(&folder, selection);
    assert!(
        !plan
            .content
            .items
            .iter()
            .any(|i| i.kind == ItemKind::NoSource),
        "{:#?}",
        plan.content.items
    );
}

/// The source set's latest audit names each Placed Game's loose files, and no ZIP, one matched Entry for each ROM
/// with the evidence it was written from.
fn latest_audit_names_placed_loose(env: &Env) {
    latest_audit_names_placed(env, &placed_loose());
}

/// The source set's latest audit names each Placed Game's files at `paths`, and nothing else, one matched Entry for
/// each ROM with the evidence it was written from.
fn latest_audit_names_placed(env: &Env, paths: &[String]) {
    let latest = &env.store.history(SET).unwrap()[0];
    let report = env.store.report(latest.id).unwrap();
    let mut named: Vec<String> = report
        .entries
        .iter()
        .map(|e| {
            stage_select_api::storage::split_placed(&e.path)
                .map_or_else(|| e.path.clone(), |(_, rel)| rel.to_owned())
        })
        .collect();
    named.sort();
    named.dedup();
    assert_eq!(named, paths, "{:#?}", report.entries);
    for e in &report.entries {
        assert!(
            e.finding == stage_select_api::report::Finding::Matched
                && e.evidence.is_some()
                && e.roms.len() == 1,
            "each ROM matched, with the evidence it was written from: {e:?}"
        );
    }
}

/// The next plan of `folder` keeps every file as it is, and removes nothing.
fn all_unchanged(env: &Env, folder: &LibraryFolder, selection: i64) {
    let next = env.plan(folder, selection);
    assert!(
        next.content
            .items
            .iter()
            .all(|i| i.kind == ItemKind::Unchanged),
        "{:#?}",
        next.content.items
    );
    assert!(
        next.content.removals.is_empty(),
        "{:#?}",
        next.content.removals
    );
}

/// Approves and runs `plan`, stopping the service at the first fault `at` matches, then starts it again and recovers.
fn killed_at(
    env: Env,
    plan: &Plan,
    at: impl Fn(stage_select_store::Fault) -> bool + Send + Sync + 'static,
) -> Env {
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.claim_job().unwrap().unwrap();
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if at(fault) {
                panic!("killed at {fault:?}");
            }
        })));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.run_build_job(job.id, None)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err(), "{ran:?}");
    let Env { tmp, store, sha256 } = env;
    let path = store.dir().to_path_buf();
    drop(store);
    let store = Store::open(&path).unwrap();
    store.recover_jobs(WORKERS).unwrap();
    assert!(store.recover_builds().unwrap().is_empty());
    Env { tmp, store, sha256 }
}

#[test]
fn a_disc_placed_by_a_cancelled_build_is_converted_where_it_is_placed() {
    let env = Env::new(StorageFormat::TorrentZip);
    crate::let_change(&env.store, SET);
    env.single_copy(true);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    let plan = env.plan(&folder, selection);
    // Cancelled once the first disc is placed: the folder has no current build.
    let ended = env.build_cancelled_at(&plan, |f| f == stage_select_store::Fault::PlaceRecorded(0));
    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    let first = format!("{}.zip", plan.content.items[0].game);
    assert_eq!(placed(&env), std::slice::from_ref(&first));
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        ..Default::default()
    });

    let plan = env.plan(&folder, selection);
    let converts: Vec<&str> = plan
        .content
        .items
        .iter()
        .flat_map(|i| &i.converts)
        .map(|k| k.name.as_str())
        .collect();
    assert_eq!(converts, [first.as_str()], "{:#?}", plan.content.items);
    env.build(&plan);

    assert_eq!(env.files(), ES_DE_LOOSE);
    assert_eq!(placed(&env), placed_loose());
    assert_eq!(env.kept(&folder), [first]);
    all_unchanged(&env, &folder, selection);
    audits_complete(&env);
}

#[test]
fn a_build_cancelled_inside_a_placed_disc_it_converts_leaves_its_zip_placed_and_the_next_build_finishes_it()
 {
    let (env, folder, selection) = placed_as_torrentzip_then_loose(false);
    let plan = env.plan(&folder, selection);
    // Cancelled once Orbit's first loose file is staged, before its second.
    let first = plan
        .content
        .items
        .iter()
        .position(|i| i.game == CD)
        .unwrap() as i64;
    let ended = env.build_cancelled_at(&plan, move |f| {
        f == stage_select_store::Fault::Staged(first)
    });

    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    let files = env.files();
    assert!(files.iter().any(|f| f == "Orbit (USA).zip"), "{files:?}");
    assert!(
        !files.iter().any(|f| f.starts_with("Orbit (USA).cue/")),
        "{files:?}"
    );
    assert!(
        placed(&env).iter().any(|p| p == "Orbit (USA).zip"),
        "{:?}",
        placed(&env)
    );
    assert!(
        !env.kept(&folder).iter().any(|k| k == "Orbit (USA).zip"),
        "{:?}",
        env.kept(&folder)
    );

    let again = env.plan(&folder, selection);
    let converts: Vec<&str> = items_of(&again, CD)
        .iter()
        .flat_map(|i| &i.converts)
        .map(|k| k.name.as_str())
        .collect();
    assert_eq!(converts, ["Orbit (USA).zip"], "{:#?}", again.content);
    env.build(&again);
    assert_eq!(env.files(), ES_DE_LOOSE);
    assert_eq!(placed(&env), placed_loose());
    assert_eq!(env.kept(&folder), ZIPS);
    audits_complete(&env);
}

#[test]
fn a_placed_zip_left_by_a_conversion_the_service_stopped_once_its_loose_files_were_in_place_stays_placed_until_the_next_build()
 {
    let (env, folder, selection) = placed_as_torrentzip_then_loose(false);
    let plan = env.plan(&folder, selection);
    let last = plan
        .content
        .items
        .iter()
        .rposition(|i| i.game == CD)
        .unwrap() as i64;
    let env = killed_at(env, &plan, move |f| {
        f == stage_select_store::Fault::AfterPublish(last)
    });
    let files = env.files();
    assert!(files.iter().any(|f| f == "Orbit (USA).zip"), "{files:?}");
    for file in loose_files_of(CD) {
        assert!(files.iter().any(|f| f == file), "{file}: {files:?}");
    }
    // Its loose files aren't verified yet, so its ZIP is still its placed copy.
    assert!(
        placed(&env).iter().any(|p| p == "Orbit (USA).zip"),
        "{:?}",
        placed(&env)
    );

    let next = env.plan(&folder, selection);
    assert!(
        items_of(&next, CD)
            .iter()
            .all(|i| i.kind == ItemKind::Unchanged),
        "{:#?}",
        items_of(&next, CD)
    );
    let removal = next
        .content
        .removals
        .iter()
        .find(|r| r.target == "Orbit (USA).zip")
        .unwrap();
    assert_eq!(
        (removal.kind, removal.converts_to.as_deref()),
        (
            RemovalKind::Keep,
            Some(items_of(&next, CD)[0].target.as_str())
        ),
        "{removal:?}"
    );
    env.build(&next);
    assert_eq!(env.files(), ES_DE_LOOSE);
    assert_eq!(placed(&env), placed_loose());
    assert_eq!(env.kept(&folder), ZIPS);
    latest_audit_names_placed_loose(&env);
    audits_complete(&env);
}

#[test]
fn a_placed_zip_the_service_stopped_before_setting_aside_once_its_loose_files_were_placed_is_set_aside_by_the_next_build()
 {
    let (env, folder, selection) = placed_as_torrentzip_then_loose(false);
    let plan = env.plan(&folder, selection);
    let env = killed_at(env, &plan, |f| {
        matches!(f, stage_select_store::Fault::BeforeKeep(_))
    });
    // One disc's loose files are placed, and so is its ZIP, still in the folder.
    let both = placed(&env);
    assert!(both.len() > ZIPS.len(), "{both:?}");
    for zip in ZIPS {
        assert!(both.iter().any(|p| p == zip), "{zip}: {both:?}");
    }
    assert!(env.kept(&folder).is_empty(), "{:?}", env.kept(&folder));

    let next = env.plan(&folder, selection);
    assert!(
        !next
            .content
            .removals
            .iter()
            .any(|r| r.kind == RemovalKind::Leave),
        "{:#?}",
        next.content.removals
    );
    env.build(&next);
    assert_eq!(env.files(), ES_DE_LOOSE);
    assert_eq!(placed(&env), placed_loose());
    assert_eq!(env.kept(&folder), ZIPS);
    audits_complete(&env);
}

/// Places every disc in the folder loose in the ES-DE layout under Single Copy, converted there from TorrentZip as
/// #427 does when `converted`, else placed loose from the start, audits the source set, then gives the system the flat
/// layout: each Placed Game is in the right format but the wrong layout.
fn placed_es_de_then_flat(converted: bool) -> (Env, LibraryFolder, i64) {
    let (env, folder, selection) = match converted {
        true => {
            let (env, folder, selection) = placed_as_torrentzip_then_loose(false);
            env.built(&folder, selection);
            (env, folder, selection)
        }
        false => {
            let env = Env::new(StorageFormat::LooseFolder);
            crate::let_change(&env.store, SET);
            env.single_copy(true);
            let folder = env.folder();
            let selection = env.selection(&ALL);
            let plan = env.built(&folder, selection);
            assert!(
                plan.content
                    .items
                    .iter()
                    .filter(|i| i.generated.is_none())
                    .all(|i| i.kind == ItemKind::Place),
                "{:#?}",
                plan.content.items
            );
            (env, folder, selection)
        }
    };
    assert_eq!(placed(&env), placed_loose());
    audits_complete(&env);
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(DiscLayout::Flat),
        ..Default::default()
    });
    (env, folder, selection)
}

/// The inode of each file in the folder, by its name without its layout folder.
fn inodes_by_leaf(env: &Env) -> BTreeMap<String, u64> {
    use std::os::unix::fs::MetadataExt;
    env.files()
        .into_iter()
        .map(|f| {
            let ino = std::fs::metadata(env.dir().join(&f)).unwrap().ino();
            (f.rsplit('/').next().unwrap().to_owned(), ino)
        })
        .collect()
}

/// The plan of `folder` renames each Placed Game's ES-DE files where they are placed, holding nothing back and
/// leaving no placed file as it is; its Build leaves every disc placed in the flat layout, each file the very one it
/// was, with nothing kept aside but the `.m3u` the flat layout doesn't write, and a fresh audit finds every disc
/// Complete where it is placed.
fn renamed_to_flat(env: &Env, folder: &LibraryFolder, selection: i64) {
    let before = inodes_by_leaf(env);
    let kept = env.kept(folder);
    let plan = env.plan(folder, selection);
    assert!(
        !plan
            .content
            .items
            .iter()
            .any(|i| matches!(i.kind, ItemKind::Blocked | ItemKind::Place)),
        "{:#?}",
        plan.content.items
    );
    assert!(
        !plan
            .content
            .removals
            .iter()
            .any(|r| r.kind == RemovalKind::Leave),
        "{:#?}",
        plan.content.removals
    );
    assert!(
        plan.content.notes.iter().any(|n| n.starts_with(
            "3 games placed here from source set Test - System are renamed where they are placed"
        )),
        "{:?}",
        plan.content.notes
    );
    env.build(&plan);

    assert_eq!(env.files(), FLAT_LOOSE);
    assert_eq!(placed(env), FLAT_LOOSE);
    let after = inodes_by_leaf(env);
    for (name, ino) in &after {
        assert_eq!(before.get(name), Some(ino), "{name} is renamed, not copied");
    }
    let mut kept_now = kept.clone();
    kept_now.push(M3U.to_owned());
    kept_now.sort();
    assert_eq!(env.kept(folder), kept_now);
    // Not audited since: the latest audit names each Game's files by their new names.
    latest_audit_names_placed(env, &FLAT_LOOSE.map(str::to_owned));
    all_unchanged(env, folder, selection);
    audits_complete(env);
    all_unchanged(env, folder, selection);
}

#[test]
fn a_disc_converted_to_es_de_where_it_is_placed_is_renamed_where_it_is_placed_once_the_layout_is_flat()
 {
    let (env, folder, selection) = placed_es_de_then_flat(true);
    renamed_to_flat(&env, &folder, selection);
}

#[test]
fn a_disc_placed_loose_in_the_es_de_layout_is_renamed_where_it_is_placed_once_the_layout_is_flat() {
    let (env, folder, selection) = placed_es_de_then_flat(false);
    renamed_to_flat(&env, &folder, selection);
}

#[test]
fn a_disc_placed_loose_in_the_flat_layout_is_renamed_where_it_is_placed_once_the_layout_is_es_de() {
    let env = Env::new(StorageFormat::LooseFolder);
    crate::let_change(&env.store, SET);
    env.single_copy(true);
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(DiscLayout::Flat),
        ..Default::default()
    });
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);
    assert_eq!(placed(&env), FLAT_LOOSE);
    let before = inodes_by_leaf(&env);
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(DiscLayout::EsDe),
        ..Default::default()
    });

    let plan = env.plan(&folder, selection);
    assert!(
        !plan
            .content
            .items
            .iter()
            .any(|i| matches!(i.kind, ItemKind::Blocked | ItemKind::Place)),
        "{:#?}",
        plan.content.items
    );
    env.build(&plan);

    assert_eq!(env.files(), ES_DE_LOOSE);
    assert_eq!(placed(&env), placed_loose());
    for (name, ino) in inodes_by_leaf(&env) {
        if name != "Saga (USA).m3u" {
            assert_eq!(
                before.get(&name),
                Some(&ino),
                "{name} is renamed, not copied"
            );
        }
    }
    assert!(env.kept(&folder).is_empty(), "{:?}", env.kept(&folder));
    all_unchanged(&env, &folder, selection);
    audits_complete(&env);
}

/// Every disc has a placed copy, and each placed file the store records is in the folder, the very file it recorded.
fn placements_match_disk(env: &Env) {
    use std::os::unix::fs::MetadataExt;
    let placed = env.store.placed_files(SET).unwrap();
    for game in ALL {
        assert!(
            placed.iter().any(|p| p.game == game),
            "{game} has a placed copy: {placed:#?}"
        );
    }
    for p in &placed {
        let found = std::fs::metadata(env.dir().join(&p.path));
        assert!(
            found.as_ref().is_ok_and(|m| m.ino() == p.ino),
            "{} is in the folder as it is placed: {found:?}; {:?}",
            p.path,
            env.files()
        );
    }
}

/// The plan of `folder` finishes the switch to the flat layout: its Build leaves every disc placed in the flat layout,
/// and a fresh audit finds every disc Complete where it is placed.
fn finishes_flat(env: &Env, folder: &LibraryFolder, selection: i64) {
    let next = env.plan(folder, selection);
    assert!(
        !next
            .content
            .items
            .iter()
            .any(|i| matches!(i.kind, ItemKind::Blocked | ItemKind::Conflict)),
        "{:#?}",
        next.content.items
    );
    assert!(
        !next
            .content
            .removals
            .iter()
            .any(|r| r.kind == RemovalKind::Leave),
        "{:#?}",
        next.content.removals
    );
    env.build(&next);
    assert_eq!(env.files(), FLAT_LOOSE);
    assert_eq!(placed(env), FLAT_LOOSE);
    all_unchanged(env, folder, selection);
    audits_complete(env);
}

/// The sequence numbers of the Build's items for `game`'s files in `plan`, in order.
fn seqs_of(plan: &Plan, game: &str) -> Vec<i64> {
    plan.content
        .items
        .iter()
        .filter(|i| i.kind.writes() || i.kind == ItemKind::Adopt)
        .enumerate()
        .filter(|(_, i)| i.game == game)
        .map(|(seq, _)| seq as i64)
        .collect()
}

#[test]
fn a_build_cancelled_between_two_placed_releases_it_renames_leaves_each_where_its_placements_say() {
    let (env, folder, selection) = placed_es_de_then_flat(false);
    let plan = env.plan(&folder, selection);
    let last = *seqs_of(&plan, CD).last().unwrap();
    let ended = env.build_cancelled_at(&plan, move |f| {
        f == stage_select_store::Fault::AfterPublish(last)
    });
    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    // Orbit is renamed, and the next release isn't begun.
    let files = env.files();
    for file in ["Orbit (USA) (Track 1).bin", "Orbit (USA).cue"] {
        assert!(files.iter().any(|f| f == file), "{file}: {files:?}");
    }
    assert!(
        files.iter().any(|f| f.starts_with("Saga (USA).m3u/")),
        "{files:?}"
    );
    placements_match_disk(&env);
    finishes_flat(&env, &folder, selection);
}

#[test]
fn a_build_stopped_before_a_placed_release_it_renames_commits_leaves_it_as_it_is_placed() {
    let (env, folder, selection) = placed_es_de_then_flat(false);
    let plan = env.plan(&folder, selection);
    let last = *seqs_of(&plan, CD).last().unwrap();
    let env = killed_at(env, &plan, move |f| {
        f == stage_select_store::Fault::Staged(last)
    });
    assert_eq!(env.files(), ES_DE_LOOSE);
    assert_eq!(placed(&env), placed_loose());
    placements_match_disk(&env);
    finishes_flat(&env, &folder, selection);
}

#[test]
fn a_build_stopped_while_setting_aside_the_files_it_renames_finishes_the_release_on_recovery() {
    let (env, folder, selection) = placed_es_de_then_flat(false);
    let plan = env.plan(&folder, selection);
    let first = seqs_of(&plan, CD)[0];
    // Once the first of Orbit's files is in the staging folder, the others still in Orbit (USA).cue/.
    let env = killed_at(env, &plan, move |f| {
        f == stage_select_store::Fault::RenamedAside(first)
    });
    let files = env.files();
    for file in loose_files_of(CD) {
        let flat = file.rsplit('/').next().unwrap();
        assert!(files.iter().any(|f| f == flat), "{flat}: {files:?}");
    }
    assert!(
        !files.iter().any(|f| f.starts_with("Orbit (USA).cue/")),
        "{files:?}"
    );
    placements_match_disk(&env);
    finishes_flat(&env, &folder, selection);
}

#[test]
fn a_build_stopped_once_a_file_it_renames_is_in_place_finishes_the_release_on_recovery() {
    let (env, folder, selection) = placed_es_de_then_flat(false);
    let plan = env.plan(&folder, selection);
    let first = seqs_of(&plan, CD)[0];
    let env = killed_at(env, &plan, move |f| {
        f == stage_select_store::Fault::AfterPublish(first)
    });
    let files = env.files();
    for file in loose_files_of(CD) {
        let flat = file.rsplit('/').next().unwrap();
        assert!(files.iter().any(|f| f == flat), "{flat}: {files:?}");
    }
    placements_match_disk(&env);
    finishes_flat(&env, &folder, selection);
}

#[test]
fn a_build_whose_staging_folder_went_before_a_release_it_renames_moved_finishes_the_release() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (env, folder, selection) = placed_es_de_then_flat(false);
    let before = inodes_by_leaf(&env);
    let plan = env.plan(&folder, selection);
    let last = *seqs_of(&plan, CD).last().unwrap();
    // The empty staging folder goes once Orbit's last file is held, before its unit commits; the Build goes on.
    let staging = env.dir().join(stage_select_api::build::STAGING);
    let removed = AtomicBool::new(false);
    env.store.hook_faults(Some(std::sync::Arc::new(move |f| {
        if f == stage_select_store::Fault::Staged(last) && !removed.swap(true, Ordering::SeqCst) {
            std::fs::remove_dir(&staging).unwrap();
        }
    })));
    env.run(&plan);
    env.store.hook_faults(None);

    // Orbit's originals are each where it is placed now, the very files they were.
    let files = env.files();
    for file in loose_files_of(CD) {
        let flat = file.rsplit('/').next().unwrap();
        assert!(files.iter().any(|f| f == flat), "{flat}: {files:?}");
    }
    for (name, ino) in inodes_by_leaf(&env) {
        if let Some(was) = before.get(&name) {
            assert_eq!(was, &ino, "{name} is the very file it was");
        }
    }
    placements_match_disk(&env);
    assert!(env.store.recover_builds().unwrap().is_empty());
    finishes_flat(&env, &folder, selection);
}

#[test]
fn an_unfinished_build_that_renames_a_placed_release_holds_audits_and_checks_until_it_is_recovered()
{
    use std::os::unix::fs::PermissionsExt;
    let (env, folder, selection) = placed_es_de_then_flat(false);
    // Orbit's files can't be moved out of its disc layout folder once its unit commits.
    let layout = env.dir().join("Orbit (USA).cue");
    let mode = |m| std::fs::set_permissions(&layout, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    let plan = env.plan(&folder, selection);
    let ended = env.run(&plan);
    assert_eq!(ended.state, JobState::Failed, "{ended:?}");
    assert_eq!(env.files(), ES_DE_LOOSE);
    assert!(!env.store.recover_builds().unwrap().is_empty());
    let check = env
        .store
        .latest_check(folder.id)
        .unwrap()
        .unwrap()
        .summary
        .id;
    let audits = env.store.history(SET).unwrap().len();

    // Neither an audit nor a check reads the folder while Orbit's records name files not there yet.
    let audit = env
        .store
        .audit_source_set(SET, None, stage_select_engine::AuditEvidence::Full);
    assert!(
        matches!(&audit, Err(stage_select_store::Error::Conflict(why)) if why.contains("is unfinished")),
        "{:?}",
        audit.map(|a| a.report.games)
    );
    let queued = env.store.enqueue_check(folder.id, "Operator");
    assert!(
        matches!(&queued, Err(stage_select_store::Error::Conflict(why)) if why.contains("is unfinished")),
        "{queued:?}"
    );
    // Nor does a plan of the folder, which waits for the build's recovery, record the check it was made with.
    let blocked = env.plan(&folder, selection);
    assert!(
        blocked
            .content
            .blockers
            .iter()
            .any(|b| b.kind == stage_select_api::build::BlockerKind::Recovery),
        "{:?}",
        blocked.content.blockers
    );
    assert_eq!(env.store.history(SET).unwrap().len(), audits);
    assert_eq!(
        env.store
            .latest_check(folder.id)
            .unwrap()
            .unwrap()
            .summary
            .id,
        check
    );

    mode(0o755);
    assert!(env.store.recover_builds().unwrap().is_empty());
    placements_match_disk(&env);
    audits_complete(&env);
    finishes_flat(&env, &folder, selection);
}

#[test]
fn a_placed_disc_whose_roms_differ_from_its_torrentzip_stays_as_it_is_placed() {
    let (mut env, folder, _) = placed_as_torrentzip_then_loose(false);
    // The newer revision lists another second track for Orbit, under the same name, which the source set now holds:
    // its loose files would hold other ROMs than its placed ZIP, its only copy.
    let track = rom("Orbit (USA) (Track 2).bin", &noise(40, 2352 * 200));
    write_loose_folder(
        &env.tmp.path().join("roots/sets").join(SET),
        CD,
        std::slice::from_ref(&track),
    );
    let mut newer = games();
    newer.iter_mut().find(|(g, _)| *g == CD).unwrap().1[2] = track;
    let dat = write_dat_from(
        &env.tmp.path().join("in"),
        "test-2.dat",
        "2",
        "Redump",
        &newer,
    );
    env.sha256 = env.store.import_dat(&dat, None).unwrap().0.sha256;
    env.store
        .audit_source_set(
            SET,
            Some(&env.sha256),
            stage_select_engine::AuditEvidence::Full,
        )
        .unwrap();

    let plan = env.plan(&folder, env.selection(&ALL));
    let orbit = items_of(&plan, CD);
    assert!(
        orbit
            .iter()
            .all(|i| i.kind == ItemKind::Blocked && i.converts.is_empty()),
        "{orbit:#?}"
    );
    assert!(
        orbit.iter().any(|i| i.reason.as_deref().is_some_and(|r| {
            r.contains("Orbit (USA) is placed in this folder as Orbit (USA).zip, its source set's only copy")
        })),
        "{orbit:#?}"
    );
    let removal = plan
        .content
        .removals
        .iter()
        .find(|r| r.target == "Orbit (USA).zip")
        .unwrap();
    assert_eq!(removal.kind, RemovalKind::Leave, "{removal:?}");
    let job = env.run(&plan);
    assert_eq!(job.state, JobState::Succeeded, "{job:?}");
    assert!(
        placed(&env).iter().any(|p| p == "Orbit (USA).zip"),
        "{:?}",
        placed(&env)
    );
    assert!(env.files().iter().any(|f| f == "Orbit (USA).zip"));
    assert!(
        !env.kept(&folder).iter().any(|k| k == "Orbit (USA).zip"),
        "{:?}",
        env.kept(&folder)
    );
}

#[test]
fn a_disc_placed_as_torrentzip_isnt_converted_to_chd_where_it_is_placed() {
    let Some(_) = chdman() else { return };
    let (env, folder, selection) = placed_as_torrentzip_then_loose(false);
    env.set(SystemStorage {
        format: Some(StorageFormat::Chd),
        ..Default::default()
    });

    let plan = env.plan(&folder, selection);
    for game in [CD, SAGA[0], SAGA[1]] {
        let items = items_of(&plan, game);
        assert!(
            items
                .iter()
                .all(|i| !i.kind.writes() && i.converts.is_empty()),
            "{items:#?}"
        );
    }
    assert!(
        items_of(&plan, CD).iter().any(|i| i
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("isn't converted to CHD where it is placed"))),
        "{:#?}",
        items_of(&plan, CD)
    );
    env.run(&plan);
    for zip in [ZIPS[1], ZIPS[2], ZIPS[3]] {
        assert!(placed(&env).iter().any(|p| p == zip), "{:?}", placed(&env));
    }
}

#[test]
fn with_single_copy_off_a_disc_placed_as_torrentzip_goes_home_and_is_copied_here_loose_not_converted_in_place()
 {
    let (env, folder, selection) = placed_as_torrentzip_then_loose(false);
    env.single_copy(false);

    let plan = env.plan(&folder, selection);
    assert!(
        plan.content.items.iter().all(|i| i.converts.is_empty()),
        "{:#?}",
        plan.content.items
    );
    assert_eq!(plan.content.returns.len(), 3, "{:#?}", plan.content.returns);
    let job = env.run(&plan);
    assert_eq!(job.state, JobState::Succeeded, "{job:?}");
    let items = env.items(&job);
    assert!(items.iter().all(|i| i.error.is_none()), "{items:#?}");
    // Each disc is home, and its ZIP stays here as a copy, which the next build sets aside as replaced.
    assert!(placed(&env).is_empty(), "{:?}", placed(&env));
    let next = env.plan(&folder, selection);
    for zip in ZIPS {
        let removal = next
            .content
            .removals
            .iter()
            .find(|r| r.target == zip)
            .unwrap();
        assert_eq!(
            (removal.kind, removal.converts_to.as_deref()),
            (RemovalKind::Keep, None),
            "{removal:?}"
        );
    }
    env.build(&next);
    assert_eq!(env.files(), ES_DE_LOOSE);
    assert_eq!(env.kept(&folder), ZIPS);
}

#[test]
fn sbi_files_go_beside_their_cue_when_the_system_opts_in() {
    let env = Env::new(StorageFormat::LooseFolder);
    env.store.keep_sbi_pack(&sbi_pack(), SYSTEM).unwrap();
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);
    assert_eq!(
        env.files(),
        ES_DE_LOOSE,
        "no SBI file until the system opts in"
    );

    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        sbi: Some(true),
        ..Default::default()
    });
    let m = env.store.meter();
    let (sets, play, total) = (m.root("sets"), m.root("play"), m.total());
    env.built(&folder, selection);
    let (sets, play, total) = (
        m.root("sets") - sets,
        m.root("play") - play,
        m.total() - total,
    );
    // Each SBI file is written into the library's root and hashed back once; the pack it comes from, in the store, is
    // opened for each, and read for the Job alone.
    let sbi = ("SBI\0orbit".len() + "SBI\0saga".len()) as u64;
    assert_eq!(
        play,
        stage_select_engine::meter::Counted {
            read: sbi,
            written: sbi,
            files_read: 0,
            files_written: 2,
        }
    );
    assert_eq!(sets, Default::default());
    let store = total - play;
    assert_eq!((store.files_read, store.written), (2, 0));
    assert!(store.read >= 2 * sbi_pack().len() as u64, "{store:?}");
    let mut expected: Vec<&str> = ES_DE_LOOSE.to_vec();
    expected.extend([
        "Saga (USA).m3u/Saga (USA) (Disc 1).sbi",
        "Orbit (USA).cue/Orbit (USA).sbi",
    ]);
    expected.sort();
    assert_eq!(env.files(), expected);
    assert_eq!(read(&env, "Orbit (USA).cue/Orbit (USA).sbi"), "SBI\0orbit");
    assert_eq!(
        read(&env, "Saga (USA).m3u/Saga (USA) (Disc 1).sbi"),
        "SBI\0saga"
    );
    let found = outcomes(&env.check(&folder));
    assert!(
        found.values().all(|o| *o == FileOutcome::Unchanged),
        "{found:?}"
    );

    // Opting out again keeps them aside.
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        sbi: Some(false),
        ..Default::default()
    });
    env.built(&folder, selection);
    assert_eq!(env.files(), ES_DE_LOOSE);
    assert_eq!(
        env.kept(&folder),
        [
            "Orbit (USA).cue/Orbit (USA).sbi",
            "Saga (USA).m3u/Saga (USA) (Disc 1).sbi",
        ]
    );
}

#[test]
fn a_build_that_stops_while_putting_a_releases_files_in_place_finishes_them_and_its_m3u_on_recovery()
 {
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    let plan = env.plan(&folder, selection);
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.claim_job().unwrap().unwrap();
    // Killed once the first of Saga's files is renamed into place, before the rest of its release is.
    let saga = std::sync::atomic::AtomicBool::new(false);
    let killed = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(-1));
    let killed_at = killed.clone();
    let disc1: Vec<i64> = plan
        .content
        .items
        .iter()
        .enumerate()
        .filter(|(_, i)| i.target.starts_with("Saga (USA).m3u/"))
        .map(|(seq, _)| seq as i64)
        .collect();
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if let stage_select_store::Fault::PublishedUnsynced(seq) = fault
                && disc1.contains(&seq)
                && !saga.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                killed_at.store(seq, std::sync::atomic::Ordering::SeqCst);
                panic!("killed at {fault:?}");
            }
        })));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.run_build_job(job.id, None)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err(), "{ran:?}");
    assert!(!env.dir().join(M3U).exists());

    let Env { tmp, store, sha256 } = env;
    let path = store.dir().to_path_buf();
    drop(store);
    let store = Store::open(&path).unwrap();
    store.recover_jobs(WORKERS).unwrap();
    // Recovery syncs the folder the file was renamed into, `Saga (USA).m3u/`, before it records it.
    let synced = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = synced.clone();
    store.hook_faults(Some(std::sync::Arc::new(move |fault| {
        if let stage_select_store::Fault::ParentSynced(seq) = fault {
            seen.lock().unwrap().push(seq);
        }
    })));
    let blocked = store.recover_builds().unwrap();
    store.hook_faults(None);
    assert!(blocked.is_empty(), "{blocked:?}");
    let killed = killed.load(std::sync::atomic::Ordering::SeqCst);
    assert!(
        synced.lock().unwrap().contains(&killed),
        "{killed}: {:?}",
        synced.lock().unwrap()
    );
    let env = Env { tmp, store, sha256 };
    let saga: Vec<&str> = ES_DE_LOOSE
        .iter()
        .copied()
        .filter(|f| f.starts_with("Saga (USA).m3u/") || *f == M3U)
        .collect();
    let files = env.files();
    for file in &saga {
        assert!(files.iter().any(|f| f == file), "{file}: {files:?}");
    }
    let built = env.store.built_files(folder.id).unwrap();
    for file in &saga {
        assert!(built.iter().any(|b| b.target == *file), "{file}: {built:?}");
    }
    assert!(!env.dir().join(stage_select_api::build::STAGING).exists());
}

#[test]
fn switching_a_cue_game_to_the_flat_layout_replaces_its_folder_and_keeps_its_files() {
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);

    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(DiscLayout::Flat),
        ..Default::default()
    });
    env.built(&folder, selection);

    assert_eq!(env.files(), FLAT_LOOSE);
    let mut expected: Vec<&str> = ES_DE_LOOSE
        .iter()
        .copied()
        .filter(|f| *f != "Atlas (USA).iso")
        .collect();
    expected.sort();
    assert_eq!(env.kept(&folder), expected);
    let found = outcomes(&env.check(&folder));
    assert!(
        found.values().all(|o| *o == FileOutcome::Unchanged),
        "{found:?}"
    );
}

#[test]
fn switching_a_cue_game_to_the_es_de_layout_moves_it_into_its_folder_and_keeps_its_files() {
    let env = Env::new(StorageFormat::LooseFolder);
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(DiscLayout::Flat),
        ..Default::default()
    });
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);

    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        ..Default::default()
    });
    env.built(&folder, selection);

    assert_eq!(env.files(), ES_DE_LOOSE);
    let expected: Vec<&str> = FLAT_LOOSE
        .iter()
        .copied()
        .filter(|f| *f != "Atlas (USA).iso")
        .collect();
    assert_eq!(env.kept(&folder), expected);
}

#[test]
fn a_release_whose_disc_2_fails_keeps_its_originals_and_publishes_none_of_its_files() {
    let env = Env::new(StorageFormat::TorrentZip);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        ..Default::default()
    });
    let plan = env.plan(&folder, selection);
    // Disc 2's track changes in the source set once the build has written Disc 1's first file, so Disc 2 can't be.
    let track = env
        .tmp
        .path()
        .join("roots/sets")
        .join(SET)
        .join(SAGA[1])
        .join("Saga (USA) (Disc 2) (Track 1).bin");
    let len = std::fs::metadata(&track).unwrap().len() as usize;
    let first = plan
        .content
        .items
        .iter()
        .position(|i| i.game == SAGA[0])
        .unwrap() as i64;
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == stage_select_store::Fault::Staged(first) {
                std::fs::write(&track, noise(99, len)).unwrap();
            }
        })));
    let ended = env.run(&plan);
    env.store.hook_faults(None);

    let files = env.files();
    for zip in ["Saga (USA) (Disc 1).zip", "Saga (USA) (Disc 2).zip"] {
        assert!(files.iter().any(|f| f == zip), "{zip}: {files:?}");
    }
    assert!(
        !files
            .iter()
            .any(|f| f.starts_with("Saga (USA).m3u/") || f == M3U),
        "{files:?}"
    );
    assert!(
        !env.kept(&folder).iter().any(|k| k.starts_with("Saga")),
        "{:?}",
        env.kept(&folder)
    );
    for item in env.items(&ended) {
        if item.target.starts_with("Saga (USA)") {
            assert!(item.error.is_some(), "{item:?}");
        }
    }
}

#[test]
fn a_plan_whose_sbi_pack_changed_before_you_run_it_is_stale() {
    let env = Env::new(StorageFormat::LooseFolder);
    env.store.keep_sbi_pack(&sbi_pack(), SYSTEM).unwrap();
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        sbi: Some(true),
        ..Default::default()
    });
    let folder = env.folder();
    let plan = env.plan(&folder, env.selection(&ALL));
    // A newer pack holding the same SBI files for these games, and one more.
    env.store
        .keep_sbi_pack(
            &sbi_pack_of(&[
                ("Orbit (USA).sbi", b"SBI\0orbit"),
                ("Saga (USA) (Disc 1).sbi", b"SBI\0saga"),
                ("Other (USA).sbi", b"SBI\0other"),
            ]),
            SYSTEM,
        )
        .unwrap();

    let approved = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS);
    assert!(
        matches!(approved, Err(stage_select_store::Error::Conflict(_))),
        "{approved:?}"
    );
}

#[test]
fn a_file_in_the_way_of_one_member_stops_its_whole_release_and_names_it() {
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    std::fs::create_dir_all(env.dir().join(MULTIDISC)).unwrap();
    std::fs::write(env.dir().join(M3U), "mine\n").unwrap();
    let plan = env.plan(&folder, env.selection(&ALL));

    for game in SAGA {
        for item in items_of(&plan, game) {
            assert_eq!(item.kind, ItemKind::Blocked, "{item:?}");
            assert!(
                item.reason.as_deref().is_some_and(|r| r.contains(M3U)),
                "{item:?}"
            );
        }
    }
    let run = env.run(&plan);
    let files = env.files();
    assert!(
        !files
            .iter()
            .any(|f| f.starts_with("Saga (USA).m3u/") && f != M3U),
        "{files:?}"
    );
    assert_eq!(read(&env, M3U), "mine\n");
    assert!(
        files.iter().any(|f| f == "Orbit (USA).cue/Orbit (USA).cue"),
        "{run:?}"
    );
}

#[test]
fn a_release_of_one_file_discs_cancelled_after_disc_1_puts_neither_disc_in_place() {
    let env = Env::with(StorageFormat::LooseFolder, duo);
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(DiscLayout::Flat),
        ..Default::default()
    });
    let folder = env.folder();
    let plan = env.plan(&folder, env.selection(&DUO));
    let disc1 = plan
        .content
        .items
        .iter()
        .position(|i| i.game == DUO[0])
        .unwrap() as i64;
    let ended = env.build_cancelled_at(&plan, move |f| {
        f == stage_select_store::Fault::Staged(disc1)
    });

    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    assert_recorded_as_metered(&env, &ended);
    assert!(env.files().is_empty(), "{:?}", env.files());
    assert!(env.store.built_files(folder.id).unwrap().is_empty());
}

fn injected() -> Vec<(&'static str, Vec<RomSpec>)> {
    let cue = |n: u8| {
        let mut roms = saga(1);
        roms[0].name = leak(format!("Game (Disc {n}).cue"));
        roms[1].name = leak(format!("Game (Disc {n}) (Track 1).bin"));
        roms
    };
    vec![
        (
            ".stage-select/retained/1/Injected",
            vec![rom("Injected.iso", &noise(30, 2048 * 10))],
        ),
        ("Sub/Game (Disc 1)", cue(1)),
        ("Sub/Game (Disc 2)", cue(2)),
    ]
}

#[test]
fn a_game_whose_name_is_a_path_or_a_private_folder_is_never_laid_out() {
    let env = Env::with(StorageFormat::LooseFolder, injected);
    let folder = env.folder();
    let games = [
        ".stage-select/retained/1/Injected",
        "Sub/Game (Disc 1)",
        "Sub/Game (Disc 2)",
    ];
    let plan = env.plan(&folder, env.selection(&games));

    for item in &plan.content.items {
        assert_eq!(item.kind, ItemKind::Blocked, "{item:?}");
        assert!(
            item.reason
                .as_deref()
                .is_some_and(|r| r.contains("the game's name")),
            "{item:?}"
        );
    }
    env.run(&plan);
    assert!(env.files().is_empty(), "{:?}", env.files());
    for game in games {
        let found = items_of(&plan, game);
        assert!(!found.is_empty(), "{game}");
        for item in found {
            assert!(
                item.reason
                    .as_deref()
                    .is_some_and(|r| r.contains("the game's name")),
                "{item:?}"
            );
        }
    }
}

fn alpha() -> Vec<(&'static str, Vec<RomSpec>)> {
    let mut roms = saga(1);
    roms[0].name = "Alpha.cue";
    roms[1].name = "Alpha (Track 1).bin";
    vec![
        ("Alpha (USA)", roms),
        ("Beta (USA)", vec![rom("Alpha.cue", b"FILE \"x\" BINARY\n")]),
    ]
}

#[test]
fn a_file_and_another_games_cue_folder_at_one_name_are_both_refused_before_you_approve() {
    let env = Env::with(StorageFormat::LooseFolder, alpha);
    let folder = env.folder();
    let plan = env.plan(&folder, env.selection(&["Alpha (USA)", "Beta (USA)"]));

    // Neither is built: which one would win is not yours to guess.
    for item in &plan.content.items {
        assert_eq!(item.kind, ItemKind::Blocked, "{item:?}");
        assert!(
            item.reason
                .as_deref()
                .is_some_and(|r| r.contains("Alpha.cue")),
            "{item:?}"
        );
    }
}

fn cafes() -> Vec<(&'static str, Vec<RomSpec>)> {
    vec![
        (
            "Caf\u{e9} (USA)",
            vec![rom("Caf\u{e9} (USA).iso", &noise(40, 2048 * 10))],
        ),
        (
            "Cafe\u{301} (Europe)",
            vec![rom("Cafe\u{301} (USA).iso", &noise(41, 2048 * 10))],
        ),
    ]
}

#[test]
fn files_whose_names_differ_only_in_unicode_normalization_collide() {
    let env = Env::with(StorageFormat::LooseFolder, cafes);
    let folder = env.folder();
    let plan = env.plan(
        &folder,
        env.selection(&["Caf\u{e9} (USA)", "Cafe\u{301} (Europe)"]),
    );

    assert_eq!(plan.content.items.len(), 2, "{:?}", plan.content.items);
    for item in &plan.content.items {
        assert_eq!(item.kind, ItemKind::Blocked, "{item:?}");
        assert!(
            item.reason
                .as_deref()
                .is_some_and(|r| r.contains("Unicode form")),
            "{item:?}"
        );
    }
}

#[test]
fn turning_sbi_files_off_under_the_flat_layout_keeps_them_aside() {
    let env = Env::new(StorageFormat::LooseFolder);
    env.store.keep_sbi_pack(&sbi_pack(), SYSTEM).unwrap();
    let flat = |sbi| SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(DiscLayout::Flat),
        sbi: Some(sbi),
        ..Default::default()
    };
    env.set(flat(true));
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);
    let mut expected: Vec<&str> = FLAT_LOOSE.to_vec();
    expected.extend(["Orbit (USA).sbi", "Saga (USA) (Disc 1).sbi"]);
    expected.sort();
    assert_eq!(env.files(), expected);

    env.set(flat(false));
    env.built(&folder, selection);
    assert_eq!(env.files(), FLAT_LOOSE);
    assert_eq!(
        env.kept(&folder),
        ["Orbit (USA).sbi", "Saga (USA) (Disc 1).sbi"]
    );
}

#[test]
fn a_layout_folder_you_made_is_never_removed_even_once_empty() {
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    std::fs::create_dir(env.dir().join("Orbit (USA).cue")).unwrap();
    env.built(&folder, env.selection(&ALL));
    assert_eq!(env.files(), ES_DE_LOOSE);

    env.built(&folder, env.selection(&[DVD]));
    assert_eq!(env.files(), ["Atlas (USA).iso"]);
    assert!(env.dir().join("Orbit (USA).cue").is_dir());
    assert!(!env.dir().join(MULTIDISC).exists());
}

/// Orbit's files in the ES-DE layout, and in the flat one.
const ORBIT_ES_DE: [&str; 3] = [
    "Orbit (USA).cue/Orbit (USA) (Track 1).bin",
    "Orbit (USA).cue/Orbit (USA) (Track 2).bin",
    "Orbit (USA).cue/Orbit (USA).cue",
];
const ORBIT_FLAT: [&str; 3] = [
    "Orbit (USA) (Track 1).bin",
    "Orbit (USA) (Track 2).bin",
    "Orbit (USA).cue",
];

/// Builds Orbit in one disc layout, then switches it to the other with a build killed where `stop` says, given the
/// sequence numbers of the removals that clear the way for the new layout, in order. Recovery puts the new layout in
/// place, and a build after it keeps the rest of the old layout aside.
fn switch_stopped(
    to_flat: bool,
    stop: impl Fn(&[i64], stage_select_store::Fault) -> bool + Send + Sync + 'static,
) {
    let layout = |flat| SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(if flat {
            DiscLayout::Flat
        } else {
            DiscLayout::EsDe
        }),
        ..Default::default()
    };
    let env = Env::new(StorageFormat::LooseFolder);
    env.set(layout(!to_flat));
    let folder = env.folder();
    let selection = env.selection(&[CD]);
    env.built(&folder, selection);
    assert_eq!(env.files(), if to_flat { ORBIT_ES_DE } else { ORBIT_FLAT });

    env.set(layout(to_flat));
    let plan = env.plan(&folder, selection);
    let written = plan
        .content
        .items
        .iter()
        .filter(|i| i.kind.writes() || i.kind == ItemKind::Adopt)
        .count();
    let clearing: Vec<i64> = plan
        .content
        .removals
        .iter()
        .filter(|r| r.kind != RemovalKind::Leave)
        .enumerate()
        .filter(|(_, r)| match to_flat {
            true => r.target.starts_with("Orbit (USA).cue/"),
            false => r.target == "Orbit (USA).cue",
        })
        .map(|(i, _)| (written + i) as i64)
        .collect();
    assert_eq!(clearing.len(), if to_flat { 3 } else { 1 }, "{plan:?}");
    let env = killed_and_recovered(env, &plan, move |f| stop(&clearing, f));
    let (new, old) = match to_flat {
        true => (ORBIT_FLAT, ORBIT_ES_DE),
        false => (ORBIT_ES_DE, ORBIT_FLAT),
    };
    let files = env.files();
    for file in new {
        assert!(files.iter().any(|f| f == file), "{file}: {files:?}");
    }
    let kept = env.kept(&folder);
    let obstructions: Vec<&str> = old
        .into_iter()
        .filter(|f| f.starts_with("Orbit (USA).cue"))
        .collect();
    for file in &obstructions {
        assert!(kept.iter().any(|k| k == file), "{file}: {kept:?}");
    }

    env.built(&folder, selection);
    assert_eq!(env.files(), new);
    assert_eq!(env.kept(&folder), old);
}

/// Runs `plan`, killing its build where `stop` says, then reopens the store and recovers it, with nothing blocked.
fn killed_and_recovered(
    env: Env,
    plan: &Plan,
    stop: impl Fn(stage_select_store::Fault) -> bool + Send + Sync + 'static,
) -> Env {
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.claim_job().unwrap().unwrap();
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if stop(fault) {
                panic!("killed at {fault:?}");
            }
        })));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.run_build_job(job.id, None)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err(), "{ran:?}");

    let Env { tmp, store, sha256 } = env;
    let path = store.dir().to_path_buf();
    drop(store);
    let store = Store::open(&path).unwrap();
    store.recover_jobs(WORKERS).unwrap();
    let blocked = store.recover_builds().unwrap();
    assert!(blocked.is_empty(), "{blocked:?}");
    Env { tmp, store, sha256 }
}

#[test]
fn a_switch_to_the_es_de_layout_stopped_while_clearing_the_flat_files_finishes_on_recovery() {
    use stage_select_store::Fault;
    switch_stopped(false, |c, f| f == Fault::BeforeKeep(c[0]));
    switch_stopped(false, |c, f| f == Fault::Cleared(c[c.len() - 1]));
}

#[test]
fn a_switch_to_the_flat_layout_stopped_while_clearing_the_cue_folder_finishes_on_recovery() {
    use stage_select_store::Fault;
    switch_stopped(true, |c, f| f == Fault::BeforeKeep(c[0]));
    switch_stopped(true, |c, f| f == Fault::Cleared(c[c.len() - 1]));
}

#[test]
fn a_switch_back_that_writes_only_the_cue_and_stops_before_it_goes_in_place_finishes_on_recovery() {
    use stage_select_store::Fault;
    let flat = |flat| SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(if flat {
            DiscLayout::Flat
        } else {
            DiscLayout::EsDe
        }),
        ..Default::default()
    };
    let env = Env::new(StorageFormat::LooseFolder);
    env.set(flat(true));
    let folder = env.folder();
    let selection = env.selection(&[CD]);
    env.built(&folder, selection);

    // A switch to the ES-DE layout, recovered: the flat tracks are left for the next build.
    env.set(flat(false));
    let plan = env.plan(&folder, selection);
    let env = killed_and_recovered(env, &plan, |f| matches!(f, Fault::Cleared(_)));
    let mut leftover: Vec<&str> = ORBIT_ES_DE.to_vec();
    leftover.extend(["Orbit (USA) (Track 1).bin", "Orbit (USA) (Track 2).bin"]);
    leftover.sort();
    assert_eq!(env.files(), leftover);

    // Back to flat: only the `.cue` is written, once the cue folder is cleared out of its way.
    env.set(flat(true));
    let plan = env.plan(&folder, selection);
    let writes: Vec<(usize, &str)> = plan
        .content
        .items
        .iter()
        .filter(|i| i.kind.writes())
        .map(|i| i.target.as_str())
        .enumerate()
        .collect();
    assert_eq!(writes, [(0, "Orbit (USA).cue")], "{plan:?}");
    let env = killed_and_recovered(env, &plan, |f| f == Fault::BeforePublish(0));
    assert_eq!(env.files(), ORBIT_FLAT);
    let kept = env.kept(&folder);
    for file in ORBIT_ES_DE {
        assert!(kept.iter().any(|k| k == file), "{file}: {kept:?}");
    }
}

#[test]
fn a_layout_switch_that_cant_build_one_disc_moves_none_of_its_release() {
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);
    assert_eq!(env.files(), ES_DE_LOOSE);

    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(DiscLayout::Flat),
        ..Default::default()
    });
    std::fs::write(env.dir().join("Saga (USA) (Disc 2).cue"), b"yours").unwrap();
    let plan = env.plan(&folder, selection);
    env.run(&plan);
    let saga: Vec<String> = env
        .files()
        .into_iter()
        .filter(|f| f.contains("Saga"))
        .collect();
    let mut expected: Vec<&str> = ES_DE_LOOSE
        .iter()
        .copied()
        .filter(|f| f.contains("Saga"))
        .chain(["Saga (USA) (Disc 2).cue"])
        .collect();
    expected.sort();
    assert_eq!(saga, expected);
    assert!(
        env.kept(&folder).iter().all(|k| !k.contains("Saga")),
        "{:?}",
        env.kept(&folder)
    );
}

#[test]
fn switching_to_flat_leaves_a_cue_folder_you_made_and_its_release_as_they_are() {
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    std::fs::create_dir(env.dir().join("Orbit (USA).cue")).unwrap();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);
    assert_eq!(env.files(), ES_DE_LOOSE);

    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        layout: Some(DiscLayout::Flat),
        ..Default::default()
    });
    let plan = env.plan(&folder, selection);
    let orbit = items_of(&plan, "Orbit (USA)");
    assert!(!orbit.is_empty());
    for item in &orbit {
        assert_eq!(item.kind, ItemKind::Blocked, "{}", item.target);
    }
    assert!(
        orbit.iter().any(|i| i
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("Orbit (USA).cue") && r.contains("you made"))),
        "{orbit:?}"
    );
    env.run(&plan);
    let orbit_files: Vec<String> = env
        .files()
        .into_iter()
        .filter(|f| f.starts_with("Orbit"))
        .collect();
    assert_eq!(
        orbit_files,
        [
            "Orbit (USA).cue/Orbit (USA) (Track 1).bin",
            "Orbit (USA).cue/Orbit (USA) (Track 2).bin",
            "Orbit (USA).cue/Orbit (USA).cue",
        ]
    );
    assert!(env.kept(&folder).iter().all(|k| !k.starts_with("Orbit")));
}

/// A folder you laid out by hand in the ES-DE layout before Stage Select built anything in it: `selection`'s discs,
/// as a build into another folder lays them out, copied into it once it is registered. A build into it then writes
/// nothing, every file being in the way, so that a check finds them all as drift.
fn laid_out_by_hand(env: &Env) -> (LibraryFolder, i64) {
    let model = env
        .store
        .add_library_folder(&AddLibraryFolder {
            root: "play".into(),
            path: Some("model".into()),
            template: None,
            source_set: SET.into(),
            profile: PROFILE.into(),
        })
        .unwrap();
    let selection = env.selection(&ALL);
    env.built(&model, selection);
    let from = env.tmp.path().join("roots/play/model");
    let folder = env.folder();
    for f in files_in(&from) {
        let to = env.dir().join(&f);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(from.join(&f), to).unwrap();
    }
    let plan = env.plan(&folder, selection);
    assert!(
        plan.content
            .items
            .iter()
            .all(|i| matches!(i.kind, ItemKind::Conflict | ItemKind::Blocked)),
        "{:?}",
        plan.content.items
    );
    env.build(&plan);
    (folder, selection)
}

/// Each file in the folder, by its inode: a file adopted is the very file that was there.
fn inodes(env: &Env) -> BTreeMap<String, u64> {
    use std::os::unix::fs::MetadataExt;
    env.files()
        .into_iter()
        .map(|f| {
            let ino = std::fs::metadata(env.dir().join(&f)).unwrap().ino();
            (f, ino)
        })
        .collect()
}

/// Plans a cleanup of `folder` adopting `names`, and runs it.
fn adopt(env: &Env, folder: &LibraryFolder, names: &[String]) -> stage_select_api::Job {
    let request = PlanCleanup {
        entries: names
            .iter()
            .map(|n| (n.clone(), CleanupAction::Adopt))
            .collect(),
        ..PlanCleanup::default()
    };
    let plan = env.store.plan_cleanup(folder.id, &request).unwrap();
    assert!(plan.approvable(), "{:?}", plan.content.blockers);
    env.run(&plan)
}

/// Adopts every file a check of `folder` finds, each offered as a selected game's or release's, and checks that a
/// plan then changes nothing, and that once nothing is selected but Atlas, the layout folders adopted go.
fn adopts_all(env: &Env, folder: &LibraryFolder, selection: i64, expected: &[&str]) {
    let before = inodes(env);
    let check = env.check(folder);
    let names: Vec<String> = check.drift.iter().map(|d| d.name.clone()).collect();
    assert_eq!(names, expected);
    for d in &check.drift {
        assert_eq!(d.kind, DriftKind::Selected, "{d:?}");
        let game = if d.name == M3U { "Saga (USA)" } else { "" };
        assert!(
            d.game
                .as_deref()
                .is_some_and(|g| game.is_empty() || g == game),
            "{d:?}"
        );
    }

    let ended = adopt(env, folder, &names);
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    for item in env.items(&ended) {
        assert!(item.error.is_none(), "{item:?}");
    }
    assert_eq!(inodes(env), before, "nothing was written");
    let check = env.check(folder);
    assert!(check.drift.is_empty(), "{:?}", check.drift);
    let found = outcomes(&check);
    assert_eq!(
        found.keys().map(String::as_str).collect::<Vec<_>>(),
        expected
    );
    assert!(
        found.values().all(|o| *o == FileOutcome::Unchanged),
        "{found:?}"
    );
    let again = env.plan(folder, selection);
    assert!(
        again
            .content
            .items
            .iter()
            .all(|i| i.kind == ItemKind::Unchanged),
        "{:?}",
        again.content.items
    );
    assert!(
        again.content.removals.is_empty(),
        "{:?}",
        again.content.removals
    );

    // The folders adopted are recorded as a build's: emptied, they go.
    env.built(folder, env.selection(&[DVD]));
    assert!(!env.dir().join(MULTIDISC).exists());
    assert!(!env.dir().join("Orbit (USA).cue").exists());
}

#[test]
fn a_cleanup_adopts_a_loose_es_de_tree_you_laid_out_and_a_later_plan_changes_nothing() {
    let env = Env::new(StorageFormat::LooseFolder);
    let (folder, selection) = laid_out_by_hand(&env);
    adopts_all(&env, &folder, selection, &ES_DE_LOOSE);
    assert_eq!(env.files(), ["Atlas (USA).iso"]);
}

#[test]
fn a_disc_file_adopted_under_the_dats_header_rule_is_recorded_under_it() {
    let env = Env::under(
        StorageFormat::LooseFolder,
        Vec::new,
        Some("No-Intro_NES.xml"),
    );
    let (folder, selection) = laid_out_by_hand(&env);
    // A track with a header the rule leaves out: only its payload is the DAT's, so a later check knows it only
    // under the rule it was adopted under.
    let mut headered = b"NES\x1a".to_vec();
    headered.resize(16, 0x01);
    headered.extend(noise(1, 2352 * 300));
    std::fs::write(
        env.dir().join("Orbit (USA).cue/Orbit (USA) (Track 1).bin"),
        headered,
    )
    .unwrap();
    adopts_all(&env, &folder, selection, &ES_DE_LOOSE);
}

const ES_DE_CHD: [&str; 5] = [
    "Atlas (USA).chd",
    "Orbit (USA).chd",
    "Saga (USA).m3u/Saga (USA) (Disc 1).chd",
    "Saga (USA).m3u/Saga (USA) (Disc 2).chd",
    M3U,
];

#[test]
fn a_cleanup_adopts_an_es_de_tree_of_chds_you_laid_out_by_extracting_each_once() {
    let Some(_) = chdman() else { return };
    let env = Env::new(StorageFormat::Chd);
    let (folder, selection) = laid_out_by_hand(&env);
    adopts_all(&env, &folder, selection, &ES_DE_CHD);
    assert_eq!(env.files(), ["Atlas (USA).chd"]);
}

#[test]
fn a_chd_that_does_not_hold_its_disc_is_not_adopted_and_stays_drift() {
    let Some(_) = chdman() else { return };
    let env = Env::new(StorageFormat::Chd);
    let (folder, selection) = laid_out_by_hand(&env);
    let orbit = env.dir().join("Orbit (USA).chd");
    // Orbit's tracks, as many sectors each, with one byte of track 1 changed.
    let work = env.tmp.path().join("other-chd");
    std::fs::create_dir_all(&work).unwrap();
    let set = env.tmp.path().join("roots/sets").join(SET).join(CD);
    for track in ["Orbit (USA) (Track 1).bin", "Orbit (USA) (Track 2).bin"] {
        std::fs::copy(set.join(track), work.join(track)).unwrap();
    }
    let track = work.join("Orbit (USA) (Track 1).bin");
    let mut changed = std::fs::read(&track).unwrap();
    changed[1000] ^= 0xff;
    std::fs::write(&track, changed).unwrap();
    std::fs::copy(set.join("Orbit (USA).cue"), work.join("Orbit (USA).cue")).unwrap();
    let made = std::process::Command::new(chdman().unwrap())
        .current_dir(&work)
        .args(["createcd", "-i", "Orbit (USA).cue", "-o", "out.chd"])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    std::fs::copy(work.join("out.chd"), &orbit).unwrap();
    let bytes = std::fs::read(&orbit).unwrap();

    let ended = adopt(&env, &folder, &["Orbit (USA).chd".to_owned()]);
    let item = env
        .items(&ended)
        .into_iter()
        .find(|i| i.target == "Orbit (USA).chd")
        .unwrap();
    assert!(
        item.error
            .as_deref()
            .is_some_and(|e| e.contains("extracting it did not give back the DAT's files")),
        "{item:?}"
    );
    assert_eq!(std::fs::read(&orbit).unwrap(), bytes);
    let check = env.check(&folder);
    assert!(
        check.drift.iter().any(|d| d.name == "Orbit (USA).chd"),
        "{:?}",
        check.drift
    );
    let plan = env.plan(&folder, selection);
    let orbit = plan
        .content
        .items
        .iter()
        .find(|i| i.target == "Orbit (USA).chd")
        .unwrap();
    assert_eq!(orbit.kind, ItemKind::Conflict, "{orbit:?}");
}

#[test]
fn a_hand_edited_m3u_is_never_adopted_and_never_overwritten() {
    let env = Env::new(StorageFormat::LooseFolder);
    let (folder, selection) = laid_out_by_hand(&env);
    let edited = "Saga (USA) (Disc 2).cue\nSaga (USA) (Disc 1).cue\n";
    std::fs::write(env.dir().join(M3U), edited).unwrap();

    let check = env.check(&folder);
    let m3u = check.drift.iter().find(|d| d.name == M3U).unwrap();
    assert_ne!(m3u.kind, DriftKind::Selected, "{m3u:?}");
    assert!(m3u.conflict, "{m3u:?}");
    let refused = env
        .store
        .plan_cleanup(
            folder.id,
            &PlanCleanup {
                entries: [(M3U.to_owned(), CleanupAction::Adopt)].into(),
                ..PlanCleanup::default()
            },
        )
        .unwrap();
    assert!(!refused.approvable());
    assert!(
        refused
            .content
            .blockers
            .iter()
            .any(|b| b.target.as_deref() == Some(M3U)),
        "{:?}",
        refused.content.blockers
    );

    // Its discs adopted, the m3u is still in the way of the one a build would write, and stays as you left it.
    let discs: Vec<String> = check
        .drift
        .iter()
        .filter(|d| d.name != M3U)
        .map(|d| d.name.clone())
        .collect();
    assert_eq!(adopt(&env, &folder, &discs).state, JobState::Succeeded);
    let plan = env.plan(&folder, selection);
    let item = plan.content.items.iter().find(|i| i.target == M3U).unwrap();
    assert_eq!(item.kind, ItemKind::Conflict, "{item:?}");
    assert!(!item.adoptable, "{item:?}");
    env.build(&plan);
    assert_eq!(read(&env, M3U), edited);
    let check = env.check(&folder);
    assert_eq!(
        check
            .drift
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>(),
        [M3U]
    );
}

#[test]
fn a_plan_adopts_a_loose_es_de_tree_you_laid_out_with_its_m3u_and_its_folders() {
    let env = Env::new(StorageFormat::LooseFolder);
    let (folder, selection) = laid_out_by_hand(&env);
    let before = inodes(&env);
    let mut request = PlanBuild::new(selection);
    request.choices.adopt = ES_DE_LOOSE.iter().map(|t| t.to_string()).collect();
    let plan = env.store.plan_build_with(folder.id, &request).unwrap();
    assert!(
        plan.content
            .items
            .iter()
            .all(|i| i.kind == ItemKind::Adopt && i.adoptable),
        "{:?}",
        plan.content.items
    );
    env.build(&plan);

    assert_eq!(inodes(&env), before, "nothing was written");
    let again = env.plan(&folder, selection);
    assert!(
        again
            .content
            .items
            .iter()
            .all(|i| i.kind == ItemKind::Unchanged),
        "{:?}",
        again.content.items
    );
    env.built(&folder, env.selection(&[DVD]));
    assert_eq!(env.files(), ["Atlas (USA).iso"]);
    assert!(!env.dir().join(MULTIDISC).exists());
    assert!(!env.dir().join("Orbit (USA).cue").exists());
}

/// Opts the system into SBI files, from [`sbi_pack`], and lays out the loose tree a build would by hand.
fn laid_out_with_sbi_by_hand(env: &Env) -> (LibraryFolder, i64, Vec<&'static str>) {
    env.store.keep_sbi_pack(&sbi_pack(), SYSTEM).unwrap();
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        sbi: Some(true),
        ..Default::default()
    });
    let (folder, selection) = laid_out_by_hand(env);
    let mut expected: Vec<&str> = ES_DE_LOOSE.to_vec();
    expected.extend([
        "Saga (USA).m3u/Saga (USA) (Disc 1).sbi",
        "Orbit (USA).cue/Orbit (USA).sbi",
    ]);
    expected.sort();
    assert_eq!(env.files(), expected);
    (folder, selection, expected)
}

#[test]
fn a_cleanup_adopts_the_sbi_files_a_build_would_place_beside_their_discs() {
    let env = Env::new(StorageFormat::LooseFolder);
    let (folder, selection, expected) = laid_out_with_sbi_by_hand(&env);
    adopts_all(&env, &folder, selection, &expected);
    assert_eq!(env.files(), ["Atlas (USA).iso"]);
}

#[test]
fn an_sbi_file_other_than_the_one_a_build_places_is_never_adopted_and_never_overwritten() {
    let env = Env::new(StorageFormat::LooseFolder);
    let (folder, selection, expected) = laid_out_with_sbi_by_hand(&env);
    let sbi = "Orbit (USA).cue/Orbit (USA).sbi";
    std::fs::write(env.dir().join(sbi), b"SBI\0yours").unwrap();

    let check = env.check(&folder);
    let found = check.drift.iter().find(|d| d.name == sbi).unwrap();
    assert_ne!(found.kind, DriftKind::Selected, "{found:?}");
    let refused = env
        .store
        .plan_cleanup(
            folder.id,
            &PlanCleanup {
                entries: [(sbi.to_owned(), CleanupAction::Adopt)].into(),
                ..PlanCleanup::default()
            },
        )
        .unwrap();
    assert!(!refused.approvable());

    let others: Vec<String> = expected
        .iter()
        .filter(|f| **f != sbi)
        .map(|f| f.to_string())
        .collect();
    let ended = adopt(&env, &folder, &others);
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    let plan = env.plan(&folder, selection);
    for item in &plan.content.items {
        match item.target == sbi {
            true => assert!(
                item.kind == ItemKind::Conflict && !item.adoptable,
                "{item:?}"
            ),
            false => assert_eq!(item.kind, ItemKind::Unchanged, "{item:?}"),
        }
    }
    env.build(&plan);
    assert_eq!(read(&env, sbi), "SBI\0yours");
    let check = env.check(&folder);
    let names: Vec<&str> = check.drift.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, [sbi]);
}

/// Puts in place of Orbit's CHD one chdman makes from Orbit's own tracks, as the source set holds them, laid out by
/// `cue` in place of the DAT's cue sheet.
fn orbit_chd_laid_out_as(env: &Env, cue: &str) {
    let work = env.tmp.path().join("orbit-chd");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).unwrap();
    let set = env.tmp.path().join("roots/sets").join(SET).join(CD);
    for track in ["Orbit (USA) (Track 1).bin", "Orbit (USA) (Track 2).bin"] {
        std::fs::copy(set.join(track), work.join(track)).unwrap();
    }
    std::fs::write(work.join("Orbit (USA).cue"), cue).unwrap();
    let made = std::process::Command::new(chdman().unwrap())
        .current_dir(&work)
        .args(["createcd", "-i", "Orbit (USA).cue", "-o", "out.chd"])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    std::fs::copy(work.join("out.chd"), env.dir().join("Orbit (USA).chd")).unwrap();
}

/// Adopting Orbit's CHD fails, saying `why`, and leaves it as it was: drift, and a conflict in a plan.
fn orbit_chd_is_refused(env: &Env, folder: &LibraryFolder, selection: i64, why: &str) {
    let orbit = env.dir().join("Orbit (USA).chd");
    let bytes = std::fs::read(&orbit).unwrap();
    let ended = adopt(env, folder, &["Orbit (USA).chd".to_owned()]);
    let item = env
        .items(&ended)
        .into_iter()
        .find(|i| i.target == "Orbit (USA).chd")
        .unwrap();
    assert!(
        item.error.as_deref().is_some_and(|e| e.contains(why)),
        "{item:?}"
    );
    assert_eq!(std::fs::read(&orbit).unwrap(), bytes);
    let check = env.check(folder);
    assert!(
        check.drift.iter().any(|d| d.name == "Orbit (USA).chd"),
        "{:?}",
        check.drift
    );
    let plan = env.plan(folder, selection);
    let item = plan
        .content
        .items
        .iter()
        .find(|i| i.target == "Orbit (USA).chd")
        .unwrap();
    assert_eq!(item.kind, ItemKind::Conflict, "{item:?}");
}

#[test]
fn a_chd_of_the_right_tracks_in_another_track_mode_is_not_adopted() {
    let Some(_) = chdman() else { return };
    let env = Env::new(StorageFormat::Chd);
    let (folder, selection) = laid_out_by_hand(&env);
    orbit_chd_laid_out_as(
        &env,
        &format!(
            "FILE \"{CD} (Track 1).bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n\
             FILE \"{CD} (Track 2).bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n"
        ),
    );
    orbit_chd_is_refused(&env, &folder, selection, "track 1 is MODE2/2352");
}

#[test]
fn a_chd_of_the_right_tracks_with_another_index_is_not_adopted() {
    let Some(_) = chdman() else { return };
    let env = Env::new(StorageFormat::Chd);
    let (folder, selection) = laid_out_by_hand(&env);
    orbit_chd_laid_out_as(
        &env,
        &format!(
            "FILE \"{CD} (Track 1).bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
             FILE \"{CD} (Track 2).bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:01:00\n"
        ),
    );
    orbit_chd_is_refused(&env, &folder, selection, "track 2 starts INDEX 01 at");
}

#[test]
fn a_chd_laid_out_as_the_dats_cue_sheet_in_other_words_is_adopted() {
    let Some(_) = chdman() else { return };
    let env = Env::new(StorageFormat::Chd);
    let (folder, _) = laid_out_by_hand(&env);
    orbit_chd_laid_out_as(
        &env,
        &format!(
            "FILE \"{CD} (Track 1).bin\" BINARY\r\nTRACK 01 MODE1/2352\r\nINDEX 01 00:00:00\r\n\
             FILE   \"{CD} (Track 2).bin\"   BINARY\n\tTRACK 02 AUDIO\n\tINDEX 00 00:00:00\n\tINDEX 01 00:02:00\n"
        ),
    );
    let ended = adopt(&env, &folder, &["Orbit (USA).chd".to_owned()]);
    for item in env.items(&ended) {
        assert!(item.error.is_none(), "{item:?}");
    }
    let check = env.check(&folder);
    assert!(
        !check.drift.iter().any(|d| d.name == "Orbit (USA).chd"),
        "{:?}",
        check.drift
    );
}

#[test]
fn adopting_a_chd_counts_it_read_from_the_librarys_root_and_its_cue_sheet_from_the_source_sets() {
    let Some(_) = chdman() else { return };
    let env = Env::new(StorageFormat::Chd);
    let (folder, _) = laid_out_by_hand(&env);
    let cue = std::fs::read_to_string(
        env.tmp
            .path()
            .join("roots/sets")
            .join(SET)
            .join(CD)
            .join("Orbit (USA).cue"),
    )
    .unwrap();
    orbit_chd_laid_out_as(&env, &cue);
    let chd = std::fs::metadata(env.dir().join("Orbit (USA).chd"))
        .unwrap()
        .len();
    let request = PlanCleanup {
        entries: [("Orbit (USA).chd".to_owned(), CleanupAction::Adopt)].into(),
        ..PlanCleanup::default()
    };
    let plan = env.store.plan_cleanup(folder.id, &request).unwrap();
    let m = env.store.meter();
    let (sets, play, total) = (m.root("sets"), m.root("play"), m.total());

    let ended = env.run(&plan);

    for item in env.items(&ended) {
        assert!(item.error.is_none(), "{item:?}");
    }
    let (sets, play, total) = (
        m.root("sets") - sets,
        m.root("play") - play,
        m.total() - total,
    );
    // The CHD is read from the library's root where it is: once whole for its SHA-256, and its hunks counted as the
    // 500 frames of 2448 bytes they expand to as its tracks are read; the DAT's cue sheet once from the source set's.
    assert_eq!(
        (play.read, play.files_read, play.written),
        (chd + 500 * 2448, 1, 0)
    );
    assert_eq!(
        (sets.read, sets.files_read, sets.written),
        (cue.len() as u64, 1, 0)
    );
    // Nothing of the CHD is copied or extracted: only the DAT's cue sheet is written to scratch, for the Job alone.
    let scratch = total - sets - play;
    assert!(scratch.written < chd, "{scratch:?}");
}

#[test]
fn a_chd_whose_cue_sheet_the_source_set_no_longer_holds_is_not_adopted() {
    let Some(_) = chdman() else { return };
    let env = Env::new(StorageFormat::Chd);
    let (folder, _) = laid_out_by_hand(&env);
    std::fs::remove_file(
        env.tmp
            .path()
            .join("roots/sets")
            .join(SET)
            .join(CD)
            .join("Orbit (USA).cue"),
    )
    .unwrap();
    let refused = env
        .store
        .plan_cleanup(
            folder.id,
            &PlanCleanup {
                entries: [("Orbit (USA).chd".to_owned(), CleanupAction::Adopt)].into(),
                ..PlanCleanup::default()
            },
        )
        .unwrap();
    assert!(
        refused
            .content
            .blockers
            .iter()
            .any(|b| b.message.contains("no source for its cue sheet")),
        "{:?}",
        refused.content.blockers
    );
}

#[test]
fn a_chd_whose_header_says_it_holds_more_than_its_disc_is_refused_before_it_is_copied() {
    let Some(_) = chdman() else { return };
    let env = Env::new(StorageFormat::Chd);
    let (folder, selection) = laid_out_by_hand(&env);
    let orbit = env.dir().join("Orbit (USA).chd");
    let mut bytes = std::fs::read(&orbit).unwrap();
    bytes[32..40].copy_from_slice(&(1u64 << 40).to_be_bytes());
    std::fs::write(&orbit, &bytes).unwrap();
    orbit_chd_is_refused(
        &env,
        &folder,
        selection,
        "its header says it expands to 1099511627776 bytes",
    );
}

#[test]
fn a_chd_whose_track_metadata_says_it_holds_more_than_its_disc_is_refused_before_it_is_extracted() {
    let Some(_) = chdman() else { return };
    let env = Env::new(StorageFormat::Chd);
    let (folder, selection) = laid_out_by_hand(&env);
    let orbit = env.dir().join("Orbit (USA).chd");
    let mut bytes = std::fs::read(&orbit).unwrap();
    // Track 1's FRAMES, inflated in place: the header's logical size is left as it was.
    let at = bytes
        .windows(11)
        .position(|w| w == b"FRAMES:300 ")
        .expect("track 1's metadata");
    bytes[at..at + 11].copy_from_slice(b"FRAMES:900 ");
    std::fs::write(&orbit, &bytes).unwrap();
    orbit_chd_is_refused(&env, &folder, selection, "track 1 has 900 frames");
}

/// Asserts the Job recorded, as it ended, all its meter counted: what the build's recovery read and wrote as it
/// failed included.
fn assert_recorded_as_metered(env: &Env, job: &stage_select_api::Job) {
    let counted = env.store.meter().so_far(job.id).expect("metered").counted;
    let recorded = job.throughput.expect("its throughput");
    assert_eq!(
        (recorded.bytes_read, recorded.bytes_written),
        (counted.read, counted.written),
        "recorded as it ended, against counted by its meter"
    );
    assert_eq!(
        env.store.job(job.id).unwrap(),
        *job,
        "nothing is recorded after it ends"
    );
}

#[test]
fn removing_a_multi_disc_release_by_its_name_removes_each_of_its_discs() {
    use stage_select_api::build::{GameRemoval, PlanChoices, RemoveAction, RemoveGames};
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);

    let plan = env
        .store
        .plan_game_removal(
            folder.id,
            &RemoveGames {
                games: vec!["Saga (USA)".into()],
                action: RemoveAction::SetAside,
            },
        )
        .unwrap();
    let games: Vec<&str> = plan
        .content
        .choices
        .remove
        .iter()
        .map(|r| r.game.as_str())
        .collect();
    assert_eq!(games, SAGA);
    env.build(&plan);
    assert!(
        env.files().iter().all(|f| !f.starts_with(MULTIDISC)),
        "{:?}",
        env.files()
    );
    let removed: Vec<String> = env
        .store
        .library_folder(folder.id)
        .unwrap()
        .removed
        .into_iter()
        .map(|g| g.name)
        .collect();
    assert_eq!(removed, SAGA);

    // A game the selection doesn't build is refused, though the folder holds its files: removing it leaves nothing out.
    let restored = env
        .store
        .restore_games(
            folder.id,
            &stage_select_api::build::RestoreGames {
                games: SAGA.map(String::from).to_vec(),
            },
        )
        .unwrap();
    assert!(restored.removed.is_empty());
    env.built(&folder, selection);
    let fewer = env.selection(&[CD]);
    let refused = env.store.plan_build_with(
        folder.id,
        &PlanBuild {
            choices: PlanChoices {
                remove: vec![GameRemoval {
                    game: SAGA[0].into(),
                    action: RemoveAction::SetAside,
                }],
                ..Default::default()
            },
            ..PlanBuild::new(fewer)
        },
    );
    assert!(
        matches!(&refused, Err(stage_select_store::Error::Refused(why)) if why.contains("leaves nothing out")),
        "{refused:?}"
    );
}

#[test]
fn a_build_cancelled_once_the_first_loose_file_of_a_converted_disc_is_published_finishes_the_disc()
{
    let env = Env::new(StorageFormat::TorrentZip);
    let folder = env.folder();
    let selection = env.selection(&ALL);
    env.built(&folder, selection);
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        delete_originals: Some(true),
        ..Default::default()
    });
    let plan = env.plan(&folder, selection);
    let first = plan
        .content
        .items
        .iter()
        .filter(|item| item.kind.writes())
        .position(|item| item.game == CD)
        .unwrap() as i64;

    // A Game is one unit: a cancel once one of its files is in place puts the rest in place too, and disposes of
    // its ZIP, so that the Game ends wholly new rather than half converted.
    let job = env.build_cancelled_at(&plan, move |fault| {
        fault == stage_select_store::Fault::AfterPublish(first)
    });
    assert_eq!(job.state, JobState::Interrupted);
    let files = env.files();
    assert!(!files.contains(&"Orbit (USA).zip".to_string()), "{files:?}");
    for track in [
        "Orbit (USA).cue/Orbit (USA).cue",
        "Orbit (USA).cue/Orbit (USA) (Track 1).bin",
        "Orbit (USA).cue/Orbit (USA) (Track 2).bin",
    ] {
        assert!(files.contains(&track.to_string()), "{files:?}");
    }
}

#[test]
fn a_disc_whose_loose_file_breaks_before_its_zip_is_disposed_of_keeps_its_zip_in_place() {
    let env = Env::new(StorageFormat::TorrentZip);
    let folder = env.folder();
    let selection = env.selection(&[CD]);
    env.built(&folder, selection);
    env.set(SystemStorage {
        format: Some(StorageFormat::LooseFolder),
        delete_originals: Some(true),
        ..Default::default()
    });
    let plan = env.plan(&folder, selection);
    let last = (plan
        .content
        .items
        .iter()
        .filter(|i| i.kind.writes())
        .count()
        - 1) as i64;
    let broken = env.dir().join("Orbit (USA).cue/Orbit (USA) (Track 1).bin");
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == stage_select_store::Fault::AfterPublish(last) {
                std::fs::write(&broken, b"broken track").unwrap();
            }
        })));
    let job = env.run(&plan);
    env.store.hook_faults(None);

    // Every file of the Game is verified before its ZIP goes anywhere, so a broken track leaves the ZIP where it is.
    assert!(
        env.dir().join("Orbit (USA).zip").is_file(),
        "{:?}",
        env.files()
    );
    assert!(env.kept(&folder).is_empty(), "{:?}", env.kept(&folder));
    let items = env.items(&job);
    let zip = items
        .iter()
        .find(|i| i.target == "Orbit (USA).zip")
        .expect("the ZIP's disposal is an item");
    assert_eq!(zip.state, ItemState::Failed, "{items:?}");
    assert_eq!(
        zip.error.as_deref(),
        Some(
            "Orbit (USA).zip stays as it is: Orbit (USA).cue/Orbit (USA) (Track 1).bin does not verify: \
             Orbit (USA) (Track 1).bin: it does not hash to the DAT's ROM"
        ),
        "{items:?}"
    );
}

#[test]
fn a_conversion_stopped_between_two_deletions_of_its_originals_is_finished_by_the_next_build() {
    let env = Env::new(StorageFormat::LooseFolder);
    let folder = env.folder();
    let selection = env.selection(&[CD]);
    env.built(&folder, selection);
    env.set(SystemStorage {
        format: Some(StorageFormat::TorrentZip),
        delete_originals: Some(true),
        ..Default::default()
    });
    let plan = env.plan(&folder, selection);
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.claim_job().unwrap().unwrap();
    env.store.hook_faults(Some(std::sync::Arc::new(|fault| {
        if matches!(fault, stage_select_store::Fault::AfterUnlink(_)) {
            panic!("killed at {fault:?}");
        }
    })));
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.run_build_job(job.id, None)
    }));
    assert!(interrupted.is_err());
    let Env { tmp, store, sha256 } = env;
    let path = store.dir().to_path_buf();
    drop(store);
    let store = Store::open(&path).unwrap();
    store.recover_jobs(WORKERS).unwrap();
    assert!(store.recover_builds().unwrap().is_empty());
    assert!(store.recover_kept_deletions().unwrap().is_empty());
    let env = Env { tmp, store, sha256 };

    // The two originals left still belong to the Conversion, though they hold only part of the Game's ROMs.
    let plan = env.plan(&folder, selection);
    assert_eq!(
        plan.content.removals.len(),
        2,
        "{:?}",
        plan.content.removals
    );
    assert!(
        plan.content
            .removals
            .iter()
            .all(|removal| removal.converts_to.as_deref() == Some("Orbit (USA).zip")),
        "{:?}",
        plan.content.removals
    );
    env.run(&plan);
    assert_eq!(env.files(), ["Orbit (USA).zip"]);
    assert!(env.kept(&folder).is_empty(), "{:?}", env.kept(&folder));
}
