//! What a 7z holds at the archive gate. Refusing one over the dictionary limit allocates nothing for its dictionary:
//! the most memory held while it is refused stays small, and the same for a dictionary twice as large. Decoding one at
//! the default limit holds its dictionary and at most the rest the memory rule's archive term counts (docs/memory.md):
//! these tests fail above the figures it gives. A test binary of its own, so that its counting allocator sees no other
//! test binary's allocations. Its tests take [`ONE_AT_A_TIME`], so that none sees another's.

#[path = "common/sevenz.rs"]
mod sevenz_fixtures;

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use sevenz_fixtures::*;
use stage_select_api::settings::DEFAULT_MAX_DICTIONARY_MIB;
use stage_select_engine::build::{Probed, ZipLimits};
use stage_select_engine::sevenz::{self, Decoding, Gate};

struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let held = HELD.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
            PEAK.fetch_max(held, Ordering::SeqCst);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        HELD.fetch_sub(layout.size(), Ordering::SeqCst);
    }

    /// Counted as the block growing or shrinking where it lies, not as a new block beside the old one: the Service's
    /// allocator, musl's, moves a large block's pages with `mremap` rather than copying them, so a dictionary window
    /// that doubles as it fills holds its new size alone, never the old beside it.
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if !new.is_null() {
            if new_size >= layout.size() {
                let grown = new_size - layout.size();
                let held = HELD.fetch_add(grown, Ordering::SeqCst) + grown;
                PEAK.fetch_max(held, Ordering::SeqCst);
            } else {
                HELD.fetch_sub(layout.size() - new_size, Ordering::SeqCst);
            }
        }
        new
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The counters are global, so a test measuring them must be the only one allocating: each test holds this while it
/// runs. Counting per thread would miss what the archive's reads allocate on other threads.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Held for a test's whole run; a test that failed while holding it does not fail the others.
fn alone() -> MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The most bytes held at once, above those held before, while `path` is refused under a 1 MiB limit, for a reason
/// starting `why`.
fn peak_while_refused_for(path: &Path, why: &str) -> usize {
    let file = File::open(path).unwrap();
    let gate = Gate::new(1);
    let decoding = Decoding {
        gate: &gate,
        max_dictionary_mib: 1,
        read: &Default::default(),
    };
    let before = HELD.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    let probed = sevenz::probe(&file, &ZipLimits::default(), &decoding).unwrap();
    let peak = PEAK.load(Ordering::SeqCst) - before;
    assert!(
        matches!(&probed, Probed::Refused(refused) if refused.starts_with(why)),
        "{probed:?}"
    );
    peak
}

fn peak_while_refused(path: &Path) -> usize {
    peak_while_refused_for(path, "this 7z needs a ")
}

#[test]
fn peak_memory_does_not_grow_with_a_refused_archives_dictionary() {
    let _alone = alone();
    let dir = tempfile::tempdir().unwrap();
    let packed = vec![0; 4096];
    let mut peaks = Vec::new();
    // 768 MiB, then 1.5 GiB.
    for (prop, name) in [(35, "768.7z"), (LZMA2_1536_MIB, "1536.7z")] {
        let path = dir.path().join(name);
        crafted_7z(&path, &[0x21], &[prop], "Game.bin", &packed, 1 << 30);
        peaks.push(peak_while_refused(&path));
    }

    for peak in &peaks {
        assert!(*peak < 1 << 20, "{peak} bytes held while refusing");
    }
    assert!(peaks[1] <= peaks[0] + (64 << 10), "{peaks:?}");
}

/// A header may list no more entries than a game's archive is read with: one listing millions, plain or encoded, is
/// refused once its count is read, before any entry is allocated. Without that, a few MiB of header would allocate
/// hundreds of MiB of entries.
#[test]
fn a_header_listing_millions_of_entries_is_refused_before_they_are_allocated() {
    let _alone = alone();
    let dir = tempfile::tempdir().unwrap();
    let header = header_of_many_files(3_000_000);
    let plain = dir.path().join("plain.7z");
    assemble(&plain, &[], &header);
    let encoded = dir.path().join("encoded.7z");
    encoded_7z(&encoded, &[], &header);
    assert!(has_encoded_header(&encoded));
    let why = "it lists 3000000 entries, more than the 4096 a game's archive is read with";

    let plain_peak = peak_while_refused_for(&plain, why);
    let encoded_peak = peak_while_refused_for(&encoded, why);

    // The header itself, and for the encoded one the 1 MiB dictionary it is decoded with.
    assert!(
        plain_peak < header.len() + (1 << 20),
        "{plain_peak} bytes held"
    );
    assert!(
        encoded_peak < header.len() + (4 << 20),
        "{encoded_peak} bytes held"
    );
}

/// A header larger than any game's archive needs is refused from the size the archive's start declares, unread.
#[test]
fn a_header_too_large_to_be_a_games_is_refused_unread() {
    let _alone = alone();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.7z");
    assemble(&path, &[], &header_of_many_files(9 << 20));

    let peak = peak_while_refused_for(
        &path,
        "its header is 10 MiB, more than the 8 MiB a 7z's header is read to",
    );

    assert!(peak < 64 << 10, "{peak} bytes held");
}

const MIB: usize = 1 << 20;
/// The default largest dictionary, which each archive below declares and decodes past.
const DICTIONARY: usize = DEFAULT_MAX_DICTIONARY_MIB as usize * MIB;
/// The member each archive below holds: zeros, a mebibyte more than the dictionary, so that its window fills whole.
const MEMBER: usize = DICTIONARY + MIB;
const LZMA: [u8; 3] = [3, 1, 1];
const LZMA2: [u8; 1] = [0x21];
const ZSTD: [u8; 4] = [4, 0xF7, 0x11, 1];
/// The most the memory rule counts for a 7z beside its dictionary, from what the tests below measure.
const BESIDE_THE_DICTIONARY: usize = 24 * MIB;

/// The most bytes held at once, above those held before, while `run` runs.
fn peak_while(run: impl FnOnce()) -> usize {
    let before = HELD.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    run();
    PEAK.load(Ordering::SeqCst) - before
}

/// The default dictionary limit, inside a gate of its own.
fn at_the_default_limit(run: impl FnOnce(&Decoding)) {
    at_the_limit(DEFAULT_MAX_DICTIONARY_MIB, run);
}

/// A dictionary limit of `mib` MiB, inside a gate of its own.
fn at_the_limit(mib: u32, run: impl FnOnce(&Decoding)) {
    let gate = Gate::new(1);
    run(&Decoding {
        gate: &gate,
        max_dictionary_mib: mib,
        read: &Default::default(),
    });
}

/// The most bytes held at once while `path` is decoded whole into scratch, as a Repair filling a Game loose from it
/// decodes it, at the default dictionary limit; its first member `first` bytes long.
fn peak_while_unpacked(path: &Path, first: usize) -> usize {
    peak_while_unpacked_within(DEFAULT_MAX_DICTIONARY_MIB, path, first)
}

/// As [`peak_while_unpacked`], at a dictionary limit of `mib` MiB.
fn peak_while_unpacked_within(mib: u32, path: &Path, first: usize) -> usize {
    let file = File::open(path).unwrap();
    let (_scratch, scratch) = long_scratch();
    let mut peak = 0;
    at_the_limit(mib, |decoding| {
        peak = peak_while(|| {
            sevenz::unpack(&file, decoding, &scratch).unwrap();
        });
        assert_eq!(decoding.gate.blocks_decoded(), 1);
    });
    let written = std::fs::metadata(scratch.join("0")).unwrap().len();
    assert_eq!(written, first as u64, "the member is decoded whole");
    peak
}

/// A scratch directory whose path is about 900 bytes long, so that what a read holds can't depend on a short one: as
/// long as a file in it can be opened by on macOS, whose paths hold at most 1,024 bytes, leaving room for a member's
/// index. Returns the directory, and the temporary one it lies in, which removes it.
fn long_scratch() -> (tempfile::TempDir, std::path::PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let mut scratch = temp.path().to_path_buf();
    while scratch.as_os_str().len() < 900 {
        let left = 1000 - scratch.as_os_str().len();
        scratch.push("s".repeat(left.min(200)));
    }
    std::fs::create_dir_all(&scratch).unwrap();
    (temp, scratch)
}

/// A raw LZMA stream of `len` zeros with `lc` and `lp`, compressed with a 1 MiB dictionary, and its 7z properties
/// declaring the default limit's dictionary, which a stream compressed with a smaller one decodes within.
fn lzma_member(lc: u32, lp: u32, len: usize) -> (Vec<u8>, Vec<u8>) {
    let mut options = lzma_rust2::LzmaOptions::with_preset(0);
    options.dict_size = 1 << 20;
    options.lc = lc;
    options.lp = lp;
    let mut writer = lzma_rust2::LzmaWriter::new_no_header(Vec::new(), &options, false).unwrap();
    write_zeros(&mut writer, len);
    let mut props = vec![writer.props()];
    props.extend((DICTIONARY as u32).to_le_bytes());
    (props, writer.finish().unwrap())
}

/// An LZMA2 stream of [`MEMBER`] zeros, compressed with a 1 MiB dictionary.
fn lzma2_member() -> Vec<u8> {
    let mut options = lzma_rust2::Lzma2Options::with_preset(0);
    options.lzma_options.dict_size = 1 << 20;
    let mut writer = lzma_rust2::Lzma2Writer::new(Vec::new(), options);
    write_zeros(&mut writer, MEMBER);
    writer.finish().unwrap()
}

/// A zstd frame of [`MEMBER`] zeros, its window 128 MiB and its content size unsaid, so that the decoder allocates the
/// whole window.
fn zstd_member() -> Vec<u8> {
    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 1).unwrap();
    encoder
        .set_parameter(zstd::zstd_safe::CParameter::WindowLog(27))
        .unwrap();
    encoder.include_contentsize(false).unwrap();
    write_zeros(&mut encoder, MEMBER);
    encoder.finish().unwrap()
}

fn write_zeros(writer: &mut impl std::io::Write, len: usize) {
    let zeros = vec![0; MIB];
    for _ in 0..len / MIB {
        writer.write_all(&zeros).unwrap();
    }
}

/// What libzstd itself holds once it has decoded `frame` whole, streaming, as the 7z crate's decoder does: its own count
/// of its context, window and buffers. libzstd allocates through C malloc, which the counting allocator can't see.
fn libzstd_holds_decoding(frame: &[u8]) -> usize {
    let mut context = zstd::zstd_safe::DCtx::create();
    let mut out = vec![0; zstd::zstd_safe::DCtx::out_size()];
    let mut input = zstd::zstd_safe::InBuffer::around(frame);
    let mut decoded = 0;
    while input.pos() < frame.len() {
        let mut output = zstd::zstd_safe::OutBuffer::around(&mut out[..]);
        context.decompress_stream(&mut output, &mut input).unwrap();
        decoded += output.pos();
    }
    assert_eq!(decoded, MEMBER);
    context.sizeof()
}

/// What one 7z decode holds at the default dictionary limit, for each method, with its dictionary or window filled
/// whole: the dictionary, and a little more. LZMA's literal tables grow with its lc and lp, to 6 MiB at the most an
/// LZMA stream may declare, lc 8 and lp 4; LZMA2's are held to lc + lp of 4.
#[test]
fn a_7z_decode_holds_its_dictionary_and_a_little_more() {
    let _alone = alone();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Game.7z");

    let (props, packed) = lzma_member(3, 0, MEMBER);
    crafted_7z(&path, &LZMA, &props, "Game.bin", &packed, MEMBER as u64);
    let lzma = peak_while_unpacked(&path, MEMBER);
    let (props, packed) = lzma_member(8, 4, MEMBER);
    crafted_7z(&path, &LZMA, &props, "Game.bin", &packed, MEMBER as u64);
    let lzma_widest = peak_while_unpacked(&path, MEMBER);
    crafted_7z(
        &path,
        &LZMA2,
        &[LZMA2_128_MIB],
        "Game.bin",
        &lzma2_member(),
        MEMBER as u64,
    );
    let lzma2 = peak_while_unpacked(&path, MEMBER);
    let frame = zstd_member();
    crafted_7z(&path, &ZSTD, &[], "Game.bin", &frame, MEMBER as u64);
    let zstd_beside_libzstd = peak_while_unpacked(&path, MEMBER);
    let libzstd = libzstd_holds_decoding(&frame);

    // Measured beside the 128 MiB dictionary: 0.09 MiB for LZMA and LZMA2, 6.08 MiB with LZMA's widest literal
    // tables, and for zstd 0.13 MiB beside the 128.47 MiB libzstd counts.
    for (method, peak) in [("LZMA", lzma), ("LZMA2", lzma2)] {
        assert!(peak >= DICTIONARY, "{method}: the window fills: {peak}");
        assert!(peak < DICTIONARY + MIB, "{method}: {peak} bytes held");
    }
    assert!(
        lzma_widest < DICTIONARY + 7 * MIB,
        "LZMA lc 8 lp 4: {lzma_widest} bytes held"
    );
    assert!(libzstd >= DICTIONARY, "zstd: the window fills: {libzstd}");
    assert!(
        zstd_beside_libzstd + libzstd < DICTIONARY + MIB,
        "zstd: {zstd_beside_libzstd} bytes beside libzstd's {libzstd}"
    );
}

/// A block of two serial LZMA coders, as 7-Zip writes with `-m0=LZMA -m1=LZMA`, each with the widest literal tables and
/// as large a dictionary as the limit lets both have beside them, and both windows filled: it holds what one decode at
/// the limit holds, the limit and one coder's 6 MiB of literal tables. At a limit of 16 MiB, so that its noise, which
/// both windows need to fill, is quick to compress twice.
#[test]
fn a_chain_of_two_lzma_coders_holds_what_one_decode_at_the_limit_does() {
    let _alone = alone();
    let dir = tempfile::tempdir().unwrap();
    // 5 MiB each: 10 MiB of dictionary, and the second coder's 6 MiB of literal tables, make the limit.
    let (limit, each) = (16, 5 * MIB);
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let content: Vec<u8> = (0..each + MIB)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 32) as u8
        })
        .collect();
    let (outer_props, outer) = lzma_stream(&content, 8, 4, each as u32);
    let (inner_props, inner) = lzma_stream(&outer, 8, 4, each as u32);
    assert!(
        outer.len() > each,
        "the inner coder's window fills: {}",
        outer.len()
    );
    let path = dir.path().join("Game.7z");
    chained_7z(
        &path,
        &[
            (&LZMA, &outer_props, content.len() as u64),
            (&LZMA, &inner_props, outer.len() as u64),
        ],
        "Game.bin",
        &inner,
    );
    let len = content.len();
    drop((content, outer, inner));

    let peak = peak_while_unpacked_within(limit, &path, len);

    // Measured: 22.14 MiB, 0.14 MiB past both windows and both coders' tables.
    assert!(
        peak >= 2 * each + 12 * MIB,
        "both windows and tables fill: {peak}"
    );
    assert!(peak < (limit as usize + 7) * MIB, "{peak} bytes held");
}

/// The most entries a header is read with.
const ENTRIES: usize = 4096;

/// [`ENTRIES`] names, which make a header of 8 MiB, the largest read: each name 1020 characters, of three bytes each
/// once decoded from the header's two, so that they come to 12 MiB.
fn longest_names() -> Vec<String> {
    (0..ENTRIES)
        .map(|i| format!("{i:04}{}", "漢".repeat(1016)))
        .collect()
}

/// The most a 7z holds at once beside its dictionary, whatever reads it: its header as large and its entries as many as
/// are read, all in one block, their names at their longest decoded, and LZMA's widest literal tables, staged in a
/// scratch directory with a long path. Each name is held once, and no path is held for each member.
#[test]
fn the_largest_header_and_widest_lzma_hold_under_24_mib_beside_the_dictionary() {
    let _alone = alone();
    let dir = tempfile::tempdir().unwrap();
    let names = longest_names();
    let each = MEMBER / ENTRIES;
    let members: Vec<(&str, u64)> = names.iter().map(|n| (n.as_str(), each as u64)).collect();
    let (props, packed) = lzma_member(8, 4, MEMBER);
    let plain = crafted_header(&LZMA, &props, &members, &packed, &[]);
    assert!(plain.len() > 8 * MIB - (16 << 10), "{}", plain.len());
    let path = dir.path().join("Game.7z");
    encoded_7z_declaring(&path, &packed, &plain, LZMA2_128_MIB);
    drop(plain);
    let file = File::open(&path).unwrap();
    let last = names.last().unwrap().as_str();
    let rom = stage_select_api::build::ExpectedRom {
        name: "Game.bin".into(),
        size: each as u64,
        crc: None,
        md5: None,
        sha1: None,
        sha256: None,
        header: None,
    };
    let mut peaks = vec![("unpack", peak_while_unpacked(&path, each))];
    at_the_default_limit(|decoding| {
        let probed = peak_while(|| {
            let probed = sevenz::probe(&file, &ZipLimits::default(), decoding).unwrap();
            assert!(
                matches!(&probed, Probed::Read(read) if read.error.is_none() && read.payloads.len() == ENTRIES),
                "{probed:?}"
            );
        });
        peaks.push(("probe", probed));
        let loose = dir.path().join("Game.bin");
        let written = peak_while(|| {
            let dest = File::create_new(&loose).unwrap();
            sevenz::write_loose(&dest, &rom, last, &file, decoding, &Default::default()).unwrap();
        });
        peaks.push(("write_loose", written));
        let zip = dir.path().join("Game.zip");
        let (_scratch, scratch) = long_scratch();
        let repacked = peak_while(|| {
            let dest = File::create_new(&zip).unwrap();
            let roms = [(&rom, last)];
            sevenz::repack(&dest, &roms, &file, decoding, &scratch, &Default::default()).unwrap();
        });
        peaks.push(("repack", repacked));
    });

    // Measured: 18.73 MiB beside the dictionary for unpack, 19.63 for probe, 18.85 for repack and 18.50 for
    // write_loose: 12 MiB of names, 6 MiB of LZMA's literal tables, the entries, their checksums and the buffers.
    for (read, peak) in &peaks {
        assert!(*peak >= DICTIONARY, "{read}: the window fills: {peak}");
    }
    let beside: Vec<_> = peaks
        .iter()
        .map(|(read, peak)| (*read, peak - DICTIONARY))
        .collect();
    assert!(
        beside.iter().all(|(_, beside)| *beside < 21 * MIB),
        "bytes held beside the dictionary: {beside:?}"
    );
}

/// A header of one entry whose name is nearly the whole header, of characters three bytes each once decoded, is refused
/// before the crate parses it: parsed, it would hold the header twice, the name as UTF-16 and the name again as 12 MiB
/// of UTF-8, over the floor.
#[test]
fn a_header_naming_an_entry_longer_than_a_path_is_refused_before_it_is_parsed() {
    let _alone = alone();
    let dir = tempfile::tempdir().unwrap();
    let stored = lzma2_stored(&[0; 4096]);
    let name = "\u{800}".repeat(4_190_000);
    let plain = crafted_header(&LZMA2, &[0], &[(&name, 4096)], &stored, &[]);
    assert!(plain.len() <= 8 * MIB, "{}", plain.len());
    let path = dir.path().join("Game.7z");
    assemble(&path, &stored, &plain);
    drop((name, plain));
    let file = File::open(&path).unwrap();

    let mut peak = 0;
    at_the_default_limit(|decoding| {
        peak = peak_while(|| {
            let probed = sevenz::probe(&file, &ZipLimits::default(), decoding).unwrap();
            let why = match &probed {
                Probed::Read(read) => read.error.as_deref(),
                Probed::Refused(_) => None,
            };
            assert!(
                why.is_some_and(|why| why.starts_with("it names a member 12570000 bytes long")),
                "{probed:?}"
            );
        });
    });

    // The raw header alone.
    assert!(peak < 9 * MIB, "{peak} bytes held");
}

/// While a 7z's header is read, before any block is decoded, it holds at most 32 MiB, the archive term's floor: the
/// largest header read, raw or decoded and parsed, its names at their longest, plain or decoded by LZMA2 or by LZMA with
/// its widest literal tables, each declaring the default limit's dictionary. Its block's dictionary isn't allocated
/// yet. Names spread over every entry are the costliest a header can hold: see docs/memory.md.
#[test]
fn the_largest_header_holds_under_the_floor_of_32_mib_while_it_is_read() {
    let _alone = alone();
    let dir = tempfile::tempdir().unwrap();
    let stored = lzma2_stored(&[0; 4096]);
    let mut names = longest_names();
    let member = names.remove(0);
    let plain = crafted_header(&LZMA2, &[0], &[(&member, 4096)], &stored, &names);
    let plainly = dir.path().join("plain.7z");
    assemble(&plainly, &stored, &plain);
    let by_lzma2 = dir.path().join("lzma2.7z");
    encoded_7z_declaring(&by_lzma2, &stored, &plain, LZMA2_128_MIB);
    let mut options = lzma_rust2::LzmaOptions::with_preset(0);
    options.dict_size = 1 << 20;
    (options.lc, options.lp) = (8, 4);
    let mut writer = lzma_rust2::LzmaWriter::new_no_header(Vec::new(), &options, false).unwrap();
    std::io::Write::write_all(&mut writer, &plain).unwrap();
    let mut props = vec![writer.props()];
    props.extend((DICTIONARY as u32).to_le_bytes());
    let by_lzma = dir.path().join("lzma.7z");
    encoded_7z_with(
        &by_lzma,
        &stored,
        &plain,
        &LZMA,
        &props,
        &writer.finish().unwrap(),
    );
    drop(plain);

    let mut peaks = Vec::new();
    for path in [&plainly, &by_lzma2, &by_lzma] {
        assert_eq!(has_encoded_header(path), path != &plainly);
        let file = File::open(path).unwrap();
        at_the_default_limit(|decoding| {
            peaks.push(peak_while(|| {
                let probed = sevenz::probe(&file, &ZipLimits::default(), decoding).unwrap();
                assert!(
                    matches!(&probed, Probed::Read(read) if read.error.is_none()),
                    "{probed:?}"
                );
            }));
        });
    }

    // Measured: 28.3 MiB for each, as the crate parses the header beside the plain one it was given.
    assert!(
        peaks
            .iter()
            .all(|peak| *peak < 8 * MIB + BESIDE_THE_DICTIONARY),
        "bytes held: {peaks:?}"
    );
}

/// An encoded header whose decode runs past the size it declares is refused at the byte past it, never holding more
/// than that size for it: here the largest raw header, a stored LZMA2 stream within its 8 MiB dictionary that emits one
/// byte more than the 8 MiB declared, the largest read. Read to its end, the extra byte would double the decoded
/// header beside the raw one and the full window.
#[test]
fn an_encoded_header_decoding_past_its_declared_size_is_refused_within_the_floor() {
    let _alone = alone();
    let dir = tempfile::tempdir().unwrap();
    let declared = 8 * MIB;
    let compressed = lzma2_stored(&vec![0; declared + 1]);
    // LZMA2's property 22 declares an 8 MiB dictionary.
    let mut raw = encoded_header(
        0,
        (declared as u64, 0),
        &LZMA2,
        &[22],
        compressed.len() as u64,
    );
    raw.resize(declared, 0);
    let path = dir.path().join("Game.7z");
    assemble(&path, &compressed, &raw);
    drop((compressed, raw));
    let file = File::open(&path).unwrap();

    let mut peak = 0;
    at_the_default_limit(|decoding| {
        peak = peak_while(|| {
            let probed = sevenz::probe(&file, &ZipLimits::default(), decoding).unwrap();
            let why = match &probed {
                Probed::Read(read) => read.error.as_deref(),
                Probed::Refused(_) => None,
            };
            assert!(
                why.is_some_and(|why| why.contains("its header decodes to other than its size")),
                "{probed:?}"
            );
        });
    });

    // Measured: 24.07 MiB, the raw header, the window and the declared size.
    assert!(peak < 8 * MIB + BESIDE_THE_DICTIONARY, "{peak} bytes held");
}
