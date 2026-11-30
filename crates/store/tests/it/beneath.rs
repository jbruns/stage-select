//! Resolving a Source Set's or a Library Folder's path beneath its Root: which paths are refused, with what words,
//! and that no part of one below its Root may be a symlink.

use std::path::{Path, PathBuf};

use stage_select_api::build::AddLibraryFolder;
use stage_select_api::roots::RootSpec;
use stage_select_api::selection::SelectionProfile;
use stage_select_store::{Error, Store, Workers};

use crate::common::*;

const DAT: &str = "No-Intro/Test - System";
const SET: &str = "Test - System";

/// A store with a DAT, a Profile, a read-only Root `sets` holding the folder [`SET`], a writable Root `play`, and a
/// folder `outside` in neither.
struct Env {
    tmp: tempfile::TempDir,
    store: Store,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("roots/sets").join(SET)).unwrap();
        std::fs::create_dir_all(tmp.path().join("outside")).unwrap();
        std::fs::create_dir_all(tmp.path().join("in")).unwrap();
        let store = Store::open(&tmp.path().join("store")).unwrap();
        crate::register(
            &store,
            &[
                RootSpec::new("sets", tmp.path().join("roots/sets")),
                RootSpec::new("play", tmp.path().join("roots/play")).library(),
            ],
        );
        let dat = write_dat_version(
            &tmp.path().join("in"),
            "Test - System (1).dat",
            "20260101-000000",
            &[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])],
        );
        store.import_dat(&dat, None).unwrap();
        let workers = Workers {
            readers: 1,
            hashers: 1,
        };
        store
            .save_profile(
                "Mine",
                &SelectionProfile::default(),
                None,
                "Operator",
                &[],
                workers,
            )
            .unwrap();
        Env { tmp, store }
    }

    fn sets(&self) -> PathBuf {
        self.tmp.path().join("roots/sets")
    }

    fn play(&self) -> PathBuf {
        self.tmp.path().join("roots/play")
    }

    fn outside(&self) -> PathBuf {
        self.tmp.path().join("outside")
    }

    fn add_set(&self, rel: &str) -> Result<String, String> {
        self.store
            .add_source_set("sets", rel, DAT)
            .map(|set| set.path)
            .map_err(refusal)
    }

    fn add_folder(&self, rel: &str) -> Result<String, String> {
        self.store
            .add_library_folder(&AddLibraryFolder {
                root: "play".into(),
                path: Some(rel.into()),
                template: None,
                source_set: SET.into(),
                profile: "Mine".into(),
            })
            .map(|folder| folder.path)
            .map_err(refusal)
    }
}

fn refusal(e: Error) -> String {
    match e {
        Error::Refused(why) => why,
        e => panic!("not a refusal: {e:?}"),
    }
}

/// The refusal, the same for every kind of path, of `rel` in the Root `root`, whose part `link` is a symlink.
fn through_a_symlink(rel: &str, link: &str, root: &str) -> String {
    format!(
        "{rel}: {link} in root {root} is a symlink, and no part of a path inside a root may be a symlink"
    )
}

/// The refusal for a component of a Library Folder's path that can't be opened as a folder without following a
/// symlink: the error opening `path` as the store opens each component.
fn not_a_plain_folder(path: &Path) -> String {
    use rustix::fs::{CWD, Mode, OFlags, openat};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let e = std::io::Error::from(openat(CWD, path, flags, Mode::empty()).unwrap_err());
    format!(
        "{}: {e} (no part of a library folder's path inside its root may be a symlink)",
        path.display()
    )
}

#[test]
fn a_source_set_path_is_refused_unless_it_names_a_folder_that_resolves_inside_its_root() {
    let env = Env::new();
    std::os::unix::fs::symlink(env.outside(), env.sets().join("escape")).unwrap();
    std::fs::write(env.sets().join("file"), b"").unwrap();

    for (rel, why) in [
        ("..", "..: a source set's path must not contain `..`"),
        (
            "Test - System/../../outside",
            "Test - System/../../outside: a source set's path must not contain `..`",
        ),
        (
            "/abs",
            "/abs: a source set's path must be relative to its root",
        ),
        (
            "C:folder",
            "C:folder: a source set's path must be relative to its root",
        ),
        (
            "./C:/folder",
            "./C:/folder: a source set's path must be relative to its root",
        ),
        (
            r"Test - System\..\..\outside",
            r"Test - System\..\..\outside: a source set's path must separate folders with /, not \",
        ),
        (
            "",
            ": a source set's path must name a folder inside its root",
        ),
        (
            ".",
            ".: a source set's path must name a folder inside its root",
        ),
        (
            "./",
            "./: a source set's path must name a folder inside its root",
        ),
    ] {
        assert_eq!(env.add_set(rel), Err(why.to_owned()), "{rel:?}");
    }
    for rel in ["escape", "escape/"] {
        assert_eq!(
            env.add_set(rel),
            Err(through_a_symlink("escape", "escape", "sets")),
            "{rel:?}"
        );
    }
    assert_eq!(
        env.add_set("absent"),
        Err(format!(
            "there is no folder at {}; check the path, or have Stage Select create it to start an empty source \
             set absent there",
            env.sets().canonicalize().unwrap().join("absent").display()
        ))
    );
    assert_eq!(
        env.add_set("file"),
        Err(format!(
            "{}: not a directory",
            env.sets().join("file").display()
        ))
    );
    assert_eq!(
        env.store
            .add_source_set("nope", SET, DAT)
            .map_err(refusal)
            .unwrap_err(),
        "no root named nope is registered"
    );
    assert!(env.store.source_sets().unwrap().is_empty());
}

#[test]
fn a_source_set_path_is_normalized() {
    let env = Env::new();

    assert_eq!(env.add_set("./Test - System/"), Ok(SET.to_owned()));
}

#[test]
fn a_source_set_path_through_a_symlink_is_refused_even_where_it_leads_inside_its_root() {
    let env = Env::new();
    std::fs::create_dir_all(env.sets().join("real/inner")).unwrap();
    std::os::unix::fs::symlink(env.sets().join("real"), env.sets().join("alias")).unwrap();
    std::os::unix::fs::symlink(env.sets().join("real/inner"), env.sets().join("real/link"))
        .unwrap();

    for (rel, link) in [
        ("alias", "alias"),
        ("alias//inner/.", "alias"),
        ("real/link", "real/link"),
    ] {
        let normalized = rel.replace("//", "/").trim_end_matches("/.").to_owned();
        assert_eq!(
            env.add_set(rel),
            Err(through_a_symlink(&normalized, link, "sets")),
            "{rel}"
        );
    }
    // Nor is a folder created through one.
    let refused = env
        .store
        .register_source_set("sets", "alias/new", DAT, None, Some(true), true, "Operator")
        .map_err(refusal);
    assert_eq!(
        refused,
        Err(through_a_symlink("alias/new", "alias", "sets"))
    );
    assert!(!env.sets().join("real/new").exists());
    assert!(env.store.source_sets().unwrap().is_empty());
}

#[test]
fn a_source_set_registered_before_its_folder_became_a_symlink_is_refused_an_audit_naming_the_symlink()
 {
    let env = Env::new();
    std::fs::create_dir_all(env.sets().join("real")).unwrap();
    env.add_set(SET).unwrap();
    std::fs::remove_dir(env.sets().join(SET)).unwrap();
    std::os::unix::fs::symlink(env.sets().join("real"), env.sets().join(SET)).unwrap();

    let refused = env
        .store
        .audit_source_set(SET, None, stage_select_api::AuditEvidence::Full)
        .map(|_| ())
        .map_err(refusal);
    assert_eq!(refused, Err(through_a_symlink(SET, SET, "sets")));
}

#[test]
fn a_source_sets_summary_reports_its_folder_once_it_is_a_symlink_or_gone() {
    let env = Env::new();
    std::fs::create_dir_all(env.sets().join("real")).unwrap();
    env.add_set(SET).unwrap();
    let problem = |env: &Env| {
        let one = env.store.source_set_summary(SET).unwrap().folder_problem;
        let all = env.store.source_set_summaries().unwrap();
        assert_eq!(all[0].folder_problem, one);
        one
    };
    assert_eq!(problem(&env), None);

    std::fs::remove_dir(env.sets().join(SET)).unwrap();
    let gone = problem(&env).expect("a folder that is gone is reported");
    assert!(gone.contains(SET), "{gone}");

    std::os::unix::fs::symlink(env.sets().join("real"), env.sets().join(SET)).unwrap();
    assert_eq!(problem(&env), Some(through_a_symlink(SET, SET, "sets")));
}

#[test]
fn a_source_set_in_a_root_whose_folder_is_gone_is_refused_naming_the_root() {
    let env = Env::new();
    std::fs::remove_dir_all(env.sets()).unwrap();

    assert_eq!(
        env.add_set(SET),
        Err(format!(
            "root sets ({}): {}",
            env.sets().display(),
            env.sets().canonicalize().unwrap_err()
        ))
    );
}

#[test]
fn a_library_folder_path_is_refused_unless_it_is_a_plain_path_inside_its_root() {
    let env = Env::new();
    env.add_set(SET).unwrap();

    for (rel, why) in [
        ("..", "..: a library folder's path must not contain `..`"),
        (
            "a/../../outside",
            "a/../../outside: a library folder's path must not contain `..`",
        ),
        (
            "/abs",
            "/abs: a library folder's path must be relative to its root",
        ),
        (
            "C:folder",
            "C:folder: a library folder's path must be relative to its root",
        ),
        (
            r"a\..\..\outside",
            r"a\..\..\outside: a library folder's path must separate folders with /, not \",
        ),
        (
            "",
            ": a library folder's path must name a folder inside its root",
        ),
        (
            ".",
            ".: a library folder's path must name a folder inside its root",
        ),
        (
            "./",
            "./: a library folder's path must name a folder inside its root",
        ),
    ] {
        assert_eq!(env.add_folder(rel), Err(why.to_owned()), "{rel:?}");
    }
    let refused = env.store.add_library_folder(&AddLibraryFolder {
        root: "nope".into(),
        path: Some("a".into()),
        template: None,
        source_set: SET.into(),
        profile: "Mine".into(),
    });
    assert_eq!(
        refused.map_err(refusal).unwrap_err(),
        "no root named nope is registered"
    );
    assert!(env.store.library_folders().unwrap().is_empty());
}

#[test]
fn a_library_folder_path_that_does_not_exist_yet_is_normalized_and_created() {
    let env = Env::new();
    env.add_set(SET).unwrap();

    assert_eq!(env.add_folder("./new//deep/"), Ok("new/deep".to_owned()));

    assert!(env.play().join("new/deep").is_dir());
}

#[test]
fn a_library_folder_path_or_a_move_destination_through_a_symlink_is_refused_when_it_is_registered()
{
    let env = Env::new();
    env.add_set(SET).unwrap();
    std::fs::create_dir_all(env.play().join("real")).unwrap();
    std::fs::write(env.sets().join(SET).join("f"), b"").unwrap();
    std::os::unix::fs::symlink(env.play().join("real"), env.play().join("alias")).unwrap();
    std::os::unix::fs::symlink(env.outside(), env.play().join("escape")).unwrap();
    std::os::unix::fs::symlink(env.sets().join(SET), env.play().join("into-set")).unwrap();
    std::os::unix::fs::symlink(env.outside().join("gone"), env.play().join("dangling")).unwrap();

    // Wherever it leads: inside the Root, out of it, into a Source Set, past a file, or nowhere.
    let paths = [
        "alias",
        "alias/new",
        "escape",
        "escape/new",
        "into-set",
        "into-set/new",
        "into-set/f",
        "into-set/f/new",
        "dangling",
    ];
    for rel in paths {
        let link = rel.split('/').next().unwrap();
        assert_eq!(
            env.add_folder(rel),
            Err(through_a_symlink(rel, link, "play")),
            "{rel}"
        );
    }
    assert!(env.store.library_folders().unwrap().is_empty());

    assert_eq!(env.add_folder("a"), Ok("a".to_owned()));
    let id = env.store.library_folders().unwrap()[0].id;
    for rel in paths {
        let link = rel.split('/').next().unwrap();
        let refused = env
            .store
            .plan_library_folder_move(
                id,
                &stage_select_api::lifecycle::PlanFolderMove { path: rel.into() },
            )
            .map(|_| ())
            .map_err(refusal);
        assert_eq!(refused, Err(through_a_symlink(rel, link, "play")), "{rel}");
    }
    assert_eq!(std::fs::read_dir(env.outside()).unwrap().count(), 0);
    assert_eq!(
        std::fs::read_dir(env.play().join("real")).unwrap().count(),
        0
    );
}

#[test]
fn a_library_folder_that_became_a_symlink_is_reported_by_its_check_naming_the_symlink() {
    let env = Env::new();
    env.add_set(SET).unwrap();
    env.add_folder("a").unwrap();
    std::fs::create_dir_all(env.play().join("real")).unwrap();
    std::fs::remove_dir_all(env.play().join("a")).unwrap();
    std::os::unix::fs::symlink(env.play().join("real"), env.play().join("a")).unwrap();
    let id = env.store.library_folders().unwrap()[0].id;

    let job = env.store.enqueue_check(id, "Operator").unwrap();
    env.store.claim_job().unwrap().unwrap();
    let job = env.store.run_check_job(job.id, None).unwrap();

    assert_eq!(job.state, stage_select_api::JobState::Succeeded, "{job:?}");
    let why = Some(through_a_symlink("a", "a", "play"));
    let check = env.store.latest_check(id).unwrap().unwrap();
    assert_eq!(check.summary.folder_problem, why);
    assert!(check.files.is_empty() && check.drift.is_empty());
    let listed = env.store.library_folders().unwrap()[0]
        .check
        .clone()
        .unwrap();
    assert_eq!(listed.folder_problem, why);
    let unusable = stage_select_api::build::LibraryFolderStatus::FolderUnusable;
    assert_eq!(env.store.library_folders().unwrap()[0].status(), unusable);
    let bound = env.store.source_set_summary(SET).unwrap().library_folders;
    assert_eq!(bound[0].status, unusable, "{bound:?}");
    assert_eq!(
        std::fs::read_dir(env.play().join("real")).unwrap().count(),
        0
    );
}

#[test]
fn a_library_folder_path_through_a_file_is_refused_when_its_folders_are_opened() {
    let env = Env::new();
    env.add_set(SET).unwrap();
    std::fs::write(env.play().join("file"), b"").unwrap();

    for rel in ["file", "file/new"] {
        assert_eq!(
            env.add_folder(rel),
            Err(not_a_plain_folder(&env.play().join("file"))),
            "{rel}"
        );
    }
    assert!(env.store.library_folders().unwrap().is_empty());
}

#[test]
fn a_library_folder_in_a_root_whose_folder_is_gone_is_refused_naming_the_root() {
    let env = Env::new();
    env.add_set(SET).unwrap();
    std::fs::remove_dir_all(env.play()).unwrap();

    assert_eq!(
        env.add_folder("new"),
        Err(format!(
            "root play ({}): {}",
            env.play().display(),
            env.play().canonicalize().unwrap_err()
        ))
    );
}

#[test]
fn the_first_failing_check_of_a_source_set_path_is_the_one_reported() {
    let env = Env::new();
    std::fs::write(env.outside().join("file"), b"").unwrap();
    std::os::unix::fs::symlink(env.outside().join("file"), env.sets().join("escape-file")).unwrap();
    std::os::unix::fs::symlink(env.outside().join("gone"), env.sets().join("dangling")).unwrap();

    // Being a symlink before not being a folder, or not leading anywhere.
    assert_eq!(
        env.add_set("escape-file"),
        Err(through_a_symlink("escape-file", "escape-file", "sets"))
    );
    assert_eq!(
        env.add_set("dangling"),
        Err(through_a_symlink("dangling", "dangling", "sets"))
    );
    // The path itself before its Root's folder.
    std::fs::remove_dir_all(env.sets()).unwrap();
    assert_eq!(
        env.add_set("../x"),
        Err("../x: a source set's path must not contain `..`".to_owned())
    );
    // The Root before the path.
    crate::reregister(&env.store, RootSpec::new("sets", env.sets()).library());
    assert_eq!(
        env.add_set("../x"),
        Err(
            "root sets is a library root, and a source set goes only in a sources root; register it in a sources \
             root, or register this folder as a root of kind sources"
                .to_owned()
        )
    );
}

#[test]
fn the_first_failing_check_of_a_library_folder_path_is_the_one_reported() {
    let env = Env::new();
    env.add_set(SET).unwrap();
    assert_eq!(env.add_folder("a"), Ok("a".to_owned()));
    let id = env.store.library_folders().unwrap()[0].id;

    // A path already registered, before overlapping the folder registered there.
    assert_eq!(
        env.add_folder("./a/"),
        Err(format!("library folder {id} already uses a in root play"))
    );
    // The path before the Source Set it is bound to.
    let refused = env.store.add_library_folder(&AddLibraryFolder {
        root: "play".into(),
        path: Some("../x".into()),
        template: None,
        source_set: "nope".into(),
        profile: "Mine".into(),
    });
    assert_eq!(
        refused.map_err(refusal),
        Err("../x: a library folder's path must not contain `..`".to_owned())
    );
    // The Root before the path.
    let refused = env.store.add_library_folder(&AddLibraryFolder {
        root: "sets".into(),
        path: Some("../x".into()),
        template: None,
        source_set: SET.into(),
        profile: "Mine".into(),
    });
    assert_eq!(
        refused.map_err(refusal),
        Err(
            "root sets is a sources root, and a play library folder goes only in a library root; register it in a \
             library root, or register this folder as a root of kind library"
                .to_owned()
        )
    );
    // The path before its Root's folder.
    std::fs::remove_dir_all(env.play()).unwrap();
    assert_eq!(
        env.add_folder("../x"),
        Err("../x: a library folder's path must not contain `..`".to_owned())
    );
}
