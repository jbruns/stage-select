//! Synthetic 7z archives for tests, written at test time: by `sevenz-rust2`'s writer, which only tests enable, or by
//! hand, for headers no writer makes, such as a huge dictionary or an encrypted coder.
#![allow(dead_code)]

use std::fs;
use std::path::Path;

use sevenz_rust2::{
    ArchiveEntry, ArchiveWriter, EncoderConfiguration, EncoderMethod, SourceReader,
};

/// The compression method a test archive is written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Lzma,
    Lzma2,
    Zstd,
}

impl Method {
    pub const ALL: [Method; 3] = [Method::Lzma, Method::Lzma2, Method::Zstd];

    fn encoder(self) -> EncoderMethod {
        match self {
            Method::Lzma => EncoderMethod::LZMA,
            Method::Lzma2 => EncoderMethod::LZMA2,
            Method::Zstd => EncoderMethod::ZSTD,
        }
    }
}

/// Writes a 7z at `path` holding `members`, by name, `/` separating folders: one block for all of them when `solid`,
/// else one block each.
pub fn write_7z(path: &Path, members: &[(&str, &[u8])], method: Method, solid: bool) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut writer = ArchiveWriter::new(fs::File::create(path).unwrap()).unwrap();
    writer.set_content_methods(vec![EncoderConfiguration::new(method.encoder())]);
    if solid {
        push_solid(&mut writer, members);
    } else {
        for (name, payload) in members {
            writer
                .push_archive_entry(ArchiveEntry::new_file(name), Some(*payload))
                .unwrap();
        }
    }
    writer.finish().unwrap();
}

/// Pushes `members` to `writer` in one block.
fn push_solid(writer: &mut ArchiveWriter<fs::File>, members: &[(&str, &[u8])]) {
    let entries = members
        .iter()
        .map(|(name, _)| ArchiveEntry::new_file(name))
        .collect();
    let readers = members
        .iter()
        .map(|(_, payload)| SourceReader::new(*payload))
        .collect();
    writer.push_archive_entries(entries, readers).unwrap();
}

/// Where [`write_7z_with_empty`] writes its empty entries: before the block or after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyAt {
    Before,
    After,
}

/// Writes a 7z at `path` holding `members` in one LZMA2 block, and an empty entry with no stream, as 7-Zip writes an
/// empty file, for each name of `empty`, at `at`.
pub fn write_7z_with_empty(path: &Path, members: &[(&str, &[u8])], empty: &[&str], at: EmptyAt) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut writer = ArchiveWriter::new(fs::File::create(path).unwrap()).unwrap();
    writer.set_content_methods(vec![EncoderConfiguration::new(EncoderMethod::LZMA2)]);
    let push_empty = |writer: &mut ArchiveWriter<fs::File>| {
        for name in empty {
            writer
                .push_archive_entry(ArchiveEntry::new_file(name), None::<&[u8]>)
                .unwrap();
        }
    };
    if at == EmptyAt::Before {
        push_empty(&mut writer);
    }
    push_solid(&mut writer, members);
    if at == EmptyAt::After {
        push_empty(&mut writer);
    }
    writer.finish().unwrap();
}

/// LZMA2's dictionary property for a dictionary of `2 | (p & 1)` << (`p / 2` + 11) bytes: 37 is 1.5 GiB.
pub const LZMA2_1536_MIB: u8 = 37;
/// LZMA2's dictionary property for 128 MiB, the default limit.
pub const LZMA2_128_MIB: u8 = 30;

/// Writes a 7z at `path`, its header written by hand, holding one member `name` of `size` bytes in one block of one
/// coder, `method` with `props`, its packed stream `packed`. Nothing checks that `packed` decodes to anything.
pub fn crafted_7z(path: &Path, method: &[u8], props: &[u8], name: &str, packed: &[u8], size: u64) {
    assemble(
        path,
        packed,
        &crafted_header(method, props, &[(name, size)], packed, &[]),
    );
}

/// The plain header [`crafted_7z`] writes, for `members`, each a name and a size, in one block whose packed stream is
/// `packed`, and after them an empty file with no stream for each name of `empty`, as 7-Zip lists an empty file.
pub fn crafted_header(
    method: &[u8],
    props: &[u8],
    members: &[(&str, u64)],
    packed: &[u8],
    empty: &[String],
) -> Vec<u8> {
    let mut header = vec![0x01, 0x04];
    // Pack info: one packed stream at the start.
    header.extend([0x06, 0x00, 0x01, 0x09]);
    number(&mut header, packed.len() as u64);
    header.push(0x00);
    // Unpack info: one folder of one coder.
    header.extend([0x07, 0x0B, 0x01, 0x00, 0x01]);
    let flags = method.len() as u8 | if props.is_empty() { 0 } else { 0x20 };
    header.push(flags);
    header.extend(method);
    if !props.is_empty() {
        number(&mut header, props.len() as u64);
        header.extend(props);
    }
    header.push(0x0C);
    number(&mut header, members.iter().map(|(_, size)| size).sum());
    // The end of the unpack info, then a substreams info: the block's count of members and each one's size but the
    // last, which is what the block's size leaves.
    header.extend([0x00, 0x08]);
    if members.len() > 1 {
        header.push(0x0D);
        number(&mut header, members.len() as u64);
        header.push(0x09);
        for (_, size) in &members[..members.len() - 1] {
            number(&mut header, *size);
        }
    }
    // The end of the substreams info, and of the streams info.
    header.extend([0x00, 0x00]);
    // Files info: the members, then the empty files: which have no stream and are files, not folders, and every name,
    // UTF-16LE and terminated.
    let mut utf16 = Vec::new();
    let names = members.iter().map(|(name, _)| *name);
    for name in names.chain(empty.iter().map(String::as_str)) {
        utf16.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        utf16.extend([0, 0]);
    }
    let entries = members.len() + empty.len();
    header.push(0x05);
    number(&mut header, entries as u64);
    if !empty.is_empty() {
        // Bit vectors, most significant bit first: no entry after the members has a stream, and each is a file.
        let bits = |set: &dyn Fn(usize) -> bool, len: usize| -> Vec<u8> {
            let mut v = vec![0u8; len.div_ceil(8)];
            for i in (0..len).filter(|&i| set(i)) {
                v[i / 8] |= 0x80 >> (i % 8);
            }
            v
        };
        let streamless = bits(&|i| i >= members.len(), entries);
        header.push(0x0E);
        number(&mut header, streamless.len() as u64);
        header.extend(streamless);
        let files = bits(&|_| true, empty.len());
        header.push(0x0F);
        number(&mut header, files.len() as u64);
        header.extend(files);
    }
    header.push(0x11);
    number(&mut header, utf16.len() as u64 + 1);
    header.push(0x00);
    header.extend(utf16);
    header.extend([0x00, 0x00]);
    header
}

/// Writes a 7z at `path`, its header written by hand, holding one member `name` of `size` bytes in one block of a chain
/// of `coders`, each a method, its props and the size it decodes to. The first gives the member; each decodes what the
/// next one gives, and the last reads the packed stream `packed`.
pub fn chained_7z(path: &Path, coders: &[(&[u8], &[u8], u64)], name: &str, packed: &[u8]) {
    let mut header = vec![0x01, 0x04];
    header.extend([0x06, 0x00, 0x01, 0x09]);
    number(&mut header, packed.len() as u64);
    header.push(0x00);
    header.extend([0x07, 0x0B, 0x01, 0x00]);
    number(&mut header, coders.len() as u64);
    for (method, props, _) in coders {
        header.push(method.len() as u8 | if props.is_empty() { 0 } else { 0x20 });
        header.extend(*method);
        if !props.is_empty() {
            number(&mut header, props.len() as u64);
            header.extend(*props);
        }
    }
    // Each coder's in-stream is bound to the next one's out-stream; the last's in-stream is the packed one.
    for i in 1..coders.len() as u64 {
        number(&mut header, i - 1);
        number(&mut header, i);
    }
    header.push(0x0C);
    for (_, _, size) in coders {
        number(&mut header, *size);
    }
    header.extend([0x00, 0x08, 0x00, 0x00]);
    let mut utf16: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    utf16.extend([0, 0]);
    header.extend([0x05, 0x01, 0x11]);
    number(&mut header, utf16.len() as u64 + 1);
    header.push(0x00);
    header.extend(utf16);
    header.extend([0x00, 0x00]);

    assemble(path, packed, &header);
}

/// A raw LZMA stream of `bytes` with `lc` and `lp`, compressed with a 1 MiB dictionary and no end marker, as a 7z
/// holds one, and its 7z properties declaring a dictionary of `dictionary` bytes, which a stream compressed with a
/// smaller one decodes within.
pub fn lzma_stream(bytes: &[u8], lc: u32, lp: u32, dictionary: u32) -> (Vec<u8>, Vec<u8>) {
    let mut options = lzma_rust2::LzmaOptions::with_preset(0);
    options.dict_size = 1 << 20;
    (options.lc, options.lp) = (lc, lp);
    let mut writer = lzma_rust2::LzmaWriter::new_no_header(Vec::new(), &options, false).unwrap();
    std::io::Write::write_all(&mut writer, bytes).unwrap();
    let mut props = vec![writer.props()];
    props.extend(dictionary.to_le_bytes());
    (props, writer.finish().unwrap())
}

/// An LZMA2 stream of `bytes` stored uncompressed, in chunks.
pub fn lzma2_stored(bytes: &[u8]) -> Vec<u8> {
    let mut stream = Vec::new();
    for (i, chunk) in bytes.chunks(1 << 16).enumerate() {
        stream.push(if i == 0 { 0x01 } else { 0x02 });
        stream.extend(((chunk.len() - 1) as u16).to_be_bytes());
        stream.extend(chunk);
    }
    stream.push(0x00);
    stream
}

/// Writes a 7z at `path`: its packed streams `packed`, then `header`, the next header, plain or encoded.
pub fn assemble(path: &Path, packed: &[u8], header: &[u8]) {
    let mut file = signature_header(
        packed.len() as u64,
        header.len() as u64,
        crc32fast::hash(header),
    );
    file.extend(packed);
    file.extend(header);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, file).unwrap();
}

/// The 32 bytes a 7z starts with, pointing to a next header `size` bytes long, `offset` bytes past them.
pub fn signature_header(offset: u64, size: u64, crc: u32) -> Vec<u8> {
    let mut start = Vec::with_capacity(20);
    start.extend(offset.to_le_bytes());
    start.extend(size.to_le_bytes());
    start.extend(crc.to_le_bytes());
    let mut file = b"7z\xbc\xaf\x27\x1c\x00\x04".to_vec();
    file.extend(crc32fast::hash(&start).to_le_bytes());
    file.extend(start);
    file
}

/// A plain header listing `files` entries and nothing else of them, padded with a property of `files` bytes so that
/// it is no shorter than its count.
pub fn header_of_many_files(files: u64) -> Vec<u8> {
    let mut header = vec![0x01, 0x05];
    number(&mut header, files);
    // A dummy property, skipped by readers.
    header.push(0x19);
    number(&mut header, files);
    header.resize(header.len() + files as usize, 0);
    header.extend([0x00, 0x00]);
    header
}

/// Writes a 7z at `path` whose next header is encoded: `plain`, compressed with LZMA2 and a 1 MiB dictionary, stored
/// after `packed`, the packed streams `plain` lists.
pub fn encoded_7z(path: &Path, packed: &[u8], plain: &[u8]) {
    encoded_7z_declaring(path, packed, plain, 16);
}

/// As [`encoded_7z`], its LZMA2 coder declaring the dictionary of LZMA2 property `prop` (see [`LZMA2_1536_MIB`]),
/// whatever the 1 MiB it was compressed with.
pub fn encoded_7z_declaring(path: &Path, packed: &[u8], plain: &[u8], prop: u8) {
    let mut options = lzma_rust2::Lzma2Options::with_preset(1);
    options.lzma_options.dict_size = 1 << 20;
    let mut writer = lzma_rust2::Lzma2Writer::new(Vec::new(), options);
    std::io::Write::write_all(&mut writer, plain).unwrap();
    let compressed = writer.finish().unwrap();
    encoded_7z_with(path, packed, plain, &[0x21], &[prop], &compressed);
}

/// Writes a 7z at `path` whose next header is `plain` encoded as `compressed`, by one coder, `method` with `props`,
/// stored after `packed`, the packed streams `plain` lists.
pub fn encoded_7z_with(
    path: &Path,
    packed: &[u8],
    plain: &[u8],
    method: &[u8],
    props: &[u8],
    compressed: &[u8],
) {
    let header = encoded_header(
        packed.len() as u64,
        (plain.len() as u64, crc32fast::hash(plain)),
        method,
        props,
        compressed.len() as u64,
    );
    let mut all = packed.to_vec();
    all.extend(compressed);
    assemble(path, &all, &header);
}

/// An encoded next header: its one stream `compressed` bytes long, after packed streams `packed` bytes long, encoded
/// by `method` with `props`, declaring a plain header of `plain`'s size and checksum.
pub fn encoded_header(
    packed: u64,
    plain: (u64, u32),
    method: &[u8],
    props: &[u8],
    compressed: u64,
) -> Vec<u8> {
    let mut header = vec![0x17, 0x06];
    number(&mut header, packed);
    header.extend([0x01, 0x09]);
    number(&mut header, compressed);
    // One folder of one coder, with the plain header's size and checksum.
    header.extend([0x00, 0x07, 0x0B, 0x01, 0x00, 0x01]);
    header.push(method.len() as u8 | 0x20);
    header.extend(method);
    number(&mut header, props.len() as u64);
    header.extend(props);
    header.push(0x0C);
    number(&mut header, plain.0);
    header.extend([0x0A, 0x01]);
    header.extend(plain.1.to_le_bytes());
    header.extend([0x00, 0x00]);
    header
}

/// Whether the 7z at `path` has an encoded next header.
pub fn has_encoded_header(path: &Path) -> bool {
    let bytes = fs::read(path).unwrap();
    let offset = u64::from_le_bytes(bytes[12..20].try_into().unwrap()) as usize;
    bytes[32 + offset] == 0x17
}

/// A 7z number: the leading one bits of the first byte count the bytes after it, little-endian, and the rest of the
/// first byte holds the value's highest bits.
fn number(out: &mut Vec<u8>, value: u64) {
    for extra in 0..8u32 {
        if value < 1u64 << (7 * (extra + 1)) {
            let mask = !(0xFFu16 >> extra) as u8;
            out.push(mask | (value >> (8 * extra)) as u8);
            out.extend(&value.to_le_bytes()[..extra as usize]);
            return;
        }
    }
    out.push(0xFF);
    out.extend(value.to_le_bytes());
}

/// A whole zstd frame of `payload`, its header declaring a window of 2^`log` bytes and no content size.
pub fn zstd_frame(payload: &[u8], log: u32) -> Vec<u8> {
    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 1).unwrap();
    encoder
        .set_parameter(zstd::zstd_safe::CParameter::WindowLog(log))
        .unwrap();
    encoder.include_contentsize(false).unwrap();
    std::io::Write::write_all(&mut encoder, payload).unwrap();
    let frame = encoder.finish().unwrap();
    assert_eq!(
        frame[5] >> 3,
        (log - 10) as u8,
        "the frame's window descriptor"
    );
    frame
}

/// The first bytes of a zstd frame whose window is 2^`log` bytes, followed by noise.
pub fn zstd_frame_with_window(log: u8) -> Vec<u8> {
    let mut frame = vec![0x28, 0xB5, 0x2F, 0xFD, 0x00, (log - 10) << 3];
    frame.extend([0x55; 32]);
    frame
}

/// Holds every permit of `gate`, each on a thread of its own in `scope`, as other Jobs' decodes and chdman runs hold
/// them, until the sender returned drops. Returns once all are held.
pub fn hold_every_permit<'scope>(
    scope: &'scope std::thread::Scope<'scope, '_>,
    gate: &'scope stage_select_engine::sevenz::Gate,
) -> std::sync::mpsc::Sender<()> {
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = std::sync::Arc::new(std::sync::Mutex::new(released));
    let (entered, holding) = std::sync::mpsc::channel();
    for _ in 0..gate.permits() {
        let (released, entered) = (released.clone(), entered.clone());
        scope.spawn(move || {
            let _permit = gate.enter();
            entered.send(()).unwrap();
            // Every receive fails once the sender drops.
            let _ = released.lock().unwrap().recv();
        });
    }
    for _ in 0..gate.permits() {
        holding.recv().unwrap();
    }
    release
}

/// Waits until something waits for a permit of `gate`, failing after 30 seconds.
pub fn until_waiting(gate: &stage_select_engine::sevenz::Gate) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while gate.waiting() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "nothing waited for the gate"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Whether `running` finishes, waiting for it at most 30 seconds as a guard against a wait that never ends.
pub fn finishes<T>(running: &std::thread::ScopedJoinHandle<'_, T>) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !running.is_finished() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    running.is_finished()
}
