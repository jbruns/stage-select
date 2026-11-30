//! Recovering a Library Folder whose files or marker are gone (#400): Recreate, which writes a new marker, forgets
//! what the store recorded of what is no longer there, and abandons each Placed Game whose only copy was lost there;
//! a plan's Marker blocker, which names it; a cleanup that forgets a missing built file after an interrupted first
//! Build; and a Repair fill that gives a lost Placement back to its Source Set instead. Each test reproduces, with
//! synthetic files, the Host's sequence: a first Build cancelled under Single Copy, the storage policy changed, the
//! placed files deleted, then the folder.

use stage_select_api::build::{BlockerKind, ItemKind, Plan, PlanCleanup};
use stage_select_api::lifecycle::{ApproveRecreation, RecreateGone, Recreation};
use stage_select_api::roots::{RootKind, RootSpec};
use stage_select_api::storage::StorageFormat;
use stage_select_api::{AuditEvidence, GameStatus, JobState};

use crate::common::*;
use crate::single_copy::{Env, SET, WORKERS};

const PONG: &str = "Pong (USA)";
const COMBAT: &str = "Combat (USA)";
const YARS: &str = "Yars (USA)";

fn games() -> Vec<(&'static str, Vec<RomSpec>)> {
    vec![
        (PONG, vec![rom("Pong (USA).a26", b"pong")]),
        (COMBAT, vec![rom("Combat (USA).a26", b"combat")]),
        (YARS, vec![rom("Yars (USA).a26", b"yars")]),
    ]
}

/// Approves `plan`, runs its Build, and cancels it once `game` is recorded placed, as you would from the workbench.
fn build_cancelled_once_placed(env: &Env, plan: &Plan, game: &str) -> stage_select_api::Job {
    let seq = seq_of(plan, game);
    build_cancelled_at(env, plan, stage_select_store::Fault::PlaceRecorded(seq))
}

/// The sequence number of `plan`'s item for `game`.
fn seq_of(plan: &Plan, game: &str) -> i64 {
    plan.content
        .items
        .iter()
        .position(|i| i.game == game)
        .unwrap() as i64
}

/// Approves `plan`, runs its Build, and cancels it at `at`.
fn build_cancelled_at(
    env: &Env,
    plan: &Plan,
    at: stage_select_store::Fault,
) -> stage_select_api::Job {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, mpsc};
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.claim_job().unwrap().unwrap();
    let (reached, reached_rx) = mpsc::channel();
    let (go, go_rx) = mpsc::channel::<()>();
    let (reached, go_rx) = (Mutex::new(reached), Mutex::new(go_rx));
    let fired = AtomicBool::new(false);
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == at && !fired.swap(true, Ordering::SeqCst) {
                reached.lock().unwrap().send(()).unwrap();
                go_rx.lock().unwrap().recv().unwrap();
            }
        })));
    let ended = std::thread::scope(|scope| {
        let running = scope.spawn(|| env.store.run_build_job(job.id, None));
        reached_rx
            .recv_timeout(std::time::Duration::from_secs(120))
            .expect("the build reached the fault");
        env.store.cancel_job(job.id).unwrap();
        go.send(()).unwrap();
        running.join().unwrap().unwrap()
    });
    env.store.hook_faults(None);
    ended
}

/// The Host's sequence: Pong, Combat and Yars in the Source Set as TorrentZip, a first Build under Single Copy
/// cancelled once Pong and Combat are placed, the storage policy changed to loose files, and the two placed ZIPs
/// deleted by hand. `then` says what else is deleted: the whole folder, or only what was in it. Returns the
/// Selection.
fn host_sequence(env: &Env, folder_too: bool) -> i64 {
    for (game, rom) in [(PONG, "pong"), (COMBAT, "combat"), (YARS, "yars")] {
        write_torrentzip(
            &env.set().join(format!("{game}.zip")),
            &[(&format!("{game}.a26"), rom.as_bytes())],
        );
    }
    env.audit(AuditEvidence::Full);
    env.single_copy(StorageFormat::TorrentZip);
    let selection = env.select(&[PONG, COMBAT, YARS]);
    let plan = env.plan(&env.folder, selection);
    let placing: Vec<&str> = plan
        .content
        .items
        .iter()
        .filter(|i| i.kind == ItemKind::Place)
        .map(|i| i.game.as_str())
        .collect();
    assert_eq!(placing.len(), 3, "{:#?}", plan.content.items);
    let ended = build_cancelled_once_placed(env, &plan, placing[1]);
    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    let placed = env.store.placed_files(SET).unwrap();
    assert_eq!(placed.len(), 2, "{placed:?}");
    assert!(
        env.store
            .library_folder(env.folder.id)
            .unwrap()
            .build
            .is_none(),
        "a cancelled first build leaves no current build"
    );

    env.single_copy(StorageFormat::Loose);
    for p in &placed {
        std::fs::remove_file(env.library().join(&p.path)).unwrap();
    }
    if folder_too {
        std::fs::remove_dir_all(env.library()).unwrap();
    } else {
        for entry in std::fs::read_dir(env.library()).unwrap() {
            let path = entry.unwrap().path();
            match path.is_dir() {
                true => std::fs::remove_dir_all(&path).unwrap(),
                false => std::fs::remove_file(&path).unwrap(),
            }
        }
    }
    selection
}

fn plan_recreation(env: &Env) -> Recreation {
    env.store
        .plan_library_folder_recreation(env.folder.id)
        .unwrap()
}

fn approve(
    env: &Env,
    plan: &Recreation,
    abandon: &[&str],
) -> stage_select_store::Result<Recreation> {
    env.store.approve_library_folder_recreation(
        plan.id,
        &ApproveRecreation {
            digest: plan.digest.clone(),
            abandon: abandon.iter().map(|g| g.to_string()).collect(),
        },
        "Operator",
    )
}

fn abandoned(plan: &Recreation) -> Vec<&str> {
    plan.abandons.iter().map(|g| g.game.as_str()).collect()
}

fn statuses(env: &Env) -> std::collections::BTreeMap<String, GameStatus> {
    env.audit(AuditEvidence::Full)
        .games
        .into_iter()
        .map(|g| (g.name, g.status))
        .collect()
}

#[test]
fn a_folder_deleted_after_a_cancelled_single_copy_build_is_recreated_giving_up_its_lost_games_and_built_again()
 {
    let env = Env::with(&games());
    let selection = host_sequence(&env, true);
    let lost: Vec<String> = {
        let mut lost: Vec<String> = env
            .store
            .placed_files(SET)
            .unwrap()
            .into_iter()
            .map(|p| p.game)
            .collect();
        lost.sort();
        lost
    };

    // The folder can't be built into, and its plan says how to recreate it.
    let blocked = env.plan(&env.folder, selection);
    assert!(!blocked.approvable());
    let missing = blocked
        .content
        .blockers
        .iter()
        .find(|b| b.kind == BlockerKind::FolderMissing)
        .unwrap_or_else(|| panic!("{:?}", blocked.content.blockers));
    assert!(missing.message.contains("recreate"), "{}", missing.message);
    // So do the source set's placements, which count the games that lost their only copy there.
    let placed = env.store.placed_files(SET).unwrap();
    assert_eq!(
        env.store.lost_placements(&placed).unwrap(),
        std::collections::BTreeMap::from([(env.folder.id, 2)])
    );

    let plan = plan_recreation(&env);
    assert_eq!(plan.gone, RecreateGone::Folder);
    assert_eq!(plan.creates, ["atari"]);
    assert_eq!(abandoned(&plan), lost);
    assert!(
        plan.abandons
            .iter()
            .all(|g| g.files.iter().all(|f| !f.there))
    );
    assert!(!env.library().exists(), "planning changes nothing");

    // Each game it abandons is confirmed, or nothing is done.
    let refused = approve(&env, &plan, &[lost[0].as_str()]).unwrap_err();
    assert!(refused.to_string().contains(&lost[1]), "{refused}");
    assert!(!env.library().exists());

    let done = approve(
        &env,
        &plan,
        &lost.iter().map(String::as_str).collect::<Vec<_>>(),
    )
    .unwrap();
    assert_eq!(done.outcome.as_deref(), Some("recreated"), "{done:?}");
    assert!(env.library().join(".stage-select/marker").is_file());
    assert!(env.store.placed_files(SET).unwrap().is_empty());
    assert!(env.store.built_files(env.folder.id).unwrap().is_empty());
    // Given up, the lost games are missing from their source set; Yars was never placed.
    let found = statuses(&env);
    for game in &lost {
        assert_eq!(found[game], GameStatus::Missing, "{game}");
    }
    assert_eq!(found[YARS], GameStatus::Complete);

    let plan = env.plan(&env.folder, selection);
    assert!(plan.approvable(), "{:?}", plan.content.blockers);
    assert_eq!(env.build(&plan).state, JobState::Succeeded);
    assert_eq!(
        crate::single_copy::names(&env.library()),
        ["Yars (USA).a26"],
        "the next build writes the folder again, as the policy now stores it"
    );
    assert!(
        env.store
            .placed_files(SET)
            .unwrap()
            .iter()
            .all(|p| p.game == YARS)
    );
}

/// Registers the Ingest Folder `in`, settling at once, and writes each of `files` in it, scanned twice so that each
/// settles and is assessed.
fn ingest(env: &Env, files: &[(&str, &[u8])]) {
    let dir = env.tmp.path().join("in");
    crate::register(
        &env.store,
        &[RootSpec::new("in", &dir).of_kind(RootKind::Ingest)],
    );
    env.store
        .update_settings(
            &stage_select_api::settings::SettingsUpdate {
                ingest_folders: Some(
                    [(
                        "in".to_owned(),
                        stage_select_api::settings::IngestCadence {
                            settle_secs: 0,
                            scan_every_minutes: None,
                        },
                    )]
                    .into(),
                ),
                ..Default::default()
            },
            "Operator",
        )
        .unwrap();
    env.store.register_ingest_folder("in").unwrap();
    for (name, bytes) in files {
        std::fs::write(dir.join(name), bytes).unwrap();
    }
    for _ in 0..2 {
        let job = env.store.enqueue_ingest_scan("in", "Operator").unwrap();
        env.store.claim_job().unwrap().unwrap();
        let ended = env.store.run_ingest_scan_job(job.id).unwrap();
        assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    }
}

/// Approves `plan` and runs its Repair Job, then the incremental Audit it owes.
fn repair(env: &Env, plan: &stage_select_api::repair::RepairPlan) {
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let job = approved.job.expect("an approved repair has a job");
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job);
    let ended = env.store.run_repair_job(job, None).unwrap();
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    env.store.fulfil_repair_audits().unwrap();
    let done = env.store.repair_plan(plan.id).unwrap();
    let audit = done.audit_job.expect("a repair queues an audit");
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, audit);
    assert_eq!(
        env.store.run_audit_job(audit, None).unwrap().state,
        JobState::Succeeded
    );
}

#[test]
fn a_folder_emptied_of_its_marker_after_a_cancelled_single_copy_build_gets_its_lost_games_back_by_ingest_and_repair()
 {
    let env = Env::with(&games());
    let selection = host_sequence(&env, false);
    let lost: Vec<String> = env
        .store
        .placed_files(SET)
        .unwrap()
        .into_iter()
        .map(|p| p.game)
        .collect();

    // At generation 0 an empty folder with no marker is refused by a Build, so it is by its plan, which says how out.
    let blocked = env.plan(&env.folder, selection);
    assert!(!blocked.approvable());
    let marker = blocked
        .content
        .blockers
        .iter()
        .find(|b| b.kind == BlockerKind::Marker)
        .unwrap_or_else(|| panic!("{:?}", blocked.content.blockers));
    assert!(marker.message.contains("recreate"), "{}", marker.message);
    let placed = env.store.placed_files(SET).unwrap();
    assert_eq!(
        env.store.lost_placements(&placed).unwrap(),
        std::collections::BTreeMap::from([(env.folder.id, 2)])
    );
    assert!(
        marker
            .message
            .contains("2 placed games lost their only copy here. Add them to an ingest folder and plan a repair"),
        "{}",
        marker.message
    );

    // An audit finds them missing, and an ingest folder holds them.
    let found = statuses(&env);
    for game in &lost {
        assert_eq!(found[game], GameStatus::Missing, "{game}");
    }
    ingest(
        &env,
        &[("pong.a26", b"pong".as_slice()), ("combat.a26", b"combat")],
    );
    let plan = env
        .store
        .plan_repair(SET, &stage_select_api::repair::PlanRepair::default())
        .unwrap();
    repair(&env, &plan);
    assert!(
        env.store.placed_files(SET).unwrap().is_empty(),
        "a fill in the source set's folder forgets the lost placements, with no marker written by hand"
    );
    let found = statuses(&env);
    for game in &lost {
        assert_eq!(found[game], GameStatus::Complete, "{game}");
    }

    let recreation = plan_recreation(&env);
    assert_eq!(recreation.gone, RecreateGone::Marker);
    assert!(recreation.creates.is_empty());
    assert!(abandoned(&recreation).is_empty(), "{recreation:?}");
    assert_eq!(
        approve(&env, &recreation, &[]).unwrap().outcome.as_deref(),
        Some("recreated")
    );

    let plan = env.plan(&env.folder, selection);
    assert!(plan.approvable(), "{:?}", plan.content.blockers);
    assert_eq!(env.build(&plan).state, JobState::Succeeded);
    assert_eq!(
        crate::single_copy::names(&env.library()),
        ["Combat (USA).a26", "Pong (USA).a26", "Yars (USA).a26"]
    );
    assert_eq!(env.store.placed_files(SET).unwrap().len(), 3);
}

#[test]
fn recreate_refuses_while_the_folder_and_its_marker_are_there_or_its_root_is_missing() {
    let env = Env::new();
    let refused = env
        .store
        .plan_library_folder_recreation(env.folder.id)
        .unwrap_err();
    assert!(
        refused.to_string().contains("nothing to recreate"),
        "{refused}"
    );

    std::fs::remove_dir_all(env.tmp.path().join("roots/play")).unwrap();
    let refused = env
        .store
        .plan_library_folder_recreation(env.folder.id)
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("check that the share is mounted"),
        "{refused}"
    );
    assert!(!env.tmp.path().join("roots/play").exists());
}

#[test]
fn recreate_refuses_where_the_folder_would_be_made_on_another_device_than_its_files_were_on() {
    let env = Env::with(&games());
    host_sequence(&env, true);
    // As though its files were on a share mounted where the folder was.
    let db =
        rusqlite::Connection::open(env.store.dir().join(stage_select_store::DATABASE)).unwrap();
    db.execute("UPDATE placed_files SET dev = dev + 1", [])
        .unwrap();
    db.execute("UPDATE built_files SET dev = dev + 1", [])
        .unwrap();
    drop(db);

    let refused = env
        .store
        .plan_library_folder_recreation(env.folder.id)
        .unwrap_err();
    assert!(
        refused.to_string().contains("another device")
            && refused
                .to_string()
                .contains("check that the share is mounted"),
        "{refused}"
    );
    assert!(!env.library().exists());
}

#[test]
fn a_deleted_folders_lost_games_are_got_back_by_ingest_and_repair_before_it_is_recreated() {
    let env = Env::with(&games());
    let selection = host_sequence(&env, true);
    let lost: Vec<String> = env
        .store
        .placed_files(SET)
        .unwrap()
        .into_iter()
        .map(|p| p.game)
        .collect();

    // The folder is gone, but its root is there, on the device its files were on: its games are missing, not unread.
    let found = statuses(&env);
    for game in &lost {
        assert_eq!(found[game], GameStatus::Missing, "{game}");
    }
    ingest(
        &env,
        &[("pong.a26", b"pong".as_slice()), ("combat.a26", b"combat")],
    );
    let plan = env
        .store
        .plan_repair(SET, &stage_select_api::repair::PlanRepair::default())
        .unwrap();
    repair(&env, &plan);
    assert!(
        env.store.placed_files(SET).unwrap().is_empty(),
        "a fill in the source set's folder forgets the lost placements though their folder can't be opened"
    );

    let recreation = plan_recreation(&env);
    assert_eq!(recreation.gone, RecreateGone::Folder);
    assert!(abandoned(&recreation).is_empty(), "{recreation:?}");
    approve(&env, &recreation, &[]).unwrap();
    let plan = env.plan(&env.folder, selection);
    assert!(plan.approvable(), "{:?}", plan.content.blockers);
    assert_eq!(env.build(&plan).state, JobState::Succeeded);
    assert_eq!(env.store.placed_files(SET).unwrap().len(), 3);
}

#[test]
fn a_cleanup_forgets_a_built_file_missing_from_a_folder_whose_first_build_was_interrupted() {
    let env = Env::with(&games());
    for (game, rom) in [(PONG, "pong"), (COMBAT, "combat"), (YARS, "yars")] {
        write_torrentzip(
            &env.set().join(format!("{game}.zip")),
            &[(&format!("{game}.a26"), rom.as_bytes())],
        );
    }
    env.audit(AuditEvidence::Full);
    let selection = env.select(&[PONG, COMBAT, YARS]);
    let plan = env.plan(&env.folder, selection);
    let first = plan.content.items[0].clone();
    assert_eq!(first.kind, ItemKind::Copy, "{first:?}");
    let ended = build_cancelled_at(&env, &plan, stage_select_store::Fault::AfterPublish(0));
    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    assert!(
        env.store
            .library_folder(env.folder.id)
            .unwrap()
            .build
            .is_none()
    );
    std::fs::remove_file(env.library().join(&first.target)).unwrap();

    let request = PlanCleanup {
        forget: vec![first.target.clone()],
        ..PlanCleanup::default()
    };
    let cleanup = env.store.plan_cleanup(env.folder.id, &request).unwrap();
    assert!(cleanup.approvable(), "{:?}", cleanup.content.blockers);
    assert_eq!(env.build(&cleanup).state, JobState::Succeeded);

    assert!(
        !env.store
            .built_files(env.folder.id)
            .unwrap()
            .iter()
            .any(|f| f.target == first.target),
        "its record is forgotten"
    );
    // A file still there is not forgotten.
    let built = env.store.built_files(env.folder.id).unwrap();
    if let Some(there) = built.first() {
        let request = PlanCleanup {
            forget: vec![there.target.clone()],
            ..PlanCleanup::default()
        };
        let refused = env.store.plan_cleanup(env.folder.id, &request).unwrap();
        assert!(!refused.approvable());
    }
    let next = env.plan(&env.folder, selection);
    assert!(next.approvable(), "{:?}", next.content.blockers);
    assert_eq!(env.build(&next).state, JobState::Succeeded);
    assert_eq!(
        crate::single_copy::names(&env.library()),
        ["Combat (USA).zip", "Pong (USA).zip", "Yars (USA).zip"]
    );
}

/// Pong, alone in the Source Set as TorrentZip, planned under Single Copy to be placed by a rename. Returns the plan.
fn pong_placed_by_rename(env: &Env) -> Plan {
    write_torrentzip(
        &env.set().join(format!("{PONG}.zip")),
        &[(&format!("{PONG}.a26"), b"pong".as_slice())],
    );
    env.audit(AuditEvidence::Full);
    env.single_copy(StorageFormat::TorrentZip);
    let selection = env.select(&[PONG]);
    env.plan(&env.folder, selection)
}

#[test]
fn a_build_stopped_once_it_moved_a_games_only_copy_is_recovered_not_given_up_when_the_folder_is_recreated()
 {
    let env = Env::with(&games());
    let plan = pong_placed_by_rename(&env);
    env.build_until(&plan, |f| {
        matches!(f, stage_select_store::Fault::PlaceMoved(_))
    });
    let moved = env.library().join(format!("{PONG}.zip"));
    assert!(
        moved.is_file(),
        "the only copy is in the folder, its placement not recorded"
    );
    std::fs::remove_file(env.library().join(".stage-select/marker")).unwrap();
    let (env, blocked) = env.restart();
    assert_eq!(blocked.len(), 1, "recovery needs the marker: {blocked:?}");

    let recreation = plan_recreation(&env);
    assert_eq!(recreation.gone, RecreateGone::Marker);
    assert!(abandoned(&recreation).is_empty(), "{recreation:?}");
    match approve(&env, &recreation, &[]) {
        Ok(done) => assert_eq!(done.outcome.as_deref(), Some("recreated"), "{done:?}"),
        Err(e) => assert!(e.to_string().contains("recover"), "{e}"),
    }

    // Wherever the move left Pong, the source set still knows where its only copy is.
    assert_eq!(statuses(&env)[PONG], GameStatus::Complete);
    let placed = env.store.placed_files(SET).unwrap();
    assert!(
        moved.is_file() == placed.iter().any(|p| p.game == PONG),
        "{placed:?}"
    );
}

#[test]
fn a_build_stopped_once_it_staged_a_file_leaves_no_staging_behind_a_recreated_folder() {
    let env = Env::with(&games());
    for (game, rom) in [(PONG, "pong"), (COMBAT, "combat")] {
        write_torrentzip(
            &env.set().join(format!("{game}.zip")),
            &[(&format!("{game}.a26"), rom.as_bytes())],
        );
    }
    env.audit(AuditEvidence::Full);
    let selection = env.select(&[PONG, COMBAT]);
    let plan = env.plan(&env.folder, selection);
    env.build_until(&plan, |f| matches!(f, stage_select_store::Fault::Staged(_)));
    assert!(env.library().join(".stage-select/staging").is_dir());
    std::fs::remove_file(env.library().join(".stage-select/marker")).unwrap();
    let (env, blocked) = env.restart();
    assert_eq!(blocked.len(), 1, "recovery needs the marker: {blocked:?}");

    let recreation = plan_recreation(&env);
    assert_eq!(
        approve(&env, &recreation, &[]).unwrap().outcome.as_deref(),
        Some("recreated")
    );
    assert!(!env.library().join(".stage-select/staging").exists());
    let next = env.plan(&env.folder, selection);
    assert!(next.approvable(), "{:?}", next.content.blockers);
    assert_eq!(env.build(&next).state, JobState::Succeeded);
}

/// Pong and Combat, in the Source Set as TorrentZip, built into the folder as copies. Returns the Selection.
fn built_as_copies(env: &Env) -> i64 {
    for (game, rom) in [(PONG, "pong"), (COMBAT, "combat")] {
        write_torrentzip(
            &env.set().join(format!("{game}.zip")),
            &[(&format!("{game}.a26"), rom.as_bytes())],
        );
    }
    env.audit(AuditEvidence::Full);
    let selection = env.select(&[PONG, COMBAT]);
    let plan = env.plan(&env.folder, selection);
    assert_eq!(env.build(&plan).state, JobState::Succeeded);
    selection
}

#[test]
fn a_built_file_put_back_after_the_plan_was_made_is_not_forgotten_and_the_plan_is_refused() {
    let env = Env::with(&games());
    built_as_copies(&env);
    let zip = env.library().join(format!("{PONG}.zip"));
    let bytes = std::fs::read(&zip).unwrap();
    std::fs::remove_file(&zip).unwrap();
    std::fs::remove_file(env.library().join(".stage-select/marker")).unwrap();
    let recreation = plan_recreation(&env);
    assert_eq!(recreation.built_files, [format!("{PONG}.zip")]);

    // Put back, byte for byte, as a new file renamed into place.
    let tmp = env.library().join("pong.tmp");
    std::fs::write(&tmp, &bytes).unwrap();
    std::fs::rename(&tmp, &zip).unwrap();
    let refused = approve(&env, &recreation, &[]).unwrap_err();
    assert!(
        refused.to_string().contains("changed since the plan"),
        "{refused}"
    );
    assert!(
        env.store
            .built_files(env.folder.id)
            .unwrap()
            .iter()
            .any(|f| f.target == format!("{PONG}.zip")),
        "its record stays, for the folder's check to say what changed"
    );
    let again = plan_recreation(&env);
    assert!(again.built_files.is_empty(), "{again:?}");
}

#[test]
fn a_folder_whose_share_was_mounted_again_on_a_new_device_is_recreated_keeping_the_files_still_there()
 {
    use std::os::unix::fs::MetadataExt;
    let env = Env::with(&games());
    built_as_copies(&env);
    std::fs::remove_file(env.library().join(".stage-select/marker")).unwrap();
    // The library root is a mount point that came back with a new device number.
    let root = env.tmp.path().join("roots/play");
    let dev = std::fs::metadata(&root).unwrap().dev();
    stage_select_store::pretend_device(&root, Some(dev + 1));
    let planned = env.store.plan_library_folder_recreation(env.folder.id);
    stage_select_store::pretend_device(&root, None);
    let recreation = planned.unwrap();
    assert!(recreation.built_files.is_empty(), "{recreation:?}");

    stage_select_store::pretend_device(&root, Some(dev + 1));
    let done = approve(&env, &recreation, &[]);
    stage_select_store::pretend_device(&root, None);
    assert_eq!(done.unwrap().outcome.as_deref(), Some("recreated"));
    assert_eq!(env.store.built_files(env.folder.id).unwrap().len(), 2);
}

#[test]
fn recreate_refuses_a_folder_that_is_a_bare_mount_point_on_another_device() {
    use std::os::unix::fs::MetadataExt;
    let env = Env::with(&games());
    built_as_copies(&env);
    std::fs::remove_file(env.library().join(".stage-select/marker")).unwrap();
    // The folder and its root both read as another device than the files were on, as the root's own filesystem does
    // where a share was mounted below it: no folder between them is a mount point.
    let parent = env.tmp.path().join("roots");
    let dev = std::fs::metadata(&parent).unwrap().dev();
    stage_select_store::pretend_device(&parent, Some(dev + 1));
    let refused = env.store.plan_library_folder_recreation(env.folder.id);
    stage_select_store::pretend_device(&parent, None);
    let refused = refused.unwrap_err();
    assert!(refused.to_string().contains("another device"), "{refused}");
}

#[test]
fn a_leftover_marker_new_that_is_no_marker_is_removed_and_the_folder_recreated() {
    let env = Env::with(&games());
    built_as_copies(&env);
    std::fs::remove_file(env.library().join(format!("{PONG}.zip"))).unwrap();
    std::fs::remove_file(env.library().join(".stage-select/marker")).unwrap();
    std::fs::write(
        env.library().join(".stage-select/marker.new"),
        b"{\"half\":",
    )
    .unwrap();

    let recreation = plan_recreation(&env);
    assert_eq!(recreation.built_files, [format!("{PONG}.zip")]);
    let done = approve(&env, &recreation, &[]);
    let built: Vec<String> = env
        .store
        .built_files(env.folder.id)
        .unwrap()
        .into_iter()
        .map(|f| f.target)
        .collect();
    match done {
        Ok(done) => {
            assert_eq!(done.outcome.as_deref(), Some("recreated"));
            assert_eq!(built, [format!("{COMBAT}.zip")]);
            assert!(env.library().join(".stage-select/marker").is_file());
        }
        Err(e) => assert!(built.contains(&format!("{PONG}.zip")), "{e}: {built:?}"),
    }
}

#[test]
fn a_leftover_marker_new_that_is_a_marker_stage_select_didnt_write_is_refused_before_anything_changes()
 {
    let env = Env::with(&games());
    built_as_copies(&env);
    std::fs::remove_file(env.library().join(format!("{PONG}.zip"))).unwrap();
    let marker = env.library().join(".stage-select/marker");
    std::fs::rename(&marker, env.library().join(".stage-select/marker.new")).unwrap();

    let refused = env
        .store
        .plan_library_folder_recreation(env.folder.id)
        .unwrap_err();
    assert!(refused.to_string().contains("marker.new"), "{refused}");
    assert!(!marker.exists());
    assert_eq!(env.store.built_files(env.folder.id).unwrap().len(), 2);
}
