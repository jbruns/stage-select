//! No CHD is made of a DVD image over the maker's limit (#565): a plan keeps it TorrentZip, saying why, and its whole
//! release with it, as a disc whose cue sheet the maker refuses; a CHD of it already here and as built stays. The
//! limit is 9 GiB; these tests set a smaller one through the store's seam, so that no image is larger than a few
//! hundred KiB.

use super::*;
use stage_select_api::build::{ItemKind, KeepReason};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Atlas's image: 400 sectors.
const ATLAS_BYTES: u64 = 2048 * 400;

/// Whether a note of `plan` says `game` stays TorrentZip, as its image is larger than a CHD is made of.
fn says_too_large(plan: &Plan, game: &str) -> bool {
    plan.content.notes.iter().any(|n| {
        n.starts_with(&format!("{game} stays TorrentZip, not CHD: its image is "))
            && n.contains("the largest a build makes a CHD of")
    })
}

/// Runs `plan`'s Build, counting the discs whose inputs it reads for a CHD and the CHDs it begins.
fn build_counting(env: &Env, plan: &Plan) -> (stage_select_api::Job, usize, usize) {
    let read = Arc::new(AtomicUsize::new(0));
    let made = Arc::new(AtomicUsize::new(0));
    let (r, m) = (read.clone(), made.clone());
    let job = env.build_hooked(plan, move |fault| match fault {
        stage_select_store::Fault::ChdSourceRead(..) => {
            r.fetch_add(1, Ordering::SeqCst);
        }
        stage_select_store::Fault::ChdMaking(..) => {
            m.fetch_add(1, Ordering::SeqCst);
        }
        _ => {}
    });
    (
        job,
        read.load(Ordering::SeqCst),
        made.load(Ordering::SeqCst),
    )
}

/// Whether `plan` changes nothing.
fn all_unchanged(plan: &Plan) -> bool {
    plan.content
        .items
        .iter()
        .all(|i| i.kind == ItemKind::Unchanged)
}

/// An image over the limit stays TorrentZip in its plan, saying why, and the build applies it with no CHD begun; a
/// check and a plan again take it as it is. One at the limit is still made a CHD.
#[test]
fn a_dvd_image_over_the_limit_stays_torrentzip_in_its_plan_saying_why_and_one_at_it_is_made() {
    let env = Env::new();
    env.store.dvd_image_limit_seam(ATLAS_BYTES - 2048);
    let (folder, selection) = env.folder(&[DVD, CD]);
    let plan = env.plan(&folder, selection);
    assert_eq!(target_of(&plan, DVD), ("Atlas (USA).zip".into(), false));
    assert_eq!(target_of(&plan, CD), ("Orbit (USA).chd".into(), true));
    assert!(says_too_large(&plan, DVD), "{:?}", plan.content.notes);

    let (job, _, made) = build_counting(&env, &plan);
    assert_eq!(job.state, JobState::Succeeded, "{:?}", env.items(&job));
    assert_eq!(made, 1, "Orbit's CHD alone");
    assert!(env.dir().join("Atlas (USA).zip").is_file());
    assert!(!env.dir().join("Atlas (USA).chd").exists());
    let check = env.check(&folder);
    assert!(check.drift.is_empty(), "{:?}", check.drift);
    assert_eq!(
        outcome(&check, "Atlas (USA).zip"),
        (FileOutcome::Unchanged, false)
    );
    let again = env.plan(&folder, selection);
    assert!(all_unchanged(&again), "{:#?}", again.content.items);

    let env = Env::new();
    env.store.dvd_image_limit_seam(ATLAS_BYTES);
    let (folder, selection) = env.folder(&[DVD]);
    let plan = env.plan(&folder, selection);
    assert_eq!(target_of(&plan, DVD), ("Atlas (USA).chd".into(), true));
    assert!(!says_too_large(&plan, DVD), "{:?}", plan.content.notes);
    let job = env.build(&plan);
    assert_eq!(job.state, JobState::Succeeded, "{:?}", env.items(&job));
    assert!(env.dir().join("Atlas (USA).chd").is_file());
}

/// One disc of a release over the limit keeps every disc of it TorrentZip, with no playlist, as a refused cue sheet's
/// does.
#[test]
fn a_dvd_image_over_the_limit_keeps_every_disc_of_its_release_torrentzip() {
    let env = Env::new();
    env.store.dvd_image_limit_seam(TOME_BYTES[0]);
    let (folder, selection) = env.folder(&TOME);
    let plan = env.plan(&folder, selection);
    let mut targets: Vec<(String, bool)> = TOME.iter().map(|g| target_of(&plan, g)).collect();
    targets.sort();
    assert_eq!(
        targets,
        [
            ("Tome (USA) (Disc 1).zip".into(), false),
            ("Tome (USA) (Disc 2).zip".into(), false)
        ]
    );
    assert!(says_too_large(&plan, TOME[1]), "{:?}", plan.content.notes);
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("another disc of the same game")),
        "{:?}",
        plan.content.notes
    );
    let job = env.build(&plan);
    assert_eq!(job.state, JobState::Succeeded, "{:?}", env.items(&job));
    assert!(!env.dir().join("Tome (USA).m3u").exists());
    assert!(env.check(&folder).drift.is_empty());
}

/// Builds Atlas's CHD into a new folder; then lowers the limit below Atlas's image and builds again with Orbit added,
/// so that the folder's current build is of a plan that found Atlas over it, and kept its CHD.
fn atlas_built_then_over_the_limit(env: &Env) -> (LibraryFolder, i64) {
    let (folder, selection) = env.folder(&[DVD]);
    assert_eq!(
        env.build(&env.plan(&folder, selection)).state,
        JobState::Succeeded
    );
    env.store.dvd_image_limit_seam(ATLAS_BYTES - 2048);
    let more = env.select(&[DVD, CD]);
    let plan = env.plan(&folder, more);
    keeps_atlas(&plan);
    assert_eq!(env.build(&plan).state, JobState::Succeeded);
    (folder, more)
}

/// Asserts that `plan` keeps Atlas's CHD as it is, saying why it couldn't be made again.
fn keeps_atlas(plan: &Plan) {
    let item = plan.content.items.iter().find(|i| i.game == DVD).unwrap();
    assert!(
        item.kind == ItemKind::Unchanged && item.chd && item.target == "Atlas (USA).chd",
        "{item:?}"
    );
    assert!(
        plan.content.notes.iter().any(|n| {
            n.starts_with("Atlas (USA) stays CHD")
                && n.contains("couldn't be made again")
                && n.contains("the largest a build makes a CHD of")
        }),
        "{:?}",
        plan.content.notes
    );
    assert!(!says_too_large(plan, DVD), "{:?}", plan.content.notes);
}

/// A CHD built here of an image now over the limit stays: plans keep it, a check finds it as built, and a cleanup of
/// the folder leaves it.
#[test]
fn a_chd_here_of_an_image_over_the_limit_stays_and_passes_checks_and_cleanup() {
    let env = Env::new();
    let (folder, selection) = atlas_built_then_over_the_limit(&env);
    let plan = env.plan(&folder, selection);
    keeps_atlas(&plan);
    assert!(all_unchanged(&plan), "{:#?}", plan.content.items);
    let check = env.check(&folder);
    assert!(check.drift.is_empty(), "{:?}", check.drift);
    assert_eq!(
        outcome(&check, "Atlas (USA).chd"),
        (FileOutcome::Unchanged, false)
    );
    // A cleanup of something else there leaves the CHD as built, and the folder checks clean after it.
    std::fs::write(env.dir().join("stray.txt"), b"not a game").unwrap();
    let request = stage_select_api::build::PlanCleanup {
        entries: [(
            "stray.txt".to_owned(),
            stage_select_api::build::CleanupAction::Acknowledge,
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    let cleanup = env.store.plan_cleanup(folder.id, &request).unwrap();
    assert!(cleanup.approvable(), "{:?}", cleanup.content);
    assert!(
        !cleanup.content.items.iter().any(|i| i.game == DVD) && cleanup.content.removals.is_empty(),
        "{:?}",
        cleanup.content
    );
    let job = env.build(&cleanup);
    assert_eq!(job.state, JobState::Succeeded, "{:?}", env.items(&job));
    assert!(env.dir().join("Atlas (USA).chd").is_file());
    let check = env.check(&folder);
    assert!(check.drift.is_empty(), "{:?}", check.drift);
    assert_eq!(
        outcome(&check, "Atlas (USA).chd"),
        (FileOutcome::Unchanged, false)
    );
    keeps_atlas(&env.plan(&folder, selection));
}

/// Once that CHD is lost, a plan lays Atlas out TorrentZip, and a check and a cleanup take the TorrentZip at its name as
/// the plan does.
#[test]
fn a_lost_chd_of_an_image_over_the_limit_is_torrentzip_to_plan_check_and_cleanup_alike() {
    let env = Env::new();
    let (folder, selection) = atlas_built_then_over_the_limit(&env);
    let other = second_folder(&env);
    assert_eq!(
        env.build(&env.plan(&other, env.select(&[DVD]))).state,
        JobState::Succeeded
    );
    let chds = env.tmp.path().join("roots/play/chds");
    std::fs::copy(
        chds.join("Atlas (USA).zip"),
        env.dir().join("Atlas (USA).zip"),
    )
    .unwrap();
    std::fs::remove_file(env.dir().join("Atlas (USA).chd")).unwrap();
    let plan = env.plan(&folder, selection);
    assert!(says_too_large(&plan, DVD), "{:?}", plan.content.notes);
    adopts_zips(&env, &folder, selection, &[DVD]);
}

/// A build approved under a higher limit, as before an upgrade, whose plan lays out a CHD of an image now over it,
/// computes its plan again as it starts and stops there, writing nothing; a plan again keeps it TorrentZip.
#[test]
fn a_build_approved_before_the_limit_stops_as_its_plan_changed_and_reads_nothing() {
    let env = Env::new();
    let (folder, selection) = env.folder(&[DVD]);
    let plan = env.plan(&folder, selection);
    assert_eq!(target_of(&plan, DVD), ("Atlas (USA).chd".into(), true));
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.dvd_image_limit_seam(ATLAS_BYTES - 2048);
    let read = Arc::new(AtomicUsize::new(0));
    let r = read.clone();
    env.store.hook_faults(Some(Arc::new(move |fault| {
        if let stage_select_store::Fault::ChdSourceRead(..)
        | stage_select_store::Fault::ChdMaking(..) = fault
        {
            r.fetch_add(1, Ordering::SeqCst);
        }
    })));
    env.store.claim_job().unwrap().unwrap();
    let job = env.store.run_build_job(job.id, None).unwrap();
    env.store.hook_faults(None);
    assert_eq!(read.load(Ordering::SeqCst), 0, "{job:?}");
    assert_eq!(job.state, JobState::Failed, "{job:?}");
    assert!(
        job.error.as_deref().is_some_and(
            |e| e.contains("the plan changed since you approved it; nothing was written")
        ),
        "{job:?}"
    );
    assert!(!env.dir().join("Atlas (USA).chd").exists());
    let again = env.plan(&folder, selection);
    assert_eq!(target_of(&again, DVD), ("Atlas (USA).zip".into(), false));
    assert!(says_too_large(&again, DVD), "{:?}", again.content.notes);
}

/// Should a build reach a CHD of an image over the limit, as one the limit is lowered under while it runs, it fails
/// that item, saying why, before reading anything for it.
#[test]
fn a_build_fails_a_chd_of_an_image_over_the_limit_before_reading_anything_for_it() {
    use std::sync::{Mutex, mpsc};
    let env = Env::new();
    let (folder, selection) = env.folder(&[DVD, TOME[1]]);
    let plan = env.plan(&folder, selection);
    assert!(target_of(&plan, TOME[1]).1);
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.claim_job().unwrap().unwrap();
    let (reached, reached_rx) = mpsc::channel();
    let (go, go_rx) = mpsc::channel::<()>();
    let (reached, go_rx) = (Mutex::new(reached), Mutex::new(go_rx));
    let read = Arc::new(AtomicUsize::new(0));
    let r = read.clone();
    let copied = std::sync::atomic::AtomicBool::new(false);
    // Atlas's CHD is made first; as it is copied in, the limit is lowered under Tome's second image.
    env.store
        .hook_faults(Some(Arc::new(move |fault| match fault {
            stage_select_store::Fault::ChdSourceRead(..) => {
                r.fetch_add(1, Ordering::SeqCst);
            }
            stage_select_store::Fault::ChdCopied(..) if !copied.swap(true, Ordering::SeqCst) => {
                reached.lock().unwrap().send(()).unwrap();
                go_rx.lock().unwrap().recv().unwrap();
            }
            _ => {}
        })));
    let ended = std::thread::scope(|scope| {
        let running = scope.spawn(|| env.store.run_build_job(job.id, None));
        reached_rx
            .recv_timeout(Duration::from_secs(120))
            .expect("Atlas's CHD was copied");
        env.store.dvd_image_limit_seam(TOME_BYTES[1] - 2048);
        go.send(()).unwrap();
        running.join().unwrap().unwrap()
    });
    env.store.hook_faults(None);
    assert_eq!(
        read.load(Ordering::SeqCst),
        1,
        "Atlas's image alone was read"
    );
    let items = env.items(&ended);
    let tome = items.iter().find(|i| i.game == TOME[1]).unwrap();
    assert!(
        tome.state == ItemState::Failed
            && tome
                .error
                .as_deref()
                .is_some_and(|e| e.contains("the largest a build makes a CHD of")),
        "{tome:?}"
    );
    assert!(env.dir().join("Atlas (USA).chd").is_file());
    assert!(env.chd_scratch().is_empty(), "{:?}", env.chd_scratch());
}

/// Builds Orbit into a new folder, and the CHD of `game` into another, copied into the first as Atlas's CHD, as you
/// would lay out a CHD you made yourself; then lowers the limit below Atlas's image. Returns the folder and a selection
/// of Atlas and Orbit.
fn laid_out_yourself_over_the_limit(env: &Env, game: &str) -> (LibraryFolder, i64) {
    let (folder, selection) = env.folder(&[CD]);
    assert_eq!(
        env.build(&env.plan(&folder, selection)).state,
        JobState::Succeeded
    );
    let other = second_folder(env);
    assert_eq!(
        env.build(&env.plan(&other, env.select(&[game]))).state,
        JobState::Succeeded
    );
    let chds = env.tmp.path().join("roots/play/chds");
    std::fs::copy(
        chds.join(format!("{game}.chd")),
        env.dir().join("Atlas (USA).chd"),
    )
    .unwrap();
    env.store.dvd_image_limit_seam(ATLAS_BYTES - 2048);
    (folder, env.select(&[DVD, CD]))
}

/// Whether `plan` leaves Atlas's CHD, which no build made, where it is, writing no TorrentZip beside it, and says to
/// adopt it or set it aside.
fn leaves_atlas_for_you(plan: &Plan) {
    let item = plan.content.items.iter().find(|i| i.game == DVD).unwrap();
    assert!(
        item.kind == ItemKind::Conflict
            && item.chd
            && item.target == "Atlas (USA).chd"
            && item
                .reason
                .as_deref()
                .is_some_and(|r| r.contains("adopt it in a cleanup")),
        "{item:?}"
    );
    assert!(
        item.keepable
            && item.reason.as_deref().is_some_and(
                |r| r.contains("or set it aside, and the plan builds the image as TorrentZip")
            ),
        "{item:?}"
    );
    assert!(
        !plan
            .content
            .items
            .iter()
            .any(|i| i.target == "Atlas (USA).zip"),
        "{:?}",
        plan.content.items
    );
    assert!(!says_too_large(plan, DVD), "{:?}", plan.content.notes);
}

/// Runs a cleanup of `folder` doing `action` to Atlas's CHD; returns its job.
fn clean_up_atlas(
    env: &Env,
    folder: &LibraryFolder,
    action: stage_select_api::build::CleanupAction,
) -> stage_select_api::Job {
    let request = stage_select_api::build::PlanCleanup {
        entries: [("Atlas (USA).chd".to_owned(), action)]
            .into_iter()
            .collect(),
        ..Default::default()
    };
    let cleanup = env.store.plan_cleanup(folder.id, &request).unwrap();
    assert!(cleanup.approvable(), "{:?}", cleanup.content);
    env.build(&cleanup)
}

/// A CHD of an image over the limit that you laid out yourself, with the image in the source set, stays: a plan leaves
/// it and writes no TorrentZip; a check offers it as the selected game's; a cleanup adopts it once its extraction gives
/// back the DAT's image; and plans after keep it as built.
#[test]
fn a_chd_you_laid_out_of_an_image_over_the_limit_stays_and_is_adopted_once_it_matches() {
    let env = Env::new();
    let (folder, selection) = laid_out_yourself_over_the_limit(&env, DVD);
    let plan = env.plan(&folder, selection);
    leaves_atlas_for_you(&plan);
    assert_eq!(env.build(&plan).state, JobState::Succeeded);
    assert!(!env.dir().join("Atlas (USA).zip").exists());
    let check = env.check(&folder);
    let drift = check.drift.iter().find(|d| d.name == "Atlas (USA).chd");
    assert!(
        drift.is_some_and(|d| d.kind == stage_select_api::build::DriftKind::Selected),
        "{:?}",
        check.drift
    );
    leaves_atlas_for_you(&env.plan(&folder, selection));

    let job = clean_up_atlas(&env, &folder, stage_select_api::build::CleanupAction::Adopt);
    assert_eq!(job.state, JobState::Succeeded, "{:?}", env.items(&job));
    for _ in 0..2 {
        let plan = env.plan(&folder, selection);
        keeps_atlas(&plan);
        assert!(all_unchanged(&plan), "{:#?}", plan.content.items);
    }
    let check = env.check(&folder);
    assert!(check.drift.is_empty(), "{:?}", check.drift);
    assert_eq!(
        outcome(&check, "Atlas (USA).chd"),
        (FileOutcome::Unchanged, false)
    );
    assert!(!env.dir().join("Atlas (USA).zip").exists());
}

/// One that doesn't give back the DAT's image isn't adopted, and stays as it is; once you set it aside, the plan builds
/// Atlas as TorrentZip, saying why.
#[test]
fn a_chd_you_laid_out_of_an_image_over_the_limit_that_doesnt_match_is_replaced_by_torrentzip() {
    let env = Env::new();
    let (folder, selection) = laid_out_yourself_over_the_limit(&env, CD);
    let plan = env.plan(&folder, selection);
    leaves_atlas_for_you(&plan);
    assert_eq!(env.build(&plan).state, JobState::Succeeded);

    let job = clean_up_atlas(&env, &folder, stage_select_api::build::CleanupAction::Adopt);
    let items = env.items(&job);
    assert!(
        items.iter().any(|i| i.state == ItemState::Failed),
        "{job:?} {items:#?}"
    );
    assert!(env.dir().join("Atlas (USA).chd").is_file());
    leaves_atlas_for_you(&env.plan(&folder, selection));

    let job = clean_up_atlas(
        &env,
        &folder,
        stage_select_api::build::CleanupAction::KeepAside,
    );
    assert_eq!(job.state, JobState::Succeeded, "{:?}", env.items(&job));
    assert!(!env.dir().join("Atlas (USA).chd").exists());
    let plan = env.plan(&folder, selection);
    assert_eq!(target_of(&plan, DVD), ("Atlas (USA).zip".into(), false));
    assert!(says_too_large(&plan, DVD), "{:?}", plan.content.notes);
    assert_eq!(env.build(&plan).state, JobState::Succeeded);
    assert!(env.dir().join("Atlas (USA).zip").is_file());
    let check = env.check(&folder);
    assert!(check.drift.is_empty(), "{:?}", check.drift);
    assert!(all_unchanged(&env.plan(&folder, selection)));
}

/// Plans `folder` for `selection`, choosing to set aside the CHD at Atlas's name.
fn setting_atlas_aside(env: &Env, folder: &LibraryFolder, selection: i64) -> Plan {
    setting_atlas_aside_adopting(env, folder, selection, vec![])
}

/// Plans `folder` for `selection`, choosing to set aside the CHD at Atlas's name and to adopt `adopt`.
fn setting_atlas_aside_adopting(
    env: &Env,
    folder: &LibraryFolder,
    selection: i64,
    adopt: Vec<String>,
) -> Plan {
    let choices = stage_select_api::build::PlanChoices {
        resolved_only: false,
        adopt,
        keep_aside: vec!["Atlas (USA).chd".into()],
        remove_all: false,
        remove: vec![],
        delete_folder: false,
    };
    env.store
        .plan_build_with(
            folder.id,
            &stage_select_api::build::PlanBuild { selection, choices },
        )
        .unwrap()
}

/// Asserts that choosing in a plan to set aside Atlas's CHD, which no build made, does as the plan offers: the plan
/// lays Atlas out TorrentZip, saying why, its TorrentZip carrying the CHD to set aside; the build writes it and sets the
/// CHD aside, never deleting it; and the folder checks clean after.
fn sets_atlas_aside(env: &Env, folder: &LibraryFolder, selection: i64) {
    let plan = setting_atlas_aside(env, folder, selection);
    assert_eq!(target_of(&plan, DVD), ("Atlas (USA).zip".into(), false));
    assert!(says_too_large(&plan, DVD), "{:?}", plan.content.notes);
    let zip = (plan.content.items.iter())
        .find(|i| i.target == "Atlas (USA).zip")
        .unwrap();
    assert!(
        zip.converts
            .iter()
            .any(|k| k.name == "Atlas (USA).chd" && k.reason == KeepReason::Conflict),
        "{zip:?}"
    );
    let job = env.build(&plan);
    assert_eq!(job.state, JobState::Succeeded, "{:?}", env.items(&job));
    assert!(!env.dir().join("Atlas (USA).chd").exists());
    assert!(env.dir().join("Atlas (USA).zip").is_file());
    let kept = env.store.kept_files(folder.id).unwrap();
    assert!(
        kept.iter()
            .any(|k| k.name == "Atlas (USA).chd" && k.reason == KeepReason::Conflict),
        "{kept:?}"
    );
    let check = env.check(folder);
    assert!(check.drift.is_empty(), "{:?}", check.drift);
    assert!(all_unchanged(&env.plan(folder, selection)));
}

/// The plan offers to set aside a CHD you laid out of an image over the limit, and setting it aside there builds Atlas
/// as TorrentZip in its place.
#[test]
fn a_chd_you_laid_out_of_an_image_over_the_limit_set_aside_in_a_plan_is_replaced_by_torrentzip() {
    let env = Env::new();
    let (folder, selection) = laid_out_yourself_over_the_limit(&env, CD);
    leaves_atlas_for_you(&env.plan(&folder, selection));
    sets_atlas_aside(&env, &folder, selection);
}

/// One you acknowledged as drift before Atlas was selected, which a check no longer shows you, is still left by the
/// plan for you to set aside there, and setting it aside builds Atlas as TorrentZip; it is set aside, not deleted, even
/// with the originals of conversions deleted.
#[test]
fn a_chd_you_acknowledged_of_an_image_over_the_limit_is_set_aside_by_a_plan_choosing_to() {
    let env = Env::new();
    let (folder, selection) = laid_out_yourself_over_the_limit(&env, CD);
    let job = clean_up_atlas(
        &env,
        &folder,
        stage_select_api::build::CleanupAction::Acknowledge,
    );
    assert_eq!(job.state, JobState::Succeeded, "{:?}", env.items(&job));
    env.set_format(Some(StorageFormat::Chd), true);
    leaves_atlas_for_you(&env.plan(&folder, selection));
    sets_atlas_aside(&env, &folder, selection);
}

/// Asserts that Atlas's CHD, which you chose to set aside and the build didn't, shows in a check of `folder` once more,
/// and that a cleanup sets it aside, after which the folder checks clean and a plan changes nothing.
fn left_for_a_cleanup(env: &Env, folder: &LibraryFolder, selection: i64) {
    assert!(env.dir().join("Atlas (USA).chd").is_file());
    let check = env.check(folder);
    assert!(
        check.drift.iter().any(|d| d.name == "Atlas (USA).chd"),
        "{:?}",
        check.drift
    );
    let job = clean_up_atlas(
        env,
        folder,
        stage_select_api::build::CleanupAction::KeepAside,
    );
    assert_eq!(job.state, JobState::Succeeded, "{:?}", env.items(&job));
    assert!(!env.dir().join("Atlas (USA).chd").exists());
    let check = env.check(folder);
    assert!(check.drift.is_empty(), "{:?}", check.drift);
    assert!(all_unchanged(&env.plan(folder, selection)));
}

/// Lays out the CHD at Atlas's name as [`laid_out_yourself_over_the_limit`] does, from Orbit's, and acknowledges it
/// while Atlas isn't selected; returns the folder and a selection of Atlas and Orbit.
fn acknowledged_over_the_limit(env: &Env) -> (LibraryFolder, i64) {
    let (folder, selection) = laid_out_yourself_over_the_limit(env, CD);
    let job = clean_up_atlas(
        env,
        &folder,
        stage_select_api::build::CleanupAction::Acknowledge,
    );
    assert_eq!(job.state, JobState::Succeeded, "{:?}", env.items(&job));
    (folder, selection)
}

/// A build that stops once Atlas's TorrentZip is in place, before it sets aside the CHD you acknowledged and chose to
/// set aside, leaves that CHD for a check to show and a cleanup to set aside.
#[test]
fn a_build_stopped_before_it_sets_aside_a_chd_you_acknowledged_leaves_it_for_a_cleanup() {
    let env = Env::new();
    let (folder, selection) = acknowledged_over_the_limit(&env);
    let plan = setting_atlas_aside(&env, &folder, selection);
    assert_eq!(target_of(&plan, DVD), ("Atlas (USA).zip".into(), false));
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.claim_job().unwrap().unwrap();
    env.store.hook_faults(Some(Arc::new(|fault| {
        if let stage_select_store::Fault::AfterPublish(_) = fault {
            panic!("killed at {fault:?}");
        }
    })));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.run_build_job(job.id, None)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err(), "{ran:?}");

    // Reopening the store sets the limit back to 9 GiB.
    let env = env.restart();
    env.store.dvd_image_limit_seam(ATLAS_BYTES - 2048);
    let built = env.store.built_files(folder.id).unwrap();
    assert!(
        built.iter().any(|b| b.target == "Atlas (USA).zip"),
        "{built:?}"
    );
    left_for_a_cleanup(&env, &folder, selection);
}

/// Choosing to set aside the CHD you acknowledged, and to adopt the TorrentZip of Atlas you laid out beside it, adopts
/// the TorrentZip and says the CHD stays; a check then shows the CHD, for a cleanup to set aside.
#[test]
fn a_chd_you_chose_to_set_aside_as_you_adopt_atlass_torrentzip_is_left_for_a_cleanup() {
    let env = Env::new();
    let (folder, selection) = acknowledged_over_the_limit(&env);
    let zips = env
        .store
        .add_library_folder(&AddLibraryFolder {
            root: "play".into(),
            path: Some("zips".into()),
            template: None,
            source_set: SET.into(),
            profile: PROFILE.into(),
        })
        .unwrap();
    let plan = env.plan(&zips, env.select(&[DVD]));
    assert_eq!(target_of(&plan, DVD), ("Atlas (USA).zip".into(), false));
    assert_eq!(env.build(&plan).state, JobState::Succeeded);
    std::fs::copy(
        env.tmp.path().join("roots/play/zips/Atlas (USA).zip"),
        env.dir().join("Atlas (USA).zip"),
    )
    .unwrap();

    let plan =
        setting_atlas_aside_adopting(&env, &folder, selection, vec!["Atlas (USA).zip".into()]);
    let zip = (plan.content.items.iter())
        .find(|i| i.target == "Atlas (USA).zip")
        .unwrap();
    assert!(
        zip.kind == ItemKind::Adopt && zip.converts.is_empty(),
        "{zip:?}"
    );
    assert!(
        plan.content.notes.iter().any(|n| n
            .starts_with("Atlas (USA).chd stays where it is, though you chose to set it aside")),
        "{:?}",
        plan.content.notes
    );
    let job = env.build(&plan);
    assert_eq!(job.state, JobState::Succeeded, "{:?}", env.items(&job));
    left_for_a_cleanup(&env, &folder, selection);
}
