use stage_select_api::roots::RootSpec;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::common::*;
use stage_select_api::paths::PathTemplate;
use stage_select_api::settings::{
    DEFAULT_SELECTIONS_KEPT, PathTemplates, Retention, SettingsUpdate,
};
use stage_select_api::{DatFormat, DatRevisionRecord};
use stage_select_engine::{AuditEvidence, EvidenceLevel, Finding, GameStatus, Reuse};
use stage_select_store::{Error, ImportOutcome, Store};

const SET: &str = "No-Intro/Test - System";

/// A store, a Root called `sets` holding one Source Set folder, and a folder of DAT files to import.
struct Env {
    tmp: tempfile::TempDir,
    store: Store,
}

impl Env {
    fn new(keep: usize) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("roots/sets");
        std::fs::create_dir_all(root.join(SET)).unwrap();
        std::fs::create_dir_all(tmp.path().join("in")).unwrap();
        let store = Store::open(&tmp.path().join("store")).unwrap();
        crate::register(&store, &[RootSpec::new("sets", root)]);
        store
            .update_settings(
                &SettingsUpdate {
                    retention: Some(Retention {
                        audits_keep: keep,
                        selections_keep: DEFAULT_SELECTIONS_KEPT,
                    }),
                    ..SettingsUpdate::default()
                },
                "Operator",
            )
            .unwrap();
        Env { tmp, store }
    }

    /// Closes the store and opens it again, as a restarted process would. The temp dir is returned so that it
    /// outlives the store.
    fn reopen(self) -> (tempfile::TempDir, Store) {
        let Env { tmp, store, .. } = self;
        let dir = store.dir().to_path_buf();
        drop(store);
        (tmp, Store::open(&dir).unwrap())
    }

    fn root(&self) -> PathBuf {
        self.tmp.path().join("roots/sets")
    }

    fn set_dir(&self) -> PathBuf {
        self.root().join(SET)
    }

    /// Revision 1 lists Pong and Combat; revision 2 adds Breakout.
    fn dat(&self, revision: u32) -> PathBuf {
        let mut games = vec![
            ("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")]),
            ("Combat (USA)", vec![rom("Combat (USA).a26", b"combat")]),
        ];
        if revision >= 2 {
            games.push(("Breakout (USA)", vec![rom("Breakout (USA).a26", b"break")]));
        }
        write_dat_version(
            &self.tmp.path().join("in"),
            &format!("Test - System ({revision}).dat"),
            &format!("2026010{revision}-000000"),
            &games,
        )
    }

    fn import(&self, revision: u32) -> (String, ImportOutcome) {
        let (rev, outcome) = self.store.import_dat(&self.dat(revision), None).unwrap();
        (rev.sha256, outcome)
    }

    fn add_set(&self) {
        self.store
            .add_source_set("sets", SET, "No-Intro/Test - System")
            .unwrap();
    }

    fn add_dat_and_set(&self) {
        self.import(1);
        self.add_set();
    }

    fn audit(&self, revision: Option<&str>) -> stage_select_store::StoredAudit {
        self.audit_with(revision, AuditEvidence::Incremental)
    }

    fn audit_with(
        &self,
        revision: Option<&str>,
        evidence: AuditEvidence,
    ) -> stage_select_store::StoredAudit {
        self.store
            .audit_source_set("Test - System", revision, evidence)
            .unwrap()
    }

    fn blob_present(&self, sha256: &str) -> bool {
        let row = self
            .store
            .dat_revisions()
            .unwrap()
            .into_iter()
            .find(|r| r.sha256 == sha256)
            .unwrap();
        assert_eq!(row.blob_present, self.store.blob_path(sha256).is_file());
        row.blob_present
    }
}

#[test]
fn importing_the_same_bytes_again_returns_the_existing_dat_revision() {
    let env = Env::new(20);
    let path = env.dat(1);
    let (first, outcome) = env
        .store
        .import_dat(&path, Some("https://<domain>/dat"))
        .unwrap();
    assert_eq!(outcome, ImportOutcome::Added);
    assert_eq!(first.name, "Test - System");
    assert_eq!(first.version, "20260101-000000");
    assert_eq!(first.file, "Test - System (1).dat");
    assert_eq!(first.source_url.as_deref(), Some("https://<domain>/dat"));

    let (again, outcome) = env.store.import_dat(&path, None).unwrap();

    assert_eq!(outcome, ImportOutcome::AlreadyImported);
    assert_eq!(again, first);
    assert_eq!(env.store.dat_revisions().unwrap().len(), 1);
    assert_eq!(
        std::fs::read(env.store.blob_path(&first.sha256)).unwrap(),
        std::fs::read(&path).unwrap()
    );
}

#[test]
fn a_dat_file_opened_before_retention_drops_it_reads_whole_and_one_gone_first_is_not_kept() {
    use std::io::Read;

    let env = Env::new(20);
    let (old, _) = env.import(1);
    env.import(2);
    let (_, file) = env.store.open_dat_file(&old).unwrap();
    assert!(file.is_none(), "a dropped file is not kept");

    let (restored, _) = env.import(1);
    let expected = std::fs::read(env.store.blob_path(&restored)).unwrap();
    let (_, file) = env.store.open_dat_file(&restored).unwrap();
    let mut file = file.expect("a restored file is kept");
    std::fs::remove_file(env.store.blob_path(&restored)).unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    assert_eq!(
        bytes, expected,
        "the open file reads whole after it is removed"
    );
    let (record, file) = env.store.open_dat_file(&restored).unwrap();
    assert!(
        record.blob_present && file.is_none(),
        "removed under its row"
    );

    assert!(matches!(
        env.store.open_dat_file("../dats"),
        Err(Error::Refused(_))
    ));
    assert!(matches!(
        env.store.open_dat_file(&"0".repeat(64)),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn an_unheld_blob_is_dropped_and_importing_its_bytes_again_restores_it() {
    let env = Env::new(20);
    let (old, _) = env.import(1);
    let (new, _) = env.import(2);

    assert!(!env.blob_present(&old), "nothing holds the older revision");
    assert!(
        env.blob_present(&new),
        "the newest revision of a DAT is held"
    );
    assert_eq!(env.store.dat_revisions().unwrap().len(), 2, "the row stays");

    let (restored, outcome) = env.import(1);

    assert_eq!(outcome, ImportOutcome::Restored);
    assert_eq!(restored, old);
    assert!(env.blob_present(&old));
    assert_eq!(
        std::fs::read(env.store.blob_path(&old)).unwrap(),
        std::fs::read(env.dat(1)).unwrap()
    );
}

/// Whether the revision whose SHA-256 is `sha256` has an Ingest index.
fn indexed(store: &Store, sha256: &str) -> bool {
    let db = rusqlite::Connection::open(store.dir().join(stage_select_store::DATABASE)).unwrap();
    db.query_row(
        "SELECT EXISTS (SELECT 1 FROM ingest_indexes i JOIN dat_revisions r ON r.id = i.revision_id
                        WHERE r.sha256 = ?1)
         AND EXISTS (SELECT 1 FROM ingest_index_roms i JOIN dat_revisions r ON r.id = i.revision_id
                     WHERE r.sha256 = ?1)",
        [sha256],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn a_revisions_ingest_index_is_kept_while_its_file_is_and_comes_back_with_it() {
    let env = Env::new(20);
    let (old, _) = env.import(1);
    assert!(indexed(&env.store, &old), "indexed as it is imported");
    let (new, _) = env.import(2);

    assert!(!env.blob_present(&old));
    assert!(!indexed(&env.store, &old), "dropped with its file");
    assert!(indexed(&env.store, &new));

    env.import(1);

    assert!(
        indexed(&env.store, &old),
        "built again as its file is restored"
    );
}

/// A DAT piped in, as `dat import /dev/stdin` reads one, is read once and kept whole, though it can't be read again.
#[test]
fn a_dat_read_from_a_pipe_is_imported_and_kept_whole() {
    let env = Env::new(20);
    let dat = std::fs::read(env.dat(1)).unwrap();
    let pipe = env.tmp.path().join("pipe.dat");
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap();
    assert!(made.success());
    let writer = {
        let (pipe, dat) = (pipe.clone(), dat.clone());
        std::thread::spawn(move || std::fs::write(pipe, dat).unwrap())
    };

    let (revision, outcome) = env.store.import_dat(&pipe, None).unwrap();
    writer.join().unwrap();

    assert_eq!(outcome, ImportOutcome::Added);
    assert_eq!(
        std::fs::read(env.store.blob_path(&revision.sha256)).unwrap(),
        dat
    );
}

#[test]
fn a_blob_without_a_row_is_collected() {
    let env = Env::new(20);
    let (held, _) = env.import(1);
    let dats = env.store.dir().join("dats");
    let orphan = format!("{:064x}", 1);
    std::fs::write(dats.join(&orphan), b"no row").unwrap();
    std::fs::write(dats.join(format!(".{orphan}.tmp")), b"interrupted").unwrap();

    let removed = env.store.collect_garbage().unwrap();

    assert_eq!(removed, vec![format!(".{orphan}.tmp"), orphan.clone()]);
    assert!(env.store.blob_path(&held).is_file());

    std::fs::write(dats.join(&orphan), b"no row").unwrap();
    let (_tmp, store) = env.reopen();
    assert!(
        !dats.join(&orphan).exists(),
        "opening the store collects too"
    );
    assert!(store.blob_path(&held).is_file());
}

#[test]
fn a_source_set_path_that_escapes_its_root_is_refused() {
    let env = Env::new(20);
    env.import(1);
    let outside = env.tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, env.root().join("escape")).unwrap();
    std::os::unix::fs::symlink(env.set_dir(), env.root().join("alias")).unwrap();

    for rel in [
        "../outside",
        "No-Intro/../../outside",
        outside.to_str().unwrap(),
        "/No-Intro",
        "escape",
        "alias",
        "",
        r"C:\root\folder",
        "C:folder",
        r"\\server\share\folder",
        "//server/share/folder",
        r"No-Intro\..\..\outside",
    ] {
        let refused = env
            .store
            .add_source_set("sets", rel, "No-Intro/Test - System");
        assert!(
            matches!(refused, Err(Error::Refused(_))),
            "{rel:?}: {refused:?}"
        );
    }
    assert!(env.store.source_sets().unwrap().is_empty());
}

#[test]
fn a_source_set_is_named_by_its_folder_and_bound_to_its_dat() {
    let env = Env::new(20);
    env.import(1);

    env.add_set();

    let sets = env.store.source_sets().unwrap();
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].name, "Test - System");
    assert_eq!(sets[0].root, "sets");
    assert_eq!(sets[0].path, SET);
    assert_eq!(sets[0].dat, "No-Intro/Test - System");
    assert_eq!(sets[0].last_verified_against, None);
    let unknown_dat = env
        .store
        .add_source_set("sets", "No-Intro", "No-Intro/Other");
    assert!(matches!(unknown_dat, Err(Error::Refused(_))));
}

#[test]
fn the_source_set_template_proposes_a_path_that_registration_checks() {
    let env = Env::new(20);
    env.import(1);

    let proposed = env
        .store
        .propose_source_set_path("No-Intro/Test - System", None)
        .unwrap();
    assert_eq!(proposed, SET, "the default is {{provider}}/{{dat}}");
    let set = env
        .store
        .add_source_set("sets", &proposed, "No-Intro/Test - System")
        .unwrap();
    assert_eq!(
        (set.name.as_str(), set.path.as_str()),
        ("Test - System", SET)
    );

    let overridden = env
        .store
        .propose_source_set_path("No-Intro/Test - System", Some("Mine/{dat}"))
        .unwrap();
    assert_eq!(overridden, "Mine/Test - System");
    for (dat, template) in [
        ("No-Intro/Test - System", Some("{platform}")),
        ("No-Intro/Test - System", Some("../{dat}")),
        ("No-Intro/Test - System", Some("{system}")),
        ("No-Intro/Other", None),
    ] {
        let refused = env.store.propose_source_set_path(dat, template);
        assert!(
            matches!(refused, Err(Error::Refused(_))),
            "{template:?}: {refused:?}"
        );
    }
}

#[test]
fn a_changed_template_leaves_existing_source_sets_where_they_are() {
    let env = Env::new(20);
    env.import(1);
    std::fs::create_dir_all(env.root().join("Atari - 2600")).unwrap();
    env.store
        .add_source_set("sets", "Atari - 2600", "No-Intro/Test - System")
        .unwrap();
    let before = env.store.source_sets().unwrap();
    env.store
        .update_settings(
            &SettingsUpdate {
                path_templates: Some(PathTemplates {
                    source_set: PathTemplate::parse("Elsewhere/{dat}").unwrap(),
                    ..PathTemplates::default()
                }),
                ..SettingsUpdate::default()
            },
            "Operator",
        )
        .unwrap();

    let proposed = env
        .store
        .propose_source_set_path("No-Intro/Test - System", None)
        .unwrap();
    let (_tmp, store) = env.reopen();

    assert_eq!(proposed, "Elsewhere/Test - System");
    assert_eq!(store.source_sets().unwrap(), before);
    assert_eq!(before[0].path, "Atari - 2600");
}

#[test]
fn the_default_revision_is_the_latest_audits_else_the_newest_imported() {
    let env = Env::new(20);
    let (first, _) = env.import(1);
    env.add_set();
    assert_eq!(env.audit(None).report.dat_revision.sha256, first);

    let (second, _) = env.import(2);
    assert_eq!(
        env.audit(None).report.dat_revision.sha256,
        first,
        "a newer DAT Revision is adopted explicitly"
    );
    assert_eq!(
        env.audit(Some(&second[..8])).report.dat_revision.sha256,
        second
    );
    assert_eq!(env.audit(None).report.dat_revision.sha256, second);
    let last = env.store.source_sets().unwrap()[0]
        .last_verified_against
        .clone()
        .unwrap();
    assert_eq!(last.sha256, second);

    let fresh = Env::new(20);
    fresh.import(1);
    let (newest, _) = fresh.import(2);
    fresh.add_set();
    assert_eq!(fresh.audit(None).report.dat_revision.sha256, newest);
}

#[test]
fn a_stored_audits_report_equals_the_stateless_audits_apart_from_times() {
    let env = Env::new(20);
    env.import(2);
    env.add_set();
    let set = env.set_dir();
    write_file(&set.join("Pong (USA).a26"), b"pong");
    write_file(&set.join("Combat (Anthology).a26"), b"combat");
    write_file(&set.join("Breakout (USA).a26"), b"pong");
    write_file(&set.join("notes.txt"), b"unmatched");
    // Inside another Game's ZIP, so Breakout is Available Elsewhere.
    write_zip(
        &set.join("Pong (USA).zip"),
        &[("Breakout (USA).a26", b"break")],
    );
    write_file(&set.join("Broken.zip"), b"not a zip");

    let stored = env.audit_with(None, AuditEvidence::Full).report;
    let breakout = stored
        .games
        .iter()
        .find(|g| g.name == "Breakout (USA)")
        .unwrap();
    assert_eq!(breakout.available_elsewhere[0].game, "Pong (USA)");
    let stateless = stage_select_engine::audit(&env.dat(2), &set).unwrap();

    let without_times = |report: &stage_select_engine::Report| {
        let mut json = serde_json::to_value(report).unwrap();
        let obj = json.as_object_mut().unwrap();
        obj.remove("started_at").unwrap();
        obj.remove("finished_at").unwrap();
        for entry in obj["entries"].as_array_mut().unwrap() {
            if let Some(evidence) = entry.get_mut("evidence") {
                evidence.as_object_mut().unwrap().remove("read_at").unwrap();
            }
        }
        json
    };
    assert_eq!(without_times(&stored), without_times(&stateless));
    assert_eq!(stored.summary.findings.values().sum::<usize>(), 6);
}

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime, bool)> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .map(|e| e.unwrap())
        .map(|e| {
            let meta = e.metadata().unwrap();
            let bytes = if meta.is_file() {
                std::fs::read(e.path()).unwrap()
            } else {
                Vec::new()
            };
            (
                e.path().to_path_buf(),
                (
                    bytes,
                    meta.modified().unwrap(),
                    meta.permissions().readonly(),
                ),
            )
        })
        .collect()
}

#[test]
fn a_stored_audit_leaves_the_source_set_unchanged() {
    let env = Env::new(20);
    env.import(1);
    env.add_set();
    write_file(&env.set_dir().join("Pong (USA).a26"), b"pong");
    write_zip(
        &env.set_dir().join("Combat.zip"),
        &[("Combat (USA).a26", b"combat")],
    );
    let before = snapshot(&env.root());

    env.audit(None);

    assert_eq!(snapshot(&env.root()), before);
}

#[test]
fn pruning_keeps_the_latest_audits_and_leaves_summaries() {
    let env = Env::new(2);
    env.import(1);
    env.add_set();
    write_file(&env.set_dir().join("Pong (USA).a26"), b"pong");
    let ids: Vec<i64> = (0..3).map(|_| env.audit(None).id).collect();

    let history = env.store.history("Test - System").unwrap();

    assert_eq!(
        history.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![ids[2], ids[1], ids[0]]
    );
    assert_eq!(
        history.iter().map(|a| a.pruned).collect::<Vec<_>>(),
        vec![false, false, true]
    );
    let summary = &history[2];
    assert_eq!(summary.findings[&stage_select_engine::Finding::Matched], 1);
    assert_eq!(summary.games[&stage_select_engine::GameStatus::Complete], 1);
    assert!(matches!(env.store.report(ids[0]), Err(Error::Refused(_))));
    assert_eq!(env.store.report(ids[2]).unwrap().entries.len(), 1);
}

/// A reader that chose an Audit before a newer one finished and pruned it is refused that Audit's rows; reading the
/// latest Audit with its rows in one snapshot gives the newer one whole instead.
#[test]
fn the_latest_audit_is_read_whole_with_its_rows_after_it_prunes_its_predecessor() {
    let env = Env::new(1);
    env.import(1);
    env.add_set();
    write_file(&env.set_dir().join("Pong (USA).a26"), b"pong");
    let chosen = env.audit(None);
    let newer = env.audit(None);
    assert!(matches!(
        env.store.for_each_entry(chosen.id, |_| true),
        Err(Error::Refused(_))
    ));

    let (mut games, mut entries) = (vec![], vec![]);
    let latest = env
        .store
        .latest_audit_rows(
            "Test - System",
            |name, status| games.push((name.to_owned(), status)),
            |row| entries.push(row.entry.path),
        )
        .unwrap();

    assert_eq!(latest.map(|a| a.id), Some(newer.id));
    assert!(
        games.contains(&(
            "Pong (USA)".to_owned(),
            stage_select_engine::GameStatus::Complete
        )),
        "{games:?}"
    );
    assert!(
        entries.contains(&"Pong (USA).a26".to_owned()),
        "{entries:?}"
    );
}

#[test]
fn pruning_never_removes_an_audit_cited_as_provenance() {
    let env = Env::new(1);
    env.import(1);
    env.add_set();
    let cited = env.audit(None).id;
    let db = rusqlite::Connection::open(env.store.dir().join("stage-select.sqlite")).unwrap();
    db.execute(
        "INSERT INTO audit_citations (audit_id, cited_by) VALUES (?1, 'test')",
        [cited],
    )
    .unwrap();

    env.audit(None);
    env.audit(None);

    let pruned: Vec<bool> = env
        .store
        .history("Test - System")
        .unwrap()
        .iter()
        .map(|a| a.pruned)
        .collect();
    assert_eq!(pruned, vec![false, true, false]);
    assert!(env.store.report(cited).is_ok());
}

#[test]
fn a_dat_blob_is_deleted_once_no_retained_audit_or_newer_import_holds_it() {
    let env = Env::new(1);
    let (first, _) = env.import(1);
    env.add_set();
    env.audit(None);
    let (second, _) = env.import(2);
    assert!(env.blob_present(&first), "the retained Audit holds it");

    env.audit(Some(&second));

    assert!(!env.blob_present(&first), "its only Audit was pruned");
    assert!(env.blob_present(&second));
    let history = env.store.history("Test - System").unwrap();
    assert_eq!(
        history[1].dat_revision_sha256, first,
        "history still names it"
    );
    let refused =
        env.store
            .audit_source_set("Test - System", Some(&first), AuditEvidence::Incremental);
    assert!(matches!(refused, Err(Error::Refused(_))));
}

#[test]
fn the_store_uses_wal_mode() {
    let env = Env::new(20);

    let db = rusqlite::Connection::open(env.store.dir().join("stage-select.sqlite")).unwrap();
    let mode: String = db
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();

    assert_eq!(mode, "wal");
}

#[test]
fn a_source_set_in_a_writable_root_is_refused() {
    let env = Env::new(20);
    crate::reregister(&env.store, RootSpec::new("sets", env.root()).library());
    env.import(1);

    let refused = env
        .store
        .add_source_set("sets", SET, "No-Intro/Test - System");

    assert!(matches!(refused, Err(Error::Refused(_))), "{refused:?}");
}

fn database(store: &Store) -> rusqlite::Connection {
    rusqlite::Connection::open(store.dir().join("stage-select.sqlite")).unwrap()
}

#[test]
fn a_running_audit_holds_its_dat_revision_until_a_restart_discards_it() {
    let env = Env::new(20);
    let (first, _) = env.import(1);
    env.add_set();
    let db = database(&env.store);
    db.execute(
        "INSERT INTO audits (source_set_id, dat_revision_id, status, source_set_path, started_at)
         SELECT s.id, r.id, 'running', 'set', 'now' FROM source_sets s, dat_revisions r WHERE r.sha256 = ?1",
        [&first],
    )
    .unwrap();

    env.import(2);

    assert!(env.blob_present(&first), "the running Audit holds it");
    assert!(env.store.history("Test - System").unwrap().is_empty());
    let (_tmp, store) = env.reopen();
    let running: i64 = database(&store)
        .query_row("SELECT count(*) FROM audits", [], |r| r.get(0))
        .unwrap();
    assert_eq!(running, 0, "a restart discards the unfinished Audit");
    assert!(
        store.blob_path(&first).exists(),
        "opening the store does not run retention"
    );
    store
        .audit_source_set("Test - System", None, AuditEvidence::Incremental)
        .unwrap();
    assert!(
        !store.blob_path(&first).exists(),
        "the next Audit's retention finds nothing holding it"
    );
}

#[test]
fn a_restored_dat_revision_is_kept_across_commands_until_an_audit_uses_it() {
    let env = Env::new(1);
    let (old, _) = env.import(1);
    env.add_set();
    let (new, _) = env.import(2);
    assert!(!env.blob_present(&old));
    env.import(1);
    let (_tmp, store) = env.reopen();
    let present = |sha: &str| store.blob_path(sha).is_file();
    assert!(present(&old), "opening the store keeps the restored blob");

    store
        .audit_source_set("Test - System", Some(&new), AuditEvidence::Incremental)
        .unwrap();
    assert!(
        present(&old),
        "an Audit of another revision does not drop the restored blob"
    );

    let audit = store
        .audit_source_set("Test - System", Some(&old), AuditEvidence::Incremental)
        .unwrap();
    assert_eq!(audit.report.dat_revision.sha256, old);

    store
        .audit_source_set("Test - System", Some(&new), AuditEvidence::Incremental)
        .unwrap();
    assert!(
        !present(&old),
        "once its Audit is pruned, nothing holds the restored revision"
    );
}

#[test]
fn an_audit_that_fails_leaves_no_row() {
    let env = Env::new(20);
    let (sha, _) = env.import(1);
    env.add_set();
    std::fs::write(env.store.blob_path(&sha), b"<datafile></datafile>").unwrap();

    let failed = env
        .store
        .audit_source_set("Test - System", None, AuditEvidence::Incremental);

    assert!(matches!(failed, Err(Error::Io(_))), "{failed:?}");
    let rows: i64 = database(&env.store)
        .query_row("SELECT count(*) FROM audits", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn an_audit_stored_or_stateless_follows_no_symlink_in_the_source_set() {
    let env = Env::new(20);
    env.import(1);
    env.add_set();
    let outside = env.tmp.path().join("outside");
    write_file(&outside.join("Pong (USA).a26"), b"pong");
    std::os::unix::fs::symlink(
        outside.join("Pong (USA).a26"),
        env.set_dir().join("Pong (USA).a26"),
    )
    .unwrap();
    std::os::unix::fs::symlink(&outside, env.set_dir().join("elsewhere")).unwrap();
    write_file(&env.root().join("shared/Combat (USA).a26"), b"combat");
    std::os::unix::fs::symlink(env.root().join("shared"), env.set_dir().join("shared")).unwrap();

    let stored = env.audit(None).report;

    let finding = |path: &str| {
        let entry = stored.entries.iter().find(|e| e.path == path).unwrap();
        (entry.finding, entry.reason.clone())
    };
    let linked = (
        stage_select_engine::Finding::Unreadable,
        Some("a symlink, which an audit never follows".to_owned()),
    );
    // Wherever the symlink leads, outside the Root or inside it.
    for link in ["Pong (USA).a26", "elsewhere", "shared"] {
        assert_eq!(finding(link), linked, "{link}");
    }
    assert_eq!(stored.entries.len(), 3, "nothing through a symlink is read");
    let complete = stored
        .summary
        .games
        .get(&stage_select_engine::GameStatus::Complete);
    assert_eq!(complete.copied().unwrap_or(0), 0);

    let stateless = stage_select_engine::audit(&env.dat(1), &env.set_dir()).unwrap();
    assert_eq!(
        stateless.summary.findings[&stage_select_engine::Finding::Unreadable],
        3
    );
    let matched = stateless
        .summary
        .findings
        .get(&stage_select_engine::Finding::Matched);
    assert_eq!(matched.copied().unwrap_or(0), 0);
}

#[test]
fn an_ambiguous_revision_prefix_is_refused() {
    let env = Env::new(20);
    env.add_dat_and_set();
    let mut seen: BTreeMap<char, String> = BTreeMap::new();
    let mut shared = None;
    for n in 0..17 {
        let path = write_dat_version(
            &env.tmp.path().join("in"),
            &format!("v{n}.dat"),
            &format!("v{n}"),
            &[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])],
        );
        let (rev, _) = env.store.import_dat(&path, None).unwrap();
        let first = rev.sha256.chars().next().unwrap();
        if seen.insert(first, rev.sha256).is_some() {
            shared = Some(first);
            break;
        }
    }
    let prefix = shared.expect("17 SHA-256s share a first digit").to_string();

    let refused =
        env.store
            .audit_source_set("Test - System", Some(&prefix), AuditEvidence::Incremental);

    let Err(Error::Refused(message)) = refused else {
        panic!("expected a refusal: {refused:?}");
    };
    assert!(message.contains("more than one"), "{message}");
}

const WORKERS: stage_select_store::Workers = stage_select_store::Workers {
    readers: 2,
    hashers: 2,
};

#[test]
fn an_audit_job_moves_from_queued_through_running_to_succeeded() {
    use stage_select_store::JobState;
    let env = Env::new(20);
    env.add_dat_and_set();
    let (sha256, _) = env.import(2);

    let queued = env
        .store
        .enqueue_audit(
            "Test - System",
            Some(&sha256[..12]),
            "Operator",
            WORKERS,
            AuditEvidence::Incremental,
        )
        .unwrap();
    assert_eq!(queued.state, JobState::Queued);
    assert_eq!(queued.dat_revision, sha256);
    assert_eq!((queued.actor.as_str(), queued.attempt), ("Operator", 1));

    let running = env.store.claim_job().unwrap().unwrap();
    assert_eq!((running.id, running.state), (queued.id, JobState::Running));
    assert!(env.store.claim_job().unwrap().is_none());

    let files = std::sync::Mutex::new(0);
    let progress = |_: stage_select_engine::Progress| *files.lock().unwrap() += 1;
    let done = env
        .store
        .run_audit_job(running.id, Some(&progress))
        .unwrap();

    assert_eq!(done.state, JobState::Succeeded);
    let audit = env.store.audit(done.audit.unwrap()).unwrap();
    assert_eq!(audit.dat_revision_sha256, sha256);
    assert_eq!(audit.source_set, "Test - System");
    assert_eq!(env.store.jobs(10).unwrap(), vec![done]);
}

#[test]
fn a_second_audit_of_the_same_source_set_is_refused_naming_the_active_job() {
    let env = Env::new(20);
    env.add_dat_and_set();
    let first = env
        .store
        .enqueue_audit(
            "Test - System",
            None,
            "Operator",
            WORKERS,
            AuditEvidence::Incremental,
        )
        .unwrap();

    let second = env.store.enqueue_audit(
        "Test - System",
        None,
        "Operator",
        WORKERS,
        AuditEvidence::Incremental,
    );
    assert!(
        matches!(second, Err(Error::JobActive { job, .. }) if job == first.id),
        "{second:?}"
    );

    env.store.claim_job().unwrap();
    let third = env.store.enqueue_audit(
        "Test - System",
        None,
        "Operator",
        WORKERS,
        AuditEvidence::Incremental,
    );
    assert!(matches!(third, Err(Error::JobActive { job, .. }) if job == first.id));

    env.store.run_audit_job(first.id, None).unwrap();
    env.store
        .enqueue_audit(
            "Test - System",
            None,
            "Operator",
            WORKERS,
            AuditEvidence::Incremental,
        )
        .unwrap();
}

#[test]
fn a_restart_interrupts_a_running_job_and_queues_it_once_more_then_fails_it() {
    use stage_select_store::JobState;
    let env = Env::new(20);
    env.add_dat_and_set();
    let first = env
        .store
        .enqueue_audit(
            "Test - System",
            None,
            "Operator",
            WORKERS,
            AuditEvidence::Incremental,
        )
        .unwrap();
    env.store.claim_job().unwrap();
    // A Running Job's Audit row, as a stop part way through would leave it.
    database(&env.store)
        .execute(
            "INSERT INTO audits (source_set_id, dat_revision_id, status, source_set_path, started_at)
             SELECT source_set_id, dat_revision_id, 'running', 'set', 'now' FROM jobs",
            [],
        )
        .unwrap();

    let (tmp, store) = env.reopen();
    let gentle = stage_select_store::Workers {
        readers: 1,
        hashers: 1,
    };
    let recovered = store.recover_jobs(gentle).unwrap();

    assert_eq!(recovered.len(), 1);
    let interrupted = &recovered[0].job;
    assert_eq!(
        (interrupted.id, interrupted.state),
        (first.id, JobState::Interrupted)
    );
    assert!(interrupted.error.is_some());
    let again = recovered[0].requeued.clone().unwrap();
    assert_eq!(again.state, JobState::Queued);
    assert_eq!((again.attempt, again.requeued_from), (2, Some(first.id)));
    assert_eq!(again.workers, gentle);
    assert_eq!(again.dat_revision, first.dat_revision);
    assert!(store.history("Test - System").unwrap().is_empty());

    assert_eq!(store.claim_job().unwrap().unwrap().id, again.id);
    let dir = store.dir().to_path_buf();
    drop(store);
    let store = Store::open(&dir).unwrap();
    let recovered = store.recover_jobs(gentle).unwrap();

    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].job.state, JobState::Failed);
    assert!(recovered[0].requeued.is_none());
    assert!(store.claim_job().unwrap().is_none());
    assert!(store.recover_jobs(gentle).unwrap().is_empty());
    drop(tmp);
}

#[test]
fn every_failed_job_is_listed_however_old() {
    use stage_select_store::JobState;
    let env = Env::new(20);
    env.add_dat_and_set();
    let run = |fail: bool| {
        let job = env
            .store
            .enqueue_audit(
                "Test - System",
                None,
                "Operator",
                WORKERS,
                AuditEvidence::Incremental,
            )
            .unwrap();
        env.store.claim_job().unwrap();
        if fail {
            env.store.fail_job(job.id, "it broke").unwrap()
        } else {
            env.store.run_audit_job(job.id, None).unwrap()
        }
    };
    let first = run(true);
    let done = run(false);
    let second = run(true);
    assert_eq!(
        (first.state, done.state),
        (JobState::Failed, JobState::Succeeded)
    );

    let failed = env.store.failed_jobs().unwrap();
    let ids: Vec<i64> = failed.iter().map(|j| j.id).collect();
    assert_eq!(ids, vec![second.id, first.id]);
    assert_eq!(failed[1], first);
}

#[test]
fn an_audit_job_that_cannot_read_its_source_set_fails() {
    use stage_select_store::JobState;
    let env = Env::new(20);
    env.add_dat_and_set();
    let job = env
        .store
        .enqueue_audit(
            "Test - System",
            None,
            "Operator",
            WORKERS,
            AuditEvidence::Incremental,
        )
        .unwrap();
    env.store.claim_job().unwrap();
    std::fs::remove_dir_all(env.set_dir()).unwrap();

    let done = env.store.run_audit_job(job.id, None).unwrap();

    assert_eq!(done.state, JobState::Failed);
    assert!(done.error.is_some() && done.audit.is_none());
    assert!(env.store.history("Test - System").unwrap().is_empty());
}

#[test]
fn a_queued_job_holds_its_dat_revision_until_it_runs() {
    use stage_select_store::JobState;
    let env = Env::new(20);
    let (first, _) = env.import(1);
    env.add_set();
    let job = env
        .store
        .enqueue_audit(
            "Test - System",
            None,
            "Operator",
            WORKERS,
            AuditEvidence::Incremental,
        )
        .unwrap();
    assert_eq!(job.dat_revision, first);

    env.import(2);

    assert!(env.blob_present(&first), "the queued Job holds it");
    env.store.claim_job().unwrap();
    let done = env.store.run_audit_job(job.id, None).unwrap();
    assert_eq!(done.state, JobState::Succeeded);
}

#[test]
fn failing_a_job_whose_audit_panicked_discards_its_running_audit_and_releases_its_dat_revision() {
    use stage_select_store::JobState;
    let env = Env::new(20);
    let (first, _) = env.import(1);
    env.add_set();
    std::fs::write(env.set_dir().join("Pong (USA).a26"), b"pong").unwrap();
    let job = env
        .store
        .enqueue_audit(
            "Test - System",
            None,
            "Operator",
            WORKERS,
            AuditEvidence::Incremental,
        )
        .unwrap();
    env.store.claim_job().unwrap();

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let progress = |_: stage_select_engine::Progress| panic!("injected");
        env.store.run_audit_job(job.id, Some(&progress))
    }));
    assert!(panicked.is_err());
    let running = || -> i64 {
        database(&env.store)
            .query_row(
                "SELECT count(*) FROM audits WHERE status = 'running'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(running(), 1, "the panic left the Audit running");

    let failed = env
        .store
        .fail_job(job.id, "the Audit stopped unexpectedly")
        .unwrap();

    assert_eq!(failed.state, JobState::Failed);
    assert_eq!(running(), 0);
    env.import(2);
    assert!(
        !env.blob_present(&first),
        "nothing holds the revision any more"
    );
}

mod profiles_and_selections {
    use super::*;
    use stage_select_api::selection::{
        ChoiceStatus, CloneGame, CoverageDrift, GroupChoice, KeptGame, Rule, Selection,
        SelectionGroup, SelectionPins, SelectionProfile, SelectionSummary,
    };
    use stage_select_api::{GameStatus, JobKind, JobState, StartSelectionFor};
    use std::collections::BTreeSet;

    const NAME: &str = "Mine";

    fn save(
        env: &Env,
        profile: &SelectionProfile,
        base: Option<u32>,
    ) -> stage_select_api::SavedProfile {
        env.store
            .save_profile(NAME, profile, base, "Operator", &[], WORKERS)
            .unwrap()
    }

    fn rule(stage: &str) -> Rule {
        Rule {
            stage: stage.into(),
            reference: Some("REF0001".into()),
            message: "m".into(),
        }
    }

    /// A Selection of revision 1 of the test DAT, as the engine and a choice might make it.
    fn selection(sha256: &str) -> Selection {
        Selection {
            pins: SelectionPins::default(),
            dat_sha256: sha256.into(),
            system: "Test - System".into(),
            system_settings: false,
            summary: SelectionSummary {
                groups: 2,
                kept: 1,
                clones: 1,
                choices: 1,
                ..SelectionSummary::default()
            },
            coverage_drift: CoverageDrift::default(),
            groups: vec![
                SelectionGroup {
                    dependencies: Vec::new(),
                    group: "combat".into(),
                    unresolved: false,
                    kept: vec![KeptGame {
                        title: "Combat (USA)".into(),
                        rule: rule("Parent selection"),
                        unresolved: false,
                    }],
                    clones: vec![],
                    left_out: vec![],
                    choice: None,
                    drift: true,
                },
                SelectionGroup {
                    dependencies: Vec::new(),
                    group: "pong".into(),
                    unresolved: false,
                    kept: vec![],
                    clones: vec![CloneGame {
                        title: "Pong (USA)".into(),
                        clone_of: "pong".into(),
                        rule: Rule::choice(),
                    }],
                    left_out: vec![],
                    choice: Some(GroupChoice {
                        checked: BTreeSet::new(),
                        status: ChoiceStatus::Applied,
                        picks: vec!["Pong (USA)".into()],
                        engine_unresolved: false,
                        problems: vec![],
                    }),
                    drift: false,
                },
            ],
            stale_choices: BTreeMap::from([(
                "gone".to_owned(),
                BTreeSet::from(["Gone (USA)".to_owned()]),
            )]),
        }
    }

    #[test]
    fn profile_versions_are_immutable_and_a_save_with_nothing_changed_creates_none() {
        let env = Env::new(20);
        let mut profile = SelectionProfile::default();

        let first = save(&env, &profile, None);
        assert!(first.created);
        assert_eq!(first.version.version, 1);
        let again = save(&env, &profile, Some(1));
        assert!(!again.created);
        assert_eq!(again.version, first.version);

        profile.region_order = vec!["USA".into()];
        let second = save(&env, &profile, Some(1));
        assert!(second.created);
        assert_eq!(second.version.version, 2);
        assert_ne!(second.version.sha256, first.version.sha256);
        assert_eq!(second.version.profile, profile);

        // An edit of version 1 made while version 2 was saved is refused, not applied over it.
        profile.region_order = vec!["Europe".into()];
        let stale = env
            .store
            .save_profile(NAME, &profile, Some(1), "Operator", &[], WORKERS);
        assert!(matches!(stale, Err(Error::Conflict(_))), "{stale:?}");

        let versions = env.store.profile_versions(NAME).unwrap();
        assert_eq!(
            versions.iter().map(|v| v.version).collect::<Vec<_>>(),
            [2, 1]
        );
        assert_eq!(versions[1], first.version);
        let db = database(&env.store);
        assert!(
            db.execute("UPDATE profile_versions SET json = '{}'", [])
                .is_err()
        );
        assert!(db.execute("DELETE FROM profile_versions", []).is_err());
        assert_eq!(env.store.profile_versions(NAME).unwrap(), versions);
    }

    #[test]
    fn availability_from_a_quick_inventory_says_which_games_rest_on_claims() {
        let env = Env::new(20);
        env.add_dat_and_set();
        write_zip(
            &env.set_dir().join("Combat (USA).zip"),
            &[("Combat (USA).a26", b"combat")],
        );
        write_file(&env.set_dir().join("Pong (USA).a26"), b"pong");
        let (sha256, _) = env.import(1);
        let saved = env
            .store
            .save_profile(
                NAME,
                &SelectionProfile::default(),
                None,
                "Operator",
                &[StartSelectionFor {
                    source_set: "Test - System".into(),
                    revision: None,
                }],
                WORKERS,
            )
            .unwrap();
        let job = env.store.claim_job().unwrap().unwrap();
        assert_eq!(job.id, saved.jobs[0].id);
        let id = env
            .store
            .record_selection(job.id, &selection(&sha256))
            .unwrap()
            .selection
            .unwrap();

        let quick = env.audit_with(None, AuditEvidence::Quick);

        let report = env.store.report(quick.id).unwrap();
        let game = |name: &str| report.games.iter().find(|g| g.name == name).unwrap();
        assert_eq!(game("Combat (USA)").status, GameStatus::Complete);
        assert_eq!(game("Combat (USA)").claimed_roms, ["Combat (USA).a26"]);
        assert!(game("Pong (USA)").claimed_roms.is_empty());
        let (rows, _) = env
            .store
            .selection_releases(id, None, 10, None, None)
            .unwrap();
        let availability: Vec<_> = rows
            .iter()
            .map(|r| (r.release.title.as_str(), r.availability, r.claimed))
            .collect();
        assert_eq!(
            availability,
            [
                ("Combat (USA)", Some(GameStatus::Complete), true),
                ("Pong (USA)", Some(GameStatus::Complete), false),
            ]
        );
        let availability = env.store.selection_availability(id).unwrap();
        assert_eq!(
            availability.claimed,
            BTreeSet::from(["Combat (USA)".to_owned()])
        );

        env.audit_with(None, AuditEvidence::Incremental);
        assert!(
            env.store
                .selection_availability(id)
                .unwrap()
                .claimed
                .is_empty()
        );
    }

    #[test]
    fn a_selection_job_records_its_selection_whole_with_availability_from_an_audit_of_the_same_revision()
     {
        let env = Env::new(20);
        env.add_dat_and_set();
        write_file(&env.set_dir().join("Combat (USA).a26"), b"combat");
        let (sha256, _) = env.import(1);
        let saved = env
            .store
            .save_profile(
                NAME,
                &SelectionProfile::default(),
                None,
                "Operator",
                &[StartSelectionFor {
                    source_set: "Test - System".into(),
                    revision: None,
                }],
                WORKERS,
            )
            .unwrap();
        let queued = &saved.jobs[0];
        assert_eq!(queued.kind, JobKind::Selection);
        assert_eq!(queued.profile.as_ref().unwrap().version, 1);
        // An Audit may be queued beside the Selection; a second Selection may not.
        let audit_job = env
            .store
            .enqueue_audit(
                "Test - System",
                None,
                "Operator",
                WORKERS,
                AuditEvidence::Incremental,
            )
            .unwrap();
        let second =
            env.store
                .enqueue_selection("Test - System", None, NAME, None, "Operator", WORKERS);
        assert!(
            matches!(second, Err(Error::JobActive { job, kind: JobKind::Selection, .. }) if job == queued.id),
            "{second:?}"
        );

        let claimed = env.store.claim_job().unwrap().unwrap();
        assert_eq!(claimed.id, queued.id);
        let input = env.store.selection_input(claimed.id).unwrap();
        assert_eq!(input.dat_revision.sha256, sha256);
        assert!(input.dat.is_file());
        let made = selection(&sha256);
        let done = env.store.record_selection(claimed.id, &made).unwrap();
        assert_eq!(done.state, JobState::Succeeded);
        let id = done.selection.unwrap();

        assert_eq!(env.store.selection(id).unwrap(), made);
        assert_eq!(env.store.selection_rows(id).unwrap(), made.rows());
        let record = env.store.selection_record(id).unwrap();
        assert_eq!(
            (record.profile.version, record.latest_profile_version),
            (1, 1)
        );
        let (rows, _) = env
            .store
            .selection_releases(id, None, 10, None, None)
            .unwrap();
        assert!(rows.iter().all(|r| r.availability.is_none()));
        assert_eq!(env.store.selection_availability(id).unwrap().audit, None);

        // Availability comes from the Audit against the same revision: the chosen Combat is there, and Pong,
        // which the choice left out, is Missing.
        env.store.claim_job().unwrap();
        env.store.run_audit_job(audit_job.id, None).unwrap();
        let (rows, _) = env
            .store
            .selection_releases(id, None, 10, None, None)
            .unwrap();
        let availability: Vec<_> = rows
            .iter()
            .map(|r| (r.release.title.as_str(), r.availability))
            .collect();
        assert_eq!(
            availability,
            [
                ("Combat (USA)", Some(GameStatus::Complete)),
                ("Pong (USA)", Some(GameStatus::Missing)),
            ]
        );
        assert_eq!(
            env.store
                .latest_selection("Test - System", &sha256)
                .unwrap(),
            Some(id)
        );
    }

    #[test]
    fn selections_beyond_the_kept_number_are_pruned_and_no_longer_hold_their_dat_revision() {
        let env = Env::new(20);
        env.store
            .update_settings(
                &SettingsUpdate {
                    retention: Some(Retention {
                        audits_keep: 20,
                        selections_keep: 1,
                    }),
                    ..SettingsUpdate::default()
                },
                "Operator",
            )
            .unwrap();
        env.add_dat_and_set();
        let (old, _) = env.import(1);
        save(&env, &SelectionProfile::default(), None);
        let mut ids = Vec::new();
        for _ in 0..2 {
            let job = env
                .store
                .enqueue_selection("Test - System", Some(&old), NAME, None, "Operator", WORKERS)
                .unwrap();
            env.store.claim_job().unwrap();
            let done = env
                .store
                .record_selection(job.id, &selection(&old))
                .unwrap();
            ids.push(done.selection.unwrap());
            // A newer revision would drop the old blob, were it not held.
            env.import(2);
            assert!(env.blob_present(&old));
        }
        assert!(env.store.selection_record(ids[0]).unwrap().pruned);
        assert!(matches!(
            env.store.selection(ids[0]),
            Err(Error::Refused(_))
        ));
        assert!(!env.store.selection_record(ids[1]).unwrap().pruned);
    }

    /// Reading a Selection while a newer one prunes it gives the whole Selection or a refusal, never a Selection
    /// with its groups or releases gone.
    #[test]
    fn a_selection_read_while_it_is_pruned_is_whole_or_refused() {
        let env = Env::new(20);
        env.store
            .update_settings(
                &SettingsUpdate {
                    retention: Some(Retention {
                        audits_keep: 20,
                        selections_keep: 1,
                    }),
                    ..SettingsUpdate::default()
                },
                "Operator",
            )
            .unwrap();
        env.add_dat_and_set();
        let (sha256, _) = env.import(1);
        save(&env, &SelectionProfile::default(), None);
        let expected = selection(&sha256);
        let make = || {
            let job = env
                .store
                .enqueue_selection("Test - System", None, NAME, None, "Operator", WORKERS)
                .unwrap();
            env.store.claim_job().unwrap();
            env.store
                .record_selection(job.id, &expected)
                .unwrap()
                .selection
                .unwrap()
        };
        let mut id = make();
        let mut whole = 0;
        for _ in 0..50 {
            let pruned = id;
            std::thread::scope(|scope| {
                let reader = scope.spawn(|| {
                    let mut whole = 0;
                    loop {
                        match env.store.selection(pruned) {
                            Ok(read) => {
                                assert_eq!(read, expected, "selection {pruned}");
                                whole += 1;
                            }
                            Err(Error::Refused(_)) => {}
                            Err(err) => panic!("selection {pruned}: {err}"),
                        }
                        match env.store.selection_rows(pruned) {
                            Ok(rows) => assert_eq!(rows.len(), 2, "selection {pruned}'s rows"),
                            Err(Error::Refused(_)) => return whole,
                            Err(err) => panic!("selection {pruned}'s rows: {err}"),
                        }
                    }
                });
                id = make();
                whole += reader.join().unwrap();
            });
        }
        assert!(
            whole > 0,
            "no read finished before its selection was pruned"
        );
    }

    #[test]
    fn a_restart_queues_a_running_selection_job_again_with_its_profile_version() {
        let env = Env::new(20);
        env.add_dat_and_set();
        save(&env, &SelectionProfile::default(), None);
        let job = env
            .store
            .enqueue_selection("Test - System", None, NAME, None, "Operator", WORKERS)
            .unwrap();
        env.store.claim_job().unwrap();

        let (_tmp, store) = env.reopen();
        let recovered = store.recover_jobs(WORKERS).unwrap();
        let again = recovered[0].requeued.clone().unwrap();
        assert_eq!(again.kind, JobKind::Selection);
        assert_eq!(again.profile, job.profile);
    }

    /// The games of a have/miss CSV, one a row.
    fn have_miss_games(csv: &str) -> Vec<String> {
        csv.lines()
            .skip(1)
            .map(|l| l.split(',').next().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn exports_of_what_is_missing_keep_to_a_selections_winners_of_the_latest_audits_revision() {
        let env = Env::new(20);
        env.add_dat_and_set();
        let refused = env.store.fixdat("Test - System", None);
        assert!(matches!(refused, Err(Error::Refused(_))), "{refused:?}");
        write_file(&env.set_dir().join("Pong (USA).a26"), b"pong");
        let (sha256, _) = env.import(1);
        save(&env, &SelectionProfile::default(), None);
        let job = env
            .store
            .enqueue_selection("Test - System", None, NAME, None, "Operator", WORKERS)
            .unwrap();
        env.store.claim_job().unwrap();
        let id = env
            .store
            .record_selection(job.id, &selection(&sha256))
            .unwrap()
            .selection
            .unwrap();
        let audit = env.audit(None);

        let whole = env.store.have_miss("Test - System", None).unwrap();
        assert_eq!(
            have_miss_games(&whole.content),
            ["Pong (USA)", "Combat (USA)"]
        );
        let chosen = env.store.have_miss("Test - System", Some(id)).unwrap();
        assert_eq!(have_miss_games(&chosen.content), ["Combat (USA)"]);
        let fixdat = env
            .store
            .fixdat(
                "Test - System",
                Some(stage_select_store::FixdatScope::Selection(id)),
            )
            .unwrap();
        let read = stage_select_engine::dat::Dat::parse(
            fixdat.content.as_bytes(),
            Path::new(&fixdat.file_name),
        )
        .unwrap();
        assert_eq!(read.games, ["Combat (USA)"]);
        assert!(
            fixdat.content.contains(&format!("audit {}", audit.id)),
            "{}",
            fixdat.content
        );
        assert!(fixdat.file_name.starts_with("fixdat_Test - System ("));

        let (newer, _) = env.import(2);
        env.audit(Some(&newer));
        for refused in [
            env.store.fixdat(
                "Test - System",
                Some(stage_select_store::FixdatScope::Selection(id)),
            ),
            env.store.have_miss("Test - System", Some(id)),
        ] {
            let Err(Error::Refused(message)) = refused else {
                panic!("a selection of another DAT revision is refused: {refused:?}");
            };
            assert!(message.contains("DAT revision"), "{message}");
        }
    }

    #[test]
    fn exports_refuse_a_selection_of_an_unregistered_source_set_whose_name_is_taken_again() {
        let env = Env::new(20);
        env.add_dat_and_set();
        write_file(&env.set_dir().join("Pong (USA).a26"), b"pong");
        let (sha256, _) = env.import(1);
        save(&env, &SelectionProfile::default(), None);
        let job = env
            .store
            .enqueue_selection("Test - System", None, NAME, None, "Operator", WORKERS)
            .unwrap();
        env.store.claim_job().unwrap();
        let old = env
            .store
            .record_selection(job.id, &selection(&sha256))
            .unwrap()
            .selection
            .unwrap();
        env.audit(None);

        env.store.unregister_source_set("Test - System").unwrap();
        env.add_set();
        env.audit(Some(&sha256));

        for refused in [
            env.store.fixdat(
                "Test - System",
                Some(stage_select_store::FixdatScope::Selection(old)),
            ),
            env.store.have_miss("Test - System", Some(old)),
        ] {
            let Err(Error::Refused(message)) = refused else {
                panic!("a selection of the unregistered source set is refused: {refused:?}");
            };
            assert!(message.contains(&format!("selection {old}")), "{message}");
        }
        assert!(env.store.have_miss("Test - System", None).is_ok());
    }
}

/// Each Entry's path and member, with when its payload was last read and whether this Audit reused that read.
fn reads(
    report: &stage_select_engine::Report,
) -> Vec<(String, Option<jiff::Timestamp>, Option<Reuse>)> {
    report
        .entries
        .iter()
        .map(|e| {
            let evidence = e.evidence.as_ref().unwrap();
            assert_eq!(evidence.level, EvidenceLevel::Payload, "{}", e.path);
            (e.path.clone(), evidence.read_at, evidence.reused)
        })
        .collect()
}

/// A Source Set with Pong loose, Combat zipped and a file the DAT lacks.
fn write_three_files(env: &Env) {
    let set = env.set_dir();
    write_file(&set.join("Pong (USA).a26"), b"pong");
    write_zip(
        &set.join("Combat (USA).zip"),
        &[("Combat (USA).a26", b"combat")],
    );
    write_file(&set.join("notes.txt"), b"notes");
}

#[test]
fn a_second_audit_of_an_unchanged_source_set_reads_no_payloads_and_shows_when_each_was_read() {
    let env = Env::new(20);
    env.add_dat_and_set();
    write_three_files(&env);
    let first = env.audit(None);
    assert!(
        reads(&first.report)
            .iter()
            .all(|(_, at, reused)| at.is_some() && reused.is_none())
    );

    let second = env.audit(None);

    assert_eq!(second.report.evidence, AuditEvidence::Incremental);
    let expected: Vec<_> = reads(&first.report)
        .into_iter()
        .map(|(path, at, _)| (path, at, Some(Reuse::UnchangedFileHeuristic)))
        .collect();
    assert_eq!(
        reads(&second.report),
        expected,
        "every payload's read is reused, with its original read time"
    );
    assert_eq!(
        env.store.report(second.id).unwrap(),
        second.report,
        "the stored report keeps what was reused"
    );
}

#[test]
fn a_changed_file_is_read_again() {
    let env = Env::new(20);
    env.add_dat_and_set();
    write_three_files(&env);
    let pong = env.set_dir().join("Pong (USA).a26");
    let mtime = std::fs::metadata(&pong).unwrap().modified().unwrap();
    let first = env.audit(None);

    // The same size and modification time, so only the status change time and the bytes differ.
    std::fs::write(&pong, b"gnop").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&pong)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let second = env.audit(None);

    let entry = second
        .report
        .entries
        .iter()
        .find(|e| e.path == "Pong (USA).a26")
        .unwrap();
    assert_eq!(
        entry.finding,
        Finding::Mismatched,
        "the new bytes were read"
    );
    assert_eq!(entry.evidence.as_ref().unwrap().reused, None);
    let reused: Vec<_> = reads(&second.report)
        .into_iter()
        .filter(|(_, _, reused)| reused.is_some())
        .map(|(path, _, _)| path)
        .collect();
    assert_eq!(reused, ["Combat (USA).zip", "notes.txt"]);
    assert_eq!(first.report.entries.len(), second.report.entries.len());
}

#[test]
fn a_full_audit_reads_every_payload_again() {
    let env = Env::new(20);
    env.add_dat_and_set();
    write_three_files(&env);
    let first = env.audit(None);

    let full = env.audit_with(None, AuditEvidence::Full);

    assert_eq!(full.report.evidence, AuditEvidence::Full);
    for ((path, earlier, _), (_, at, reused)) in
        reads(&first.report).into_iter().zip(reads(&full.report))
    {
        assert_eq!(reused, None, "{path}");
        assert!(at > earlier, "{path}");
    }
    let next = env.audit(None);
    assert_eq!(
        reads(&next.report)
            .into_iter()
            .map(|(_, at, _)| at)
            .collect::<Vec<_>>(),
        reads(&full.report)
            .into_iter()
            .map(|(_, at, _)| at)
            .collect::<Vec<_>>(),
        "the full audit's reads are the ones reused next"
    );
}

#[test]
fn a_quick_audit_stores_claims_as_claims_and_leaves_nothing_to_reuse() {
    let env = Env::new(20);
    env.add_dat_and_set();
    write_three_files(&env);

    let quick = env.audit_with(None, AuditEvidence::Quick);

    let combat = |report: &stage_select_engine::Report| {
        report
            .entries
            .iter()
            .find(|e| e.path == "Combat (USA).zip")
            .unwrap()
            .clone()
    };
    let claimed = combat(&env.store.report(quick.id).unwrap());
    assert_eq!(claimed.finding, Finding::Matched);
    let evidence = claimed.evidence.unwrap();
    assert_eq!(
        (evidence.level, evidence.read_at),
        (EvidenceLevel::Claim, None)
    );
    let summary = env.store.audit(quick.id).unwrap();
    assert_eq!(summary.evidence, AuditEvidence::Quick);
    assert!(
        summary.claimed.is_some_and(|n| n > 0),
        "its summary counts the entries resting on claims"
    );

    let next = env.audit(None);
    let evidence = combat(&next.report).evidence.unwrap();
    assert_eq!(
        (evidence.level, evidence.reused),
        (EvidenceLevel::Payload, None),
        "a claim is never reused as a payload read"
    );
    assert_eq!(env.store.audit(next.id).unwrap().claimed, Some(0));
}

#[test]
fn an_audit_against_a_newer_dat_revision_reuses_hashes_and_matches_them_again() {
    let env = Env::new(20);
    env.add_dat_and_set();
    write_three_files(&env);
    write_file(&env.set_dir().join("Breakout (USA).a26"), b"break");
    let first = env.audit(None);
    let breakout = |report: &stage_select_engine::Report| {
        report
            .entries
            .iter()
            .find(|e| e.path == "Breakout (USA).a26")
            .unwrap()
            .clone()
    };
    assert_eq!(breakout(&first.report).finding, Finding::Unmatched);

    let (newer, _) = env.import(2);
    let second = env.audit(Some(&newer));

    assert_eq!(second.report.dat_revision.sha256, newer);
    assert_eq!(breakout(&second.report).finding, Finding::Matched);
    assert!(
        reads(&second.report)
            .iter()
            .all(|(_, _, reused)| reused.is_some()),
        "no payload is read again"
    );
}

#[test]
fn an_interrupted_audit_job_resumes_without_reading_its_finished_files_again() {
    use stage_select_store::JobState;
    let env = Env::new(20);
    env.add_dat_and_set();
    write_three_files(&env);
    let one_each = stage_select_store::Workers {
        readers: 1,
        hashers: 1,
    };
    // An earlier read of every file, which a full Audit must not reuse.
    let earlier = env.audit(None);
    // One file at a time, so that it stops with exactly two read: a Job's threads follow the root's shared readers.
    use stage_select_api::settings::{CeilingsUpdate, RootCeilingsUpdate, SettingsUpdate};
    let one_reader = SettingsUpdate {
        ceilings: Some(CeilingsUpdate {
            roots: [(
                "sets".to_owned(),
                RootCeilingsUpdate {
                    readers: Some(1.into()),
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    env.store.update_settings(&one_reader, "Operator").unwrap();
    let job = env
        .store
        .enqueue_audit(
            "Test - System",
            None,
            "Operator",
            one_each,
            AuditEvidence::Full,
        )
        .unwrap();
    env.store.claim_job().unwrap();
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // The Service stops once the second file is read.
        let progress = |p: stage_select_engine::Progress| {
            if p.files_done == 2 {
                panic!("stopped");
            }
        };
        env.store.run_audit_job(job.id, Some(&progress))
    }));
    assert!(stopped.is_err());

    let (_tmp, store) = env.reopen();
    let requeued = store.recover_jobs(one_each).unwrap()[0]
        .requeued
        .clone()
        .unwrap();
    assert_eq!(requeued.evidence, Some(AuditEvidence::Full));
    store.claim_job().unwrap();
    let done = store.run_audit_job(requeued.id, None).unwrap();

    assert_eq!(done.state, JobState::Succeeded);
    let report = store.report(done.audit.unwrap()).unwrap();
    let earlier: BTreeMap<_, _> = reads(&earlier.report)
        .into_iter()
        .map(|(p, at, _)| (p, at))
        .collect();
    let resumed: Vec<_> = reads(&report)
        .into_iter()
        .map(|(path, at, reused)| (path.clone(), at > earlier[&path], reused.is_some()))
        .collect();
    assert_eq!(
        resumed,
        [
            // Walked in name order: the two the first attempt finished are reused, the third is read.
            ("Combat (USA).zip".to_owned(), true, true),
            ("Pong (USA).a26".to_owned(), true, true),
            ("notes.txt".to_owned(), true, false),
        ]
    );
}

/// A Logiqx DAT named `name` at `version` whose header also holds `extra`, with one Game.
fn logiqx(name: &str, version: &str, extra: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0"?>
<datafile>
  <header><name>{name}</name><version>{version}</version>{extra}</header>
  <game name="Pong (USA)"><rom name="Pong (USA).a26" size="4" crc="d87f7e0c"/></game>
</datafile>
"#
    )
    .into_bytes()
}

fn listxml(build: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0"?>
<mame build="{build}">
  <machine name="pong"><rom name="pong.bin" size="4" crc="d87f7e0c"/></machine>
</mame>
"#
    )
    .into_bytes()
}

fn software_list(name: &str, game: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0"?>
<softwarelist name="{name}" description="Nintendo Entertainment System cartridges">
  <software name="{game}"><description>Game</description>
    <part name="cart" interface="cart"><dataarea name="rom" size="4">
      <rom name="game.bin" size="4" crc="d87f7e0c"/>
    </dataarea></part>
  </software>
</softwarelist>
"#
    )
    .into_bytes()
}

#[test]
fn a_no_intro_dat_is_known_by_its_header_and_its_metadata_is_kept() {
    let env = Env::new(20);
    let xml = logiqx(
        "Atari - Atari 2600",
        "20261107-215159",
        "<id>88</id><description>Atari - Atari 2600</description><author>one, two, three</author>\
         <homepage>No-Intro</homepage><url>https://www.no-intro.org</url><clrmamepro forcenodump=\"required\"/>",
    );

    let (r, _) = env
        .store
        .import_dat_bytes(&xml, "atari.dat", Some("https://<domain>/atari.dat"))
        .unwrap();

    assert_eq!(r.dat, "No-Intro/Atari - Atari 2600");
    assert_eq!(r.format, DatFormat::Logiqx);
    assert_eq!(r.provider.as_deref(), Some("No-Intro"));
    assert_eq!(r.name, "Atari - Atari 2600");
    assert_eq!(r.description.as_deref(), Some("Atari - Atari 2600"));
    assert_eq!(r.author.as_deref(), Some("one, two, three"));
    assert_eq!(r.homepage.as_deref(), Some("No-Intro"));
    assert_eq!(r.header_url.as_deref(), Some("https://www.no-intro.org"));
    assert_eq!(r.version, "20261107-215159");
    assert_eq!(r.date, None, "No-Intro's header has no date");
    assert_eq!(r.source_url.as_deref(), Some("https://<domain>/atari.dat"));
    let listed = DatRevisionRecord {
        blockers: Some(Vec::new()),
        ..r
    };
    assert_eq!(
        env.store.dat_revisions().unwrap(),
        [listed],
        "the listing adds what blocks deleting it"
    );
}

#[test]
fn a_redump_dat_is_known_by_its_header_and_keeps_its_date() {
    let env = Env::new(20);
    let xml = logiqx(
        "Sony - PlayStation",
        "2026-01-02 03-04-05",
        "<date>2026-01-02 03-04-05</date><author>redump.org</author><homepage>redump.org</homepage>\
         <url>http://redump.org/</url>",
    );

    let (r, _) = env.store.import_dat_bytes(&xml, "psx.dat", None).unwrap();

    assert_eq!(r.dat, "Redump/Sony - PlayStation");
    assert_eq!(r.provider.as_deref(), Some("Redump"));
    assert_eq!(r.date.as_deref(), Some("2026-01-02 03-04-05"));
    assert_eq!(r.header_url.as_deref(), Some("http://redump.org/"));
    assert_eq!(r.source_url, None);
}

#[test]
fn a_dat_whose_header_names_no_provider_or_two_is_kept_by_its_format_and_name_across_revisions() {
    let env = Env::new(20);
    let import = |xml: Vec<u8>| env.store.import_dat_bytes(&xml, "x.dat", None).unwrap().0;

    let first = import(logiqx("Homebrew", "1", "<author>someone</author>"));
    let second = import(logiqx("Homebrew", "2", "<homepage>somewhere</homepage>"));
    let both = import(logiqx(
        "Mixed",
        "1",
        "<homepage>No-Intro</homepage><url>http://redump.org/</url>",
    ));

    for r in [&first, &second] {
        assert_eq!(
            (r.dat.as_str(), r.provider.as_deref()),
            ("unknown-logiqx/Homebrew", None)
        );
    }
    assert_eq!(
        (both.dat.as_str(), both.provider.as_deref()),
        ("unknown-logiqx/Mixed", None)
    );
    let dats = env.store.dat_revisions().unwrap();
    assert_eq!(
        dats.iter()
            .filter(|r| r.dat == "unknown-logiqx/Homebrew")
            .count(),
        2,
        "two revisions of one DAT"
    );
}

#[test]
fn mame_dats_are_kept_by_their_own_names_and_apart_from_a_logiqx_dat_of_the_same_name() {
    let env = Env::new(20);
    let import = |xml: Vec<u8>| env.store.import_dat_bytes(&xml, "x.xml", None).unwrap().0;

    let builds = [import(listxml("0.270")), import(listxml("0.271"))];
    let lists = [
        import(software_list("nes", "a")),
        import(software_list("nes", "b")),
    ];
    let logiqx = import(logiqx("nes", "1", ""));

    for r in &builds {
        assert_eq!(
            (r.dat.as_str(), r.format),
            ("MAME/MAME", DatFormat::Listxml)
        );
        assert_eq!(r.provider.as_deref(), Some("MAME"));
    }
    assert_eq!(
        (builds[0].version.as_str(), builds[1].version.as_str()),
        ("0.270", "0.271")
    );
    for r in &lists {
        assert_eq!(
            (r.dat.as_str(), r.format),
            ("MAME/nes", DatFormat::SoftwareList)
        );
        assert_eq!(
            r.description.as_deref(),
            Some("Nintendo Entertainment System cartridges")
        );
    }
    assert_eq!(
        (logiqx.dat.as_str(), logiqx.format),
        ("unknown-logiqx/nes", DatFormat::Logiqx)
    );
}

#[test]
fn a_dat_with_no_name_is_refused_naming_the_file_and_what_is_missing() {
    let env = Env::new(20);
    let nameless = br#"<?xml version="1.0"?>
<datafile>
  <header><version>1</version><homepage>No-Intro</homepage></header>
  <game name="Pong (USA)"><rom name="Pong (USA).a26" size="4" crc="d87f7e0c"/></game>
</datafile>
"#;

    let refused = env.store.import_dat_bytes(nameless, "nameless.dat", None);

    let message = refused.unwrap_err().to_string();
    assert!(
        message.contains("nameless.dat") && message.contains("<name>"),
        "{message}"
    );
    assert!(env.store.dat_revisions().unwrap().is_empty());
}

#[test]
fn a_stored_audit_counts_games_with_nothing_to_check_apart() {
    let env = Env::new(20);
    let dat = write_dat_version(
        &env.tmp.path().join("in"),
        "Test - System (1).dat",
        "20260101-000000",
        &[
            ("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")]),
            ("Device", vec![]),
        ],
    );
    env.store.import_dat(&dat, None).unwrap();
    env.add_set();
    let id = env.audit(None).id;

    let summary = &env.store.history("Test - System").unwrap()[0];

    assert_eq!(summary.games[&GameStatus::NothingToCheck], 1);
    assert_eq!(summary.games[&GameStatus::Missing], 1);
    let report = env.store.report(id).unwrap();
    let device = report.games.iter().find(|g| g.name == "Device").unwrap();
    assert_eq!(device.status, GameStatus::NothingToCheck);
}

#[test]
fn a_stored_audit_counts_the_games_with_nothing_to_check_it_found_files_of() {
    let env = Env::new(20);
    let dat = write_dat_version(
        &env.tmp.path().join("in"),
        "Test - System (1).dat",
        "20260101-000000",
        &[
            ("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")]),
            ("Device", vec![]),
            ("Extras (USA)", vec![rom("Extras (USA).bin", b"extras")]),
            ("Manual (USA)", vec![rom("Manual (USA).txt", b"manual")]),
        ],
    );
    let xml = std::fs::read_to_string(&dat).unwrap();
    let xml = xml
        .replace(
            r#"<rom name="Extras"#,
            r#"<rom optional="yes" name="Extras"#,
        )
        .replace(
            r#"<rom name="Manual"#,
            r#"<rom optional="yes" name="Manual"#,
        );
    std::fs::write(&dat, xml).unwrap();
    env.store.import_dat(&dat, None).unwrap();
    env.add_set();
    write_file(&env.set_dir().join("Pong (USA).a26"), b"pong");
    write_file(&env.set_dir().join("Extras (USA).bin"), b"extras");
    env.audit(None);

    let summary = &env.store.history("Test - System").unwrap()[0];

    assert_eq!(summary.games[&GameStatus::NothingToCheck], 3);
    assert_eq!(
        summary.nothing_to_check_found, 1,
        "Extras' file was found; Manual's and Device's weren't"
    );
}

/// A fixture cgroup folder and process status file, under `dir`, that the store reads its memory from.
struct MemoryFixture(stage_select_engine::memory::Files);

impl MemoryFixture {
    fn new(env: &Env) -> MemoryFixture {
        let files = stage_select_engine::memory::Files::under(&env.tmp.path().join("memory"));
        env.store.read_memory_from(files.clone());
        MemoryFixture(files)
    }

    /// The cgroup's figures: `anon` and `current` in MiB, and `max` as `memory.max` holds it.
    fn cgroup(&self, anon: u64, current: u64, max: &str) {
        self.cgroup_bytes(anon * MIB, current * MIB, max);
    }

    /// The cgroup's figures, `anon` and `current` in bytes.
    fn cgroup_bytes(&self, anon: u64, current: u64, max: &str) {
        let mib = MIB;
        let dir = &self.0.cgroup;
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("memory.current"), format!("{current}\n")).unwrap();
        std::fs::write(
            dir.join("memory.stat"),
            format!("anon {anon}\nfile {}\n", current - anon),
        )
        .unwrap();
        std::fs::write(dir.join("memory.peak"), format!("{}\n", 4096 * mib)).unwrap();
        std::fs::write(dir.join("memory.max"), format!("{max}\n")).unwrap();
    }

    /// The process's own figures, in kB.
    fn process(&self, anon_kib: u64, rss_kib: u64) {
        std::fs::create_dir_all(self.0.process_status.parent().unwrap()).unwrap();
        std::fs::write(
            &self.0.process_status,
            format!("Name:\tstage-select\nVmHWM:\t{rss_kib} kB\nVmRSS:\t{rss_kib} kB\nRssAnon:\t{anon_kib} kB\n"),
        )
        .unwrap();
    }
}

/// Queues an Audit of the Source Set and claims it, metered as the Service meters each Job it runs.
fn running_audit(env: &Env) -> i64 {
    let job = env
        .store
        .enqueue_audit(
            "Test - System",
            None,
            "Operator",
            WORKERS,
            AuditEvidence::Incremental,
        )
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
    env.store.meter().start(job.id, WORKERS);
    job.id
}

const MIB: u64 = 1 << 20;

/// Samples the Service's memory into each Running Job's peaks, then records the risen ones, as the Service's two
/// tasks do.
fn sample(env: &Env) -> Option<stage_select_api::ServiceMemory> {
    let memory = env.store.meter().sample_memory();
    env.store.record_peaks().unwrap();
    memory
}

#[test]
fn a_job_that_allocates_records_a_higher_anonymous_peak_than_one_that_doesnt_and_max_is_no_limit() {
    use stage_select_api::{JobMemory, MemoryLimit, MemorySource};
    let env = Env::new(20);
    env.add_dat_and_set();
    let memory = MemoryFixture::new(&env);

    // The first Job allocates while it runs, and gives it back before it ends.
    memory.cgroup(100, 500, "max");
    let allocates = running_audit(&env);
    sample(&env);
    memory.cgroup(300, 700, "max");
    let now = sample(&env).unwrap();
    assert_eq!(
        (now.anon_bytes, now.limit),
        (300 * MIB, Some(MemoryLimit::Max))
    );
    memory.cgroup(120, 520, "max");
    let allocated = env.store.run_audit_job(allocates, None).unwrap();
    assert_eq!(
        allocated.memory,
        Some(JobMemory {
            source: MemorySource::Cgroup,
            anon_peak_bytes: 300 * MIB,
            total_peak_bytes: 700 * MIB,
            limit: Some(MemoryLimit::Max),
        }),
        "its highest samples, and no limit"
    );

    // The second never samples while it runs: it is sampled as it ends.
    memory.cgroup(100, 500, "max");
    let steady = running_audit(&env);
    let steady = env.store.run_audit_job(steady, None).unwrap();
    assert_eq!(steady.memory.unwrap().anon_peak_bytes, 100 * MIB);
    assert!(allocated.memory.unwrap().anon_peak_bytes > steady.memory.unwrap().anon_peak_bytes);
}

#[test]
fn a_jobs_peaks_are_recorded_as_they_rise_so_that_a_job_a_stop_cut_off_keeps_them() {
    use stage_select_api::MemoryLimit;
    use stage_select_store::JobState;
    let env = Env::new(20);
    env.add_dat_and_set();
    let memory = MemoryFixture::new(&env);
    let limit = Some(MemoryLimit::Bytes(1024 * MIB));

    memory.cgroup(100, 400, "1073741824");
    let job = running_audit(&env);
    sample(&env);
    let recorded = |env: &Env| env.store.job(job).unwrap().memory.unwrap();
    assert_eq!(
        recorded(&env).anon_peak_bytes,
        100 * MIB,
        "recorded while it runs"
    );
    assert_eq!(recorded(&env).limit, limit);
    // A rise of under a mebibyte is sampled but not written; a rise of more is.
    memory.cgroup_bytes(100 * MIB + MIB - 1, 400 * MIB + MIB - 1, "1073741824");
    sample(&env);
    assert_eq!(recorded(&env).anon_peak_bytes, 100 * MIB);
    memory.cgroup(900, 1000, "1073741824");
    sample(&env);
    assert_eq!(recorded(&env).anon_peak_bytes, 900 * MIB);

    // The kernel stops the Service at its limit; started again, the Job keeps what it saw.
    let (_tmp, store) = env.reopen();
    let recovered = store.recover_jobs(WORKERS).unwrap();
    let interrupted = &recovered[0].job;
    assert_eq!(
        (interrupted.id, interrupted.state),
        (job, JobState::Interrupted)
    );
    let memory = interrupted.memory.unwrap();
    assert_eq!(
        (
            memory.anon_peak_bytes,
            memory.total_peak_bytes,
            memory.limit
        ),
        (900 * MIB, 1000 * MIB, limit)
    );
    assert_eq!(recovered[0].requeued.as_ref().unwrap().memory, None);
}

#[test]
fn with_no_cgroup_files_a_job_records_the_process_figures_and_with_neither_nothing() {
    use stage_select_api::MemorySource;
    let env = Env::new(20);
    env.add_dat_and_set();
    let memory = MemoryFixture::new(&env);

    let job = running_audit(&env);
    assert_eq!(sample(&env), None);
    let ended = env.store.run_audit_job(job, None).unwrap();
    assert_eq!(ended.state, stage_select_store::JobState::Succeeded);
    assert_eq!(ended.memory, None, "nothing to read, and nothing fails");

    memory.process(40960, 51200);
    let job = running_audit(&env);
    let now = sample(&env).unwrap();
    assert_eq!(
        (now.source, now.anon_bytes, now.total_bytes, now.limit),
        (MemorySource::Process, 40 * MIB, 50 * MIB, None)
    );
    let memory = env.store.run_audit_job(job, None).unwrap().memory.unwrap();
    assert_eq!(
        (memory.source, memory.anon_peak_bytes, memory.limit),
        (MemorySource::Process, 40 * MIB, None)
    );
}

#[test]
fn a_sample_reaches_a_jobs_peaks_while_the_store_writer_is_held_and_is_recorded_once_it_is_free() {
    let env = Env::new(20);
    env.add_dat_and_set();
    let memory = MemoryFixture::new(&env);
    memory.cgroup(100, 400, "max");
    let job = running_audit(&env);
    sample(&env);

    // A long write, as a large audit's, holds the writer while memory peaks.
    let mut held = database(&env.store);
    let tx = held
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    memory.cgroup(700, 900, "max");
    let now = env.store.meter().sample_memory().unwrap();
    assert_eq!(now.anon_bytes, 700 * MIB, "sampled without the store");
    memory.cgroup(150, 450, "max");
    env.store.meter().sample_memory().unwrap();
    assert_eq!(
        env.store
            .meter()
            .peaks_of(job)
            .unwrap()
            .memory
            .unwrap()
            .anon_peak_bytes,
        700 * MIB,
        "the peak that came and went is kept"
    );
    drop(tx);
    drop(held);

    env.store.record_peaks().unwrap();
    assert_eq!(
        env.store.job(job).unwrap().memory.unwrap().anon_peak_bytes,
        700 * MIB
    );
}

#[test]
fn a_limit_that_couldnt_be_read_is_recorded_as_unknown_not_as_none() {
    use stage_select_api::MemoryLimit;
    let env = Env::new(20);
    env.add_dat_and_set();
    let memory = MemoryFixture::new(&env);
    memory.cgroup(100, 400, "max");
    std::fs::remove_file(env.tmp.path().join("memory/cgroup/memory.max")).unwrap();
    let job = running_audit(&env);
    assert_eq!(sample(&env).unwrap().limit, Some(MemoryLimit::Unread));
    assert_eq!(
        env.store.job(job).unwrap().memory.unwrap().limit,
        Some(MemoryLimit::Unread)
    );
    let ended = env.store.run_audit_job(job, None).unwrap();
    assert_eq!(ended.memory.unwrap().limit, Some(MemoryLimit::Unread));
}

/// Saves 8 readers and 8 hash workers as the Operator's Ceilings, and `pace`.
fn eight_workers_at(env: &Env, pace: stage_select_api::settings::Pace) {
    use stage_select_api::settings::{CeilingsUpdate, HostCeilingsUpdate, SettingsUpdate};
    env.store
        .update_settings(
            &SettingsUpdate {
                pace: Some(pace),
                ceilings: Some(CeilingsUpdate {
                    host: HostCeilingsUpdate {
                        readers: Some(8.into()),
                        hashers: Some(8.into()),
                        ..HostCeilingsUpdate::default()
                    },
                    ..CeilingsUpdate::default()
                }),
                ..SettingsUpdate::default()
            },
            "Operator",
        )
        .unwrap();
}

#[test]
fn a_job_at_the_gentle_pace_records_at_most_its_share_at_work_and_its_ceilings_as_before() {
    let env = Env::new(20);
    env.add_dat_and_set();
    for i in 0..20u8 {
        std::fs::write(env.set_dir().join(format!("{i}.bin")), vec![i; 4096]).unwrap();
    }
    eight_workers_at(&env, stage_select_api::settings::Pace::Gentle);
    let ceilings = env.store.job_workers();
    let job = env
        .store
        .enqueue_audit(
            "Test - System",
            None,
            "Operator",
            ceilings,
            AuditEvidence::Full,
        )
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
    env.store.meter().start(job.id, ceilings);
    assert_eq!(env.store.job(job.id).unwrap().most_at_work, None);

    let ended = env.store.run_audit_job(job.id, None).unwrap();

    assert_eq!(
        ended.workers,
        stage_select_api::Workers {
            readers: 8,
            hashers: 8
        }
    );
    // A quarter of 8.
    let most = ended.most_at_work.unwrap();
    assert!((1..=2).contains(&most.readers), "{most:?}");
    assert!((1..=2).contains(&most.hashers), "{most:?}");
}

#[test]
fn the_most_workers_at_work_are_recorded_as_they_rise_so_that_a_job_a_stop_cut_off_keeps_them() {
    let env = Env::new(20);
    env.add_dat_and_set();
    // Where the Service can't read its memory, its workers are recorded alone.
    let _unreadable = MemoryFixture::new(&env);
    let job = running_audit(&env);
    let meter = env.store.meter().job(job);
    let recorded = |env: &Env| {
        env.store.record_peaks().unwrap();
        let job = env.store.job(job).unwrap();
        assert_eq!(job.memory, None);
        job.most_at_work.map(|w| (w.readers, w.hashers))
    };
    assert_eq!(recorded(&env), None);
    drop((meter.reading(), meter.reading()));
    assert_eq!(recorded(&env), Some((2, 0)));
    // The pace raised, more work at once, and are done before anything looks.
    drop((meter.reading(), meter.reading(), meter.reading()));
    drop(meter.hashing());
    assert_eq!(recorded(&env), Some((3, 1)));

    let (_tmp, store) = env.reopen();
    let recovered = store.recover_jobs(WORKERS).unwrap();
    assert_eq!(recovered[0].job.id, job);
    assert_eq!(
        recovered[0].job.most_at_work,
        Some(stage_select_api::Workers {
            readers: 3,
            hashers: 1
        })
    );
}

/// A full Audit's Entries streamed at a client's pace, as its report downloads, hold none of the reader connections the
/// store lends (#546): with as many streams stalled as it lends, by clients that stopped reading, another read still
/// reads.
#[test]
fn entries_streamed_to_stalled_clients_leave_every_other_read_reading() {
    // As many as the store lends.
    const STALLED: usize = 8;
    let env = Env::new(1);
    env.import(1);
    env.add_set();
    write_file(&env.set_dir().join("Pong (USA).a26"), b"pong");
    let audit = env.audit(None).id;
    let store = &env.store;
    let released = (std::sync::Mutex::new(false), std::sync::Condvar::new());
    let (streaming, streams) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        for _ in 0..STALLED {
            let streaming = streaming.clone();
            let released = &released;
            s.spawn(move || {
                store
                    .for_each_entry(audit, |_| {
                        streaming.send(()).unwrap();
                        let (lock, changed) = released;
                        let mut go = lock.lock().unwrap();
                        while !*go {
                            go = changed.wait(go).unwrap();
                        }
                        true
                    })
                    .unwrap()
            });
        }
        for _ in 0..STALLED {
            streams
                .recv_timeout(std::time::Duration::from_secs(60))
                .expect("every stream started");
        }
        let (done, read) = std::sync::mpsc::channel();
        s.spawn(move || {
            done.send(store.history("Test - System").unwrap().len())
                .unwrap()
        });
        // The deadline only guards against a hang: the read waits for a stream to end if they hold every reader.
        let read = read.recv_timeout(std::time::Duration::from_secs(60));
        *released.0.lock().unwrap() = true;
        released.1.notify_all();
        assert_eq!(read, Ok(1), "a read waited on the stalled streams");
    });
}
