//! Carrying a file into a folder that no rename reaches, on another filesystem (ADR 0023): a Placed Game's file a
//! repair keeps aside into its Source Set's kept files, or a file a repair wrote put in place in the Library Folder
//! holding its Game. Builds that place Games carry them the same way, and delete the Source Set's files a Game was
//! converted from, or that a file built from them stands in for, as [`dispose_as`].
//!
//! The copy is made under a staged name recorded first, hashing the original as it passes through, while it holds
//! still; read back, and checked against that SHA-256, or, where the kernel copied it, taken as the original's; and
//! published by a rename that never replaces anything. Only then is the original deleted, under the trusted-stamp rule
//! (ADR 0010): moved into its folder's private `.deleting` area under a slot recorded first, and deleted there only
//! while it still has the change time read through the descriptor held across that rename, and that SHA-256, and while
//! the published copy, held open throughout, is still the copy at its name and still reads as that SHA-256. Otherwise
//! it is put back where it was and left. Each step is recorded through [`Intents`] before it is taken, so a stop
//! resumes from where it was.
//!
//! Each side is read once (ADR 0024): the descriptors the copy read the original and its copy through, held to the
//! end ([`Carried`]), stand in for reading either again while they hold still. A stop loses them, and recovery hashes
//! both again.

use std::fs::File;
use std::io;

use rustix::fs::{FileType, Stat};
use sha2::{Digest, Sha256};
use stage_select_api::build::FileStat;
use stage_select_engine::hex;
use stage_select_engine::meter::{Tally, copy_chunked_seen};

use crate::builds::{sha256_of, still_sha256};
use crate::folder_dir::{
    FolderDir, Identity, create_staged, ctime_ns, file_stat, remove_stage, staged_for, staged_name,
};
use crate::kept::unique;
use crate::{Error, Result};

/// The file carried.
pub(crate) struct Original<'a> {
    /// The folder it is in, and its name there.
    pub dir: &'a FolderDir,
    pub name: &'a str,
    /// How it is named to you.
    pub label: &'a str,
    /// The file it must still be: its identity, size and modification time, and its change time when that is known.
    pub id: Identity,
    pub file: FileStat,
    pub ctime: Option<i128>,
    /// What it must read as, when that is known already: a file Stage Select wrote.
    pub sha256: Option<&'a str>,
    /// Its folder's private `.deleting` area, on its filesystem.
    pub deleting: &'a FolderDir,
    /// Where what is read of it is counted.
    pub tally: &'a Tally,
}

/// Where it is carried.
pub(crate) struct Dest<'a> {
    /// The folder Stage Select manages that the copy is staged in, on the destination's filesystem.
    pub root: &'a FolderDir,
    /// The folder it is put in, and its name there.
    pub dir: &'a FolderDir,
    pub name: &'a str,
    /// Its path relative to `root`, when it is a file below it: the copy is then staged on the mount it goes onto
    /// ([`staged_for`]). Without it, the copy is staged in `root`'s own private folder.
    pub rel: Option<&'a str>,
    /// Where what is written of it, and read back, is counted.
    pub tally: &'a Tally,
}

/// What a carry has recorded of itself, each part before what it records is done.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Intent {
    /// The name the copy is staged under, in [`Dest::root`], and its identity once it is made.
    pub staged: Option<String>,
    pub staged_id: Option<Identity>,
    /// The SHA-256 the original was read as, and its copy read back as, before the copy was published.
    pub sha256: Option<String>,
    /// The original's slot in its folder's `.deleting` area, and its change time once moved there, read through the
    /// descriptor held across the rename.
    pub slot: Option<String>,
    pub moved_ctime: Option<i128>,
}

/// Where a carry records its [`Intent`], durably.
pub(crate) trait Intents {
    fn load(&self) -> Result<Intent>;
    fn save(&self, intent: &Intent) -> Result<()>;
    /// Called once the original's slot is recorded, just before it is moved there: a point a test can change it at.
    fn setting_aside(&self) {}
    /// Called once the original is moved into its `.deleting` slot, before its change time there is recorded: a point a
    /// test can stop at.
    fn moved(&self) {}
    /// Called once the original is set aside to delete and read back, just before its published copy is checked a
    /// last time: a point a test can change the copy at.
    fn verifying(&self) {}
    /// Called once the published copy is read back as recorded, with its stat as held for that read: the content of
    /// the file it stats, whose change time held still across the read.
    fn verified(&self, _now: &Stat) {}
    /// The stat the published copy was held with when this change last read it back as recorded, if it did: while it
    /// still has that stat, it is not read again.
    fn read_back(&self) -> Option<Stat> {
        None
    }
    /// Whether the folder the copy was published in is still the one at its registered path, checked last, once the
    /// copy holds: why not, otherwise, and the original is then not deleted.
    fn in_place(&self) -> Result<std::result::Result<(), String>> {
        Ok(Ok(()))
    }
    /// Takes the original, set aside in `slot` of its `.deleting` folder and not proven unchanged, somewhere other
    /// than back where it was, saying where; `None` puts it back. `Err` leaves it in its slot, recorded, for recovery.
    fn keep_instead(
        &self,
        _o: &Original,
        _slot: &str,
        _why: &str,
    ) -> Result<Option<std::result::Result<String, String>>> {
        Ok(None)
    }
}

fn io_err(e: io::Error) -> Error {
    Error::Io(e.to_string())
}

fn is_file(st: &Stat, id: Identity) -> bool {
    FolderDir::kind(st) == FileType::RegularFile && Identity::of(st) == id
}

/// Whether `a` and `b` are the same file with the same stamps: identity, size, modification time and change time.
fn same_stamp(a: &Stat, b: &Stat) -> bool {
    Identity::of(a) == Identity::of(b) && file_stat(a) == file_stat(b) && ctime_ns(a) == ctime_ns(b)
}

/// A copy [`copy`] published, and what this change holds of it and of its original, so that neither is read again
/// while they hold still (ADR 0024).
pub(crate) struct Carried {
    /// The published copy, as statted at its name.
    pub st: Stat,
    /// The original, held open through the descriptor it was copied from, with its stat, which held still across the
    /// copy: while that descriptor still shows it, it is the file the copy was made of. `None` once a stop came between.
    original: Option<(File, Stat)>,
    /// The copy's stat through the descriptor that wrote it and read it back, read straight after the rename that
    /// published it: while the published copy still has it, it reads as the copy read back. `None` once a stop came
    /// between, or when it changed between that read and the rename.
    pub read_back: Option<Stat>,
}

impl Carried {
    /// A copy published before a stop, held of nothing.
    fn found(st: Stat) -> Carried {
        Carried {
            st,
            original: None,
            read_back: None,
        }
    }
}

/// Copies `o` to `d` and publishes the copy, leaving `o` where it is. Returns the published copy, as it is, with what
/// this change holds of it and of `o`; or why nothing was published, with nothing of the copy left behind.
///
/// `o` is read once, as it is copied, and the copy once, read back: where every byte passed through this process, what
/// was read of `o` must hash as what the copy read back; where the kernel copied some, `copy_file_range`, the copy
/// read back stands for `o` too, which held still across the copy.
pub(crate) fn copy(
    o: &Original,
    d: &Dest,
    intents: &dyn Intents,
) -> Result<std::result::Result<Carried, String>> {
    let mut intent = intents.load()?;
    // Published before a stop: the copy recorded, checked, is at its name.
    if let (Some(id), Some(_)) = (intent.staged_id, &intent.sha256)
        && let Some(st) = d.dir.stat(d.name).map_err(io_err)?
        && is_file(&st, id)
    {
        // The folder it was staged in, emptied by the rename, a stop may have left.
        if let Some(staged) = &intent.staged {
            remove_stage(d.root, staged);
        }
        return Ok(Ok(Carried::found(st)));
    }
    // A copy a stop left unpublished is removed, only while it is the file recorded, and made again.
    if let Some(staged) = &intent.staged {
        match (d.root.stat(staged).map_err(io_err)?, intent.staged_id) {
            (None, _) => {}
            (Some(st), Some(id)) if is_file(&st, id) => {
                d.root.unlink(staged).map_err(io_err)?;
                d.root.sync_holding(staged).map_err(io_err)?;
                remove_stage(d.root, staged);
            }
            (Some(_), _) => {
                return Ok(Err(format!(
                    "{}/{staged} is not the copy Stage Select was making of {}; it was left as it is",
                    d.root.path().display(),
                    o.label
                )));
            }
        }
    }
    let leaf = d.name.rsplit('/').next().unwrap_or(d.name);
    let staged = match d.rel {
        Some(rel) => staged_for(d.root, rel),
        None => staged_name(leaf),
    };
    intent = Intent {
        staged: Some(staged.clone()),
        ..Intent::default()
    };
    intents.save(&intent)?;
    let out = match create_staged(d.root, &staged) {
        Ok(out) => out,
        Err(e) => {
            remove_stage(d.root, &staged);
            intents.save(&Intent::default())?;
            return Ok(Err(format!("{} could not be copied: {e}", o.label)));
        }
    };
    let id = Identity::of_fd(&out).map_err(io_err)?;
    intent.staged_id = Some(id);
    intents.save(&intent)?;
    // What was read of the original and of the copy: the SHA-256 they read as, the original held open with its stat
    // across the copy, and the copy's stat across its read back.
    type Checked = (String, File, Stat, Stat);
    let checked = (|| -> Result<std::result::Result<Checked, String>> {
        let src = match o.dir.open_file(o.name) {
            Ok(src) => src,
            Err(e) => return Ok(Err(format!("{} could not be read: {e}", o.label))),
        };
        let st = rustix::fs::fstat(&src).map_err(|e| io_err(e.into()))?;
        let ctime = o.ctime.unwrap_or(ctime_ns(&st));
        if Identity::of(&st) != o.id || file_stat(&st) != o.file || ctime_ns(&st) != ctime {
            return Ok(Err(format!("{} changed since the plan was made", o.label)));
        }
        let mut hasher = Sha256::new();
        let all = match copy_chunked_seen(&src, o.tally, &out, d.tally, &mut |b| hasher.update(b)) {
            Ok((_, all)) => all,
            Err(e) => return Ok(Err(format!("{} could not be copied: {e}", o.label))),
        };
        out.sync_all().map_err(io_err)?;
        let original = match (all, o.sha256) {
            (true, _) => Some(hex(&hasher.finalize())),
            // Copied in the kernel, past this process, with nothing it must read as: read once, through the
            // descriptor it was copied from, so that a copy the kernel got wrong is never taken for it.
            (false, None) => Some(sha256_of(&src, o.tally).map_err(io_err)?.0),
            (false, Some(_)) => None,
        };
        if !same_stamp(&rustix::fs::fstat(&src).map_err(|e| io_err(e.into()))?, &st) {
            return Ok(Err(format!("{} changed while it was copied", o.label)));
        }
        let before = rustix::fs::fstat(&out).map_err(|e| io_err(e.into()))?;
        let (copied, _) = sha256_of(&out, d.tally).map_err(io_err)?;
        let back = rustix::fs::fstat(&out).map_err(|e| io_err(e.into()))?;
        if !same_stamp(&before, &back) {
            return Ok(Err(format!(
                "the copy of {} changed while it was read back",
                o.label
            )));
        }
        // Copied in the kernel, a file Stage Select wrote reads as its copy read back, which must be what it wrote.
        let sha = original.unwrap_or_else(|| copied.clone());
        if o.sha256.is_some_and(|want| want != sha) {
            return Ok(Err(format!(
                "{} no longer reads as the file Stage Select wrote",
                o.label
            )));
        }
        if copied != sha {
            return Ok(Err(format!(
                "the copy of {} didn't read back as it",
                o.label
            )));
        }
        Ok(Ok((sha, src, st, back)))
    })()?;
    let discard = |why: String| -> Result<std::result::Result<Carried, String>> {
        if let Some(st) = d.root.stat(&staged).map_err(io_err)?
            && is_file(&st, id)
        {
            d.root.unlink(&staged).map_err(io_err)?;
            d.root.sync_holding(&staged).map_err(io_err)?;
        }
        remove_stage(d.root, &staged);
        intents.save(&Intent::default())?;
        Ok(Err(why))
    };
    let (sha, src, src_st, back) = match checked {
        Ok(checked) => checked,
        Err(why) => return discard(why),
    };
    intent.sha256 = Some(sha);
    intents.save(&intent)?;
    d.root.sync_holding(&staged).map_err(io_err)?;
    let _pin = d.root.pin(&staged, id);
    // Unchanged since it was read back, just before the rename: its change time just after it is then the stamp it
    // reads as recorded by, through the descriptor held across it.
    let steady = same_stamp(
        &rustix::fs::fstat(&out).map_err(|e| io_err(e.into()))?,
        &back,
    );
    if let Err(e) = d.root.rename_new(&staged, d.dir, d.name) {
        return discard(format!(
            "the copy of {} could not be put in place: {e}",
            o.label
        ));
    }
    let published = rustix::fs::fstat(&out).map_err(|e| io_err(e.into()))?;
    let read_back =
        (steady && Identity::of(&published) == id && file_stat(&published) == file_stat(&back))
            .then_some(published);
    d.dir.sync().map_err(io_err)?;
    d.root.sync_holding(&staged).map_err(io_err)?;
    remove_stage(d.root, &staged);
    match d.dir.stat(d.name).map_err(io_err)? {
        Some(st) if is_file(&st, id) => Ok(Ok(Carried {
            st,
            original: Some((src, src_st)),
            read_back,
        })),
        _ => Ok(Err(format!(
            "what is in place of the copy of {} is not the copy Stage Select made",
            o.label
        ))),
    }
}

/// A published copy, opened without following a symlink and held, with its stat as it was opened: what is checked
/// once more, last, before the original it stands in for is deleted; read again unless this change read it already
/// with the stat it still has ([`Held::still_since`]). A carry's ([`dispose`]) and an Ingest Folder move's alike.
pub(crate) struct Held {
    file: File,
    st: Stat,
}

impl Held {
    /// Opens `name` in `dir`, while it is the file `id`, to hold it. Returns why not.
    pub(crate) fn open(
        dir: &FolderDir,
        name: &str,
        id: Identity,
    ) -> Result<std::result::Result<Held, String>> {
        let file = match dir.open_file(name) {
            Ok(file) => file,
            Err(e) => return Ok(Err(format!("its copy can't be read ({e})"))),
        };
        let st = rustix::fs::fstat(&file).map_err(|e| io_err(e.into()))?;
        if Identity::of(&st) != id {
            return Ok(Err(
                "what is in place of its copy is not the copy Stage Select made".into(),
            ));
        }
        Ok(Ok(Held { file, st }))
    }

    /// The file's stat as it was opened.
    pub(crate) fn stat(&self) -> &Stat {
        &self.st
    }

    /// Whether this is still the file at `name` in `dir`, unchanged since it was opened, and reads, through its own
    /// descriptor, as the SHA-256 `sha` recorded, counted to `tally`. Returns why not.
    ///
    /// Checked as the last step before an original is deleted. A change to the copy after this check can't be stopped
    /// by any lock; it is as any later change to a kept or placed file, which the next audit or check finds.
    pub(crate) fn still(
        &self,
        dir: &FolderDir,
        name: &str,
        sha: &str,
        tally: &Tally,
    ) -> Result<std::result::Result<(), String>> {
        Ok(self.still_since(dir, name, sha, tally, None)?.map(|_| ()))
    }

    /// As [`Held::still`], but not read again while it still has `read`, the stat it was held with when this change
    /// last read it as `sha`: the same identity, size, modification time and change time (ADR 0010). One read proves
    /// it for every original it stands in for. Returns the stat it is proven to read as `sha` with: `read`, or the
    /// stat it was opened with, which held still across the read.
    pub(crate) fn still_since(
        &self,
        dir: &FolderDir,
        name: &str,
        sha: &str,
        tally: &Tally,
        read: Option<&Stat>,
    ) -> Result<std::result::Result<Stat, String>> {
        match dir.stat(name).map_err(io_err)? {
            Some(st) if is_file(&st, Identity::of(&self.st)) => {}
            _ => {
                return Ok(Err(
                    "what is in place of its copy is not the copy Stage Select made".into(),
                ));
            }
        }
        let now = rustix::fs::fstat(&self.file).map_err(|e| io_err(e.into()))?;
        if file_stat(&now) != file_stat(&self.st) {
            return Ok(Err("its copy changed since it was published".into()));
        }
        if let Some(read) = read
            && Identity::of(read) == Identity::of(&now)
            && file_stat(read) == file_stat(&now)
            && ctime_ns(read) == ctime_ns(&now)
        {
            return Ok(Ok(*read));
        }
        Ok(
            match still_sha256(&self.file, ctime_ns(&self.st), tally).map_err(io_err)? {
                Some(read) if read == sha => Ok(self.st),
                _ => Err("its copy changed since it was published".into()),
            },
        )
    }
}

/// Opens the copy [`copy`] published as `d`, while it is the copy it made, to hold it. Returns why not.
fn open_published(d: &Dest, intent: &Intent) -> Result<std::result::Result<Held, String>> {
    match intent.staged_id {
        Some(id) => Held::open(d.dir, d.name, id),
        None => Ok(Err("no copy of it is recorded".into())),
    }
}

/// Whether `held` is still the copy at `d`'s name, as [`Held::still_since`], reading as `sha`: read again only when
/// `intents` has not read it back already as it still is, nor has `carried`, the copy this change made, reading as
/// `sha`. Returns the stat it is proven with.
fn still_holds(
    d: &Dest,
    intents: &dyn Intents,
    held: &Held,
    sha: &str,
    carried: Option<&Stat>,
) -> Result<std::result::Result<Stat, String>> {
    let read = intents.read_back().or(carried.copied());
    held.still_since(d.dir, d.name, sha, d.tally, read.as_ref())
}

/// The stat the copy this change made, `carried`, was read back with, while it reads as `sha`, the file it must read
/// as now: the SHA-256 it was copied as, `copied`.
fn read_back_as<'a>(carried: Option<&'a Carried>, sha: &str, copied: &str) -> Option<&'a Stat> {
    carried
        .and_then(|c| c.read_back.as_ref())
        .filter(|_| sha == copied)
}

/// Whether the copy [`copy`] published as `d` is still the copy it made, reading as the SHA-256 recorded: so that a
/// copy changed since it was published, before a stop or after, never stands in for the original. Returns why not.
/// `carried`, the copy this change made, is not read again while it holds still.
pub(crate) fn published_holds(
    d: &Dest,
    intents: &dyn Intents,
    carried: Option<&Carried>,
) -> Result<std::result::Result<(), String>> {
    published_holds_as(d, intents, None, carried)
}

/// As [`published_holds`], for a published file that reads as `published`, when it is not a copy of the original
/// but converted from it.
fn published_holds_as(
    d: &Dest,
    intents: &dyn Intents,
    published: Option<&str>,
    carried: Option<&Carried>,
) -> Result<std::result::Result<(), String>> {
    let intent = intents.load()?;
    let Some(sha) = &intent.sha256 else {
        return Ok(Err("no copy of it is recorded".into()));
    };
    let want = published.unwrap_or(sha);
    Ok(match open_published(d, &intent)? {
        Ok(held) => {
            still_holds(d, intents, &held, want, read_back_as(carried, want, sha))?.map(|proven| {
                intents.verified(&proven);
            })
        }
        Err(why) => Err(why),
    })
}

/// Deletes `o` once [`copy`] published its copy as `d`: only while `o` is still exactly what was copied, read through
/// the descriptor held as it is moved to be deleted, and then, last, that copy, held open from before `o` is moved,
/// still holds ([`still_holds`]). Otherwise it is put back, and the reason it was left is returned.
///
/// `carried`, what [`copy`] held of `o` and its copy in this change, proves both by their stamps with nothing read
/// again, while they hold still (ADR 0024): `o` by the descriptor it was copied through, its change time just before
/// the rename into `.deleting` the one it held across the copy, and just before its deletion the one read through that
/// descriptor after the rename. Without it, as after a stop, both are hashed again.
pub(crate) fn dispose(
    o: &Original,
    d: &Dest,
    intents: &dyn Intents,
    carried: Option<&Carried>,
) -> Result<std::result::Result<(), String>> {
    dispose_as(o, d, intents, None, carried)
}

/// As [`dispose`], for an original that `d`, published as the file [`Intent::staged_id`] names, stands in for though it
/// is not a copy of it: a file converted from it, or built from the same ROMs, which reads as `published`. `o` must
/// still read as [`Intent::sha256`], and `d` as `published`, for `o` to be deleted.
pub(crate) fn dispose_as(
    o: &Original,
    d: &Dest,
    intents: &dyn Intents,
    published: Option<&str>,
    carried: Option<&Carried>,
) -> Result<std::result::Result<(), String>> {
    let mut intent = intents.load()?;
    let Some(sha) = intent.sha256.clone() else {
        return Ok(Err(format!(
            "{} has no copy recorded, so it was left as it is",
            o.label
        )));
    };
    // Held from before the original is touched until it is deleted, so that the copy checked last is the one held.
    let held = open_published(d, &intent)?;
    // The original, held since it was copied, unchanged until just before this call moved it to be deleted.
    let mut trusted: Option<&(File, Stat)> = None;
    let unslot = |intent: &mut Intent| -> Result<()> {
        intent.slot = None;
        intent.moved_ctime = None;
        intents.save(intent)
    };
    let slot = match intent.slot.clone() {
        Some(slot) => slot,
        None => {
            match o.dir.stat(o.name).map_err(io_err)? {
                // Gone already, by another hand: nothing is left to delete, while its copy holds.
                None => {
                    return Ok(published_holds_as(d, intents, published, carried)?
                        .map_err(|why| format!("{} is gone, and {why}", o.label)));
                }
                Some(_) if let Err(why) = &held => {
                    return Ok(Err(format!(
                        "{} was not deleted, since {why}, so it was left as it is",
                        o.label
                    )));
                }
                Some(st) if is_file(&st, o.id) && file_stat(&st) == o.file => {}
                Some(_) => {
                    return Ok(Err(format!(
                        "{} changed after it was copied, so it was left as it is",
                        o.label
                    )));
                }
            }
            // The descriptor the copy read it through, while it still shows it as it held across the copy.
            trusted = carried
                .and_then(|c| c.original.as_ref())
                .filter(|(file, st)| {
                    Identity::of(st) == o.id
                        && file_stat(st) == o.file
                        && rustix::fs::fstat(file).is_ok_and(|now| same_stamp(&now, st))
                });
            let slot = format!("carried-{}", unique());
            intent.slot = Some(slot.clone());
            intent.moved_ctime = None;
            intents.save(&intent)?;
            let pin = o.dir.pin(o.name, o.id);
            if pin.is_none() {
                unslot(&mut intent)?;
                return Ok(Err(format!(
                    "{} changed after it was copied, so it was left as it is",
                    o.label
                )));
            }
            intents.setting_aside();
            // Checked again just before the rename, whose own change time would hide a write before it: otherwise it is
            // read again in its slot.
            trusted = trusted
                .filter(|(file, st)| rustix::fs::fstat(file).is_ok_and(|now| same_stamp(&now, st)));
            if let Err(e) = o.dir.rename_new(o.name, o.deleting, &slot) {
                unslot(&mut intent)?;
                return Ok(Err(format!(
                    "{} could not be set aside to delete ({e}), so it was left as it is",
                    o.label
                )));
            }
            intents.moved();
            // Its change time, which the rename moved, read through the descriptor held across it.
            if let Some(held) = &pin {
                let moved = rustix::fs::fstat(held).map_err(|e| io_err(e.into()))?;
                if Identity::of(&moved) == o.id {
                    intent.moved_ctime = Some(ctime_ns(&moved));
                    intents.save(&intent)?;
                }
            }
            slot
        }
    };
    // Whether this call or one before a stop moved it, both folders are synced before it is deleted.
    o.dir.sync().map_err(io_err)?;
    o.deleting.sync().map_err(io_err)?;
    let Some(st) = o.deleting.stat(&slot).map_err(io_err)? else {
        // Deleted before a stop; or never moved, when it is still where it was.
        let still = o
            .dir
            .stat(o.name)
            .map_err(io_err)?
            .is_some_and(|st| is_file(&st, o.id));
        unslot(&mut intent)?;
        return match still {
            true => dispose_as(o, d, intents, published, carried),
            false => Ok(Ok(())),
        };
    };
    let unchanged = match intent.moved_ctime {
        // Proven by the descriptor held since the copy: still the file in the slot, with the change time the rename
        // gave it, nothing is read again.
        Some(ctime)
            if is_file(&st, o.id)
                && let Some((file, _)) = trusted
                && rustix::fs::fstat(file).is_ok_and(|now| {
                    Identity::of(&now) == o.id
                        && file_stat(&now) == o.file
                        && ctime_ns(&now) == ctime
                }) =>
        {
            true
        }
        Some(ctime) if is_file(&st, o.id) => {
            let file = o.deleting.open_file(&slot).map_err(io_err)?;
            let held = rustix::fs::fstat(&file).map_err(|e| io_err(e.into()))?;
            Identity::of(&held) == o.id
                && file_stat(&held) == o.file
                && still_sha256(&file, ctime, o.tally)
                    .map_err(io_err)?
                    .is_some_and(|read| read == sha)
        }
        _ => false,
    };
    // Deleted only while its copy holds: checked last, through the descriptor held since before the original was
    // moved, once nothing but the unlink is left. A change to the copy after this check can't be stopped by any lock;
    // it is as any later change to a kept or placed file, which the next audit or check finds.
    let holds = match (&held, unchanged) {
        (Ok(held), true) => {
            intents.verifying();
            let want = published.unwrap_or(&sha);
            match still_holds(d, intents, held, want, read_back_as(carried, want, &sha))? {
                Ok(proven) => {
                    intents.verified(&proven);
                    intents.in_place()?
                }
                Err(why) => Err(why),
            }
        }
        (Ok(_), false) => Ok(()),
        (Err(why), _) => Err(why.clone()),
    };
    if unchanged && holds.is_ok() {
        o.deleting.unlink(&slot).map_err(io_err)?;
        o.deleting.sync().map_err(io_err)?;
        unslot(&mut intent)?;
        return Ok(Ok(()));
    }
    // Never deleted unproven: kept, or put back where it was.
    let why = match holds {
        Err(why) => format!("{} was not deleted, since {why}", o.label),
        Ok(()) => format!(
            "{} could not be confirmed unchanged once it was set aside to delete",
            o.label
        ),
    };
    if let Some(kept) = intents.keep_instead(o, &slot, &why)? {
        return match kept {
            Ok(kept) => {
                unslot(&mut intent)?;
                Ok(Err(format!("{why}, so it was {kept}")))
            }
            Err(e) => Ok(Err(format!(
                "{why}, and could not be kept ({e}); it was left at .stage-select/retained/.deleting/{slot}"
            ))),
        };
    }
    match o.deleting.rename_new(&slot, o.dir, o.name) {
        Ok(()) => {
            o.deleting.sync().map_err(io_err)?;
            o.dir.sync().map_err(io_err)?;
            unslot(&mut intent)?;
            Ok(Err(format!("{why}, so it was put back and left as it is")))
        }
        Err(e) => Ok(Err(format!(
            "{why}, and could not be put back ({e}); it was left at .stage-select/retained/.deleting/{slot}"
        ))),
    }
}
