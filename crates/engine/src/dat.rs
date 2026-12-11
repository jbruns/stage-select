//! Reading a DAT into a DAT Revision: Logiqx XML, MAME's ListXML (`<mame>`, named `MAME` and versioned by its build),
//! or a MAME software list (`<softwarelist>`, named by its list name, unversioned). A Logiqx or ListXML Game also
//! gives the machine model the arcade selector and family counting read (ADRs 0025 to 0027), and its Disks.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Cursor, Read};
use std::path::Path;
use std::sync::Arc;

use quick_xml::events::{BytesStart, Event};
use stage_select_api::HeaderRule;
use stage_select_api::dat::{
    DatFormat, HeaderClaims, hbmame_version, is_arcade_dat, recognise_provider,
};
pub use stage_select_api::storage::SetLayout;

use crate::Error;

/// A string a DAT gives. A DAT repeats most of its strings, a ROM's name and checksums in each clone of its Game, so
/// each is held once however often the DAT gives it, and takes one pointer where it is used (#490).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Text(Arc<Box<str>>);

impl Text {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::ops::Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl std::borrow::Borrow<str> for Text {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Debug for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_str(), f)
    }
}

impl std::fmt::Display for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.pad(self)
    }
}

impl<T: Into<Box<str>>> From<T> for Text {
    fn from(text: T) -> Text {
        Text(Arc::new(text.into()))
    }
}

impl From<Text> for String {
    fn from(text: Text) -> String {
        text.to_string()
    }
}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<Text> for &str {
    fn eq(&self, other: &Text) -> bool {
        *self == other.as_str()
    }
}

impl PartialEq<String> for Text {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

/// `text` as `texts` holds it, held there from now on if it isn't yet.
fn intern(texts: &mut HashSet<Text>, text: impl AsRef<str> + Into<Box<str>>) -> Text {
    if let Some(held) = texts.get(text.as_ref()) {
        return held.clone();
    }
    let text = Text::from(text);
    texts.insert(text.clone());
    text
}

/// A DAT's ROMs by a key, each by its index, in DAT order.
struct Index<K> {
    /// Where in `roms` each key's are: the first, and how many.
    at: HashMap<K, (u32, u32)>,
    roms: Vec<usize>,
}

impl<K: Eq + std::hash::Hash> Index<K> {
    /// The index of the ROMs `keys` gives, by the key it gives each.
    fn new<I: Iterator<Item = (K, usize)>>(keys: impl Fn() -> I) -> Index<K> {
        let mut at: HashMap<K, (u32, u32)> = HashMap::new();
        for (key, _) in keys() {
            at.entry(key).or_default().1 += 1;
        }
        at.shrink_to_fit();
        let mut next = 0;
        for (first, count) in at.values_mut() {
            *first = next;
            next += std::mem::take(count);
        }
        let mut roms = vec![0; next as usize];
        for (key, rom) in keys() {
            let (first, filled) = at.get_mut(&key).expect("counted above");
            roms[(*first + *filled) as usize] = rom;
            *filled += 1;
        }
        Index { at, roms }
    }

    fn get<Q: Eq + std::hash::Hash + ?Sized>(&self, key: &Q) -> &[usize]
    where
        K: std::borrow::Borrow<Q>,
    {
        self.at.get(key).map_or(&[], |&(first, count)| {
            &self.roms[first as usize..(first + count) as usize]
        })
    }
}

impl<K> Default for Index<K> {
    fn default() -> Self {
        Index {
            at: HashMap::new(),
            roms: Vec::new(),
        }
    }
}

pub struct Rom {
    pub game: usize,
    pub name: Text,
    /// Its size in bytes; 0 for a Disk, which a DAT gives no size.
    pub size: u64,
    pub crc: Option<Text>,
    pub md5: Option<Text>,
    pub sha1: Option<Text>,
    pub sha256: Option<Text>,
    /// The name of the ROM it shares with the Game it is `romof` (`merge=`), as that Game lists it.
    pub merge: Option<Text>,
    pub status: DumpStatus,
    /// Whether the Game may run without it (`optional="yes"`).
    pub optional: bool,
    /// Whether it is a Disk (`<disk>`): a CHD named `<disk>.chd`, listed by SHA-1 alone and with no size, which only
    /// its name finds.
    pub disk: bool,
}

impl Rom {
    /// Whether its Game needs it: it must be present, as it isn't optional, and a file can match it, as it isn't
    /// nodump (ADR 0025). A Game that lists none such is Nothing to Check.
    pub fn needed(&self) -> bool {
        !self.optional && self.status != DumpStatus::NoDump
    }

    /// Its name as the DAT lists it: a Disk's less `.chd`.
    pub fn listed_name(&self) -> &str {
        match self.disk {
            true => self.name.strip_suffix(".chd").unwrap_or(&self.name),
            false => &self.name,
        }
    }
}

/// What each Game's ZIP or folder holds under a Set Layout ([`Dat::laid_out`]).
pub struct Laid {
    /// The ROMs each Game's container holds, by the Game's index; none for a Game with no container of its own.
    pub roms: Vec<Option<Vec<usize>>>,
    /// Each ROM a container leaves out, by the container's Game and the ROM's index, as another ROM there has its name.
    pub left_out: Vec<(usize, usize)>,
    /// The ROM each ROM is one with, by its index: under a layout, the ROM its `merge=` leads to at the top of the
    /// Games it is `romof` ([`Dat::shared_with`]), so two ROMs with one root are the same bytes; without, itself.
    pub roots: Vec<usize>,
    /// Whether each Game, by its index, is laid out apart from its family, non-merged ([`Dat::laid_out_apart`]); without
    /// a layout, none is.
    pub apart: Vec<bool>,
}

/// Whether ROMs `a` and `b` are alike: the same size, and every checksum both give equal.
pub fn alike(a: &Rom, b: &Rom) -> bool {
    let agree = |a: &Option<Text>, b: &Option<Text>| match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => true,
    };
    a.size == b.size
        && agree(&a.crc, &b.crc)
        && agree(&a.md5, &b.md5)
        && agree(&a.sha1, &b.sha1)
        && agree(&a.sha256, &b.sha256)
}

/// Whether a ROM's dump is known good, as a DAT's `status` says; good when it says nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DumpStatus {
    /// `good`, or Logiqx's `verified`.
    Good,
    /// `baddump`: its checksums are of a dump known to be bad.
    BadDump,
    /// `nodump`: no good dump is known, and its checksums are left out.
    NoDump,
}

impl DumpStatus {
    fn parse(text: Option<&str>) -> DumpStatus {
        match text {
            Some("baddump") => DumpStatus::BadDump,
            Some("nodump") => DumpStatus::NoDump,
            _ => DumpStatus::Good,
        }
    }
}
/// What a Game's entry says of the machine it is (ADR 0027). Every field is optional, machine by machine: none means
/// the entry doesn't say, and a filter on it keeps the machine, while some is what the entry says, an empty list
/// included. Nothing is filled in that the DAT doesn't give.
///
/// A ListXML machine is MAME's complete output, so its DTD's defaults apply and it knows every flag, list and count:
/// a flag it leaves out is the default (`runnable` yes, the rest no), and an element it leaves out is an empty list or
/// a count of 0. So no `<display>` there means screenless, and no `<input>`, a device's, means no players, coins or
/// controls. A Logiqx game knows only what its own entry writes: another game's `<display>` says nothing of its
/// screens. A software item knows nothing.
///
/// A name (`romof`, `sampleof`, `sourcefile`, `<year>`, `<manufacturer>`) and the `<driver>` are none where the entry
/// gives none, in either format: MAME leaves them out where there is none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Machine {
    /// The Game whose ROMs it shares (`romof`): its parent, or its BIOS for a parent.
    pub romof: Option<Text>,
    pub is_bios: Option<bool>,
    pub is_device: Option<bool>,
    pub is_mechanical: Option<bool>,
    pub runnable: Option<bool>,
    /// The Game whose samples it uses (`sampleof`).
    pub sample_of: Option<Text>,
    /// The driver source it is defined in (`sourcefile`), such as `atari/pong.cpp`.
    pub source_file: Option<Text>,
    /// The devices it names (`<device_ref>`), in DAT order.
    pub device_refs: Option<Vec<Text>>,
    /// The samples it plays (`<sample>`), in DAT order.
    pub samples: Option<Vec<Text>>,
    pub year: Option<Text>,
    pub manufacturer: Option<Text>,
    pub driver: Option<Driver>,
    /// Its screens (`<display>`), in DAT order; empty for a screenless machine.
    pub displays: Option<Vec<Display>>,
    /// How many players its `<input>` takes (`players`).
    pub players: Option<u32>,
    /// How many coin slots its `<input>` has (`coins`).
    pub coins: Option<u32>,
    /// Each `<control>`'s type, such as `joy` or `dial`, in DAT order.
    pub controls: Option<Vec<Text>>,
    /// Whether it names a software list (`<softwarelist>`).
    pub has_software_list: Option<bool>,
    /// The parts it emulates imperfectly or not at all (`<feature>`), in DAT order.
    pub features: Option<Vec<Feature>>,
}

impl Machine {
    /// A ListXML machine before its entry is read: every flag, list and count at its DTD default.
    fn listxml() -> Machine {
        Machine {
            is_bios: Some(false),
            is_device: Some(false),
            is_mechanical: Some(false),
            runnable: Some(true),
            device_refs: Some(Vec::new()),
            samples: Some(Vec::new()),
            displays: Some(Vec::new()),
            players: Some(0),
            coins: Some(0),
            controls: Some(Vec::new()),
            has_software_list: Some(false),
            features: Some(Vec::new()),
            ..Machine::default()
        }
    }

    /// Whether it says anything of `signal`.
    pub fn knows(&self, signal: Signal) -> bool {
        match signal {
            Signal::Romof => self.romof.is_some(),
            Signal::Bios => self.is_bios.is_some(),
            Signal::Device => self.is_device.is_some(),
            Signal::Mechanical => self.is_mechanical.is_some(),
            Signal::Runnable => self.runnable.is_some(),
            Signal::SampleOf => self.sample_of.is_some(),
            Signal::SourceFile => self.source_file.is_some(),
            Signal::DeviceRefs => self.device_refs.is_some(),
            Signal::Samples => self.samples.is_some(),
            Signal::Year => self.year.is_some(),
            Signal::Manufacturer => self.manufacturer.is_some(),
            Signal::Driver => self.driver.is_some(),
            Signal::Displays => self.displays.is_some(),
            Signal::Players => self.players.is_some(),
            Signal::Coins => self.coins.is_some(),
            Signal::Controls => self.controls.is_some(),
            Signal::SoftwareLists => self.has_software_list.is_some(),
            Signal::Features => self.features.is_some(),
        }
    }
}

/// What a DAT may say of its machines, one per field of [`Machine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Signal {
    Romof,
    Bios,
    Device,
    Mechanical,
    Runnable,
    SampleOf,
    SourceFile,
    DeviceRefs,
    Samples,
    Year,
    Manufacturer,
    Driver,
    Displays,
    Players,
    Coins,
    Controls,
    SoftwareLists,
    Features,
}

impl Signal {
    pub const ALL: [Signal; 18] = [
        Signal::Romof,
        Signal::Bios,
        Signal::Device,
        Signal::Mechanical,
        Signal::Runnable,
        Signal::SampleOf,
        Signal::SourceFile,
        Signal::DeviceRefs,
        Signal::Samples,
        Signal::Year,
        Signal::Manufacturer,
        Signal::Driver,
        Signal::Displays,
        Signal::Players,
        Signal::Coins,
        Signal::Controls,
        Signal::SoftwareLists,
        Signal::Features,
    ];
}

pub use stage_select_api::arcade::DriverStatus;

/// A driver status as ListXML writes it; none for a value MAME doesn't write.
fn driver_status(text: &str) -> Option<DriverStatus> {
    match text {
        "good" => Some(DriverStatus::Good),
        "imperfect" => Some(DriverStatus::Imperfect),
        "preliminary" => Some(DriverStatus::Preliminary),
        _ => None,
    }
}

/// A machine's `<driver>`: its overall `status` and its `emulation`'s; none for a value MAME doesn't write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Driver {
    pub status: Option<DriverStatus>,
    pub emulation: Option<DriverStatus>,
}

/// A machine's screen: its `type`, such as `raster`, `vector`, `lcd` or `svg`, and its rotation in degrees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    pub kind: Option<Text>,
    pub rotate: Option<u16>,
}

/// A part a machine emulates imperfectly or not at all: its `type`, such as `sound` or `protection`, and the
/// `status` or `overall` MAME gives it, such as `imperfect` or `unemulated`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feature {
    pub kind: Text,
    pub status: Option<Text>,
    pub overall: Option<Text>,
}

pub struct Dat {
    pub sha256: String,
    pub format: DatFormat,
    /// Its native name: the Logiqx header's, a software list's, or `MAME` for ListXML; empty if it gives none.
    pub name: String,
    /// The Logiqx header's or software list's description; none if it gives none.
    pub description: Option<String>,
    /// The Logiqx header's author, homepage and URL, as written; none if it gives none.
    pub author: Option<String>,
    pub homepage: Option<String>,
    pub url: Option<String>,
    pub version: String,
    /// The header's date, as the provider writes it; empty if it gives none.
    pub date: String,
    /// The Header Rule the header names (`<clrmamepro header="…"/>`), as it names it; none if it names none.
    pub header_rule: Option<String>,
    pub games: Vec<String>,
    /// Each Game's description, by the Game's index; empty if the DAT gives none.
    pub descriptions: Vec<String>,
    /// The parent each Game is a clone of (`cloneof`), by the Game's index; none for a parent or a DAT without them.
    pub cloneof: Vec<Option<String>>,
    /// What each Game's entry says of its machine, by the Game's index.
    pub machines: Vec<Machine>,
    pub roms: Vec<Rom>,
    /// Each Game's index, by its name; the last Game of a name the DAT repeats.
    game_by_name: HashMap<String, usize>,
    by_name: Index<Text>,
    /// The ROMs a payload may match: none that is nodump (ADR 0025).
    by_size_crc: Index<(u64, Text)>,
    /// ROMs the DAT lists without a CRC, which the size-and-CRC index cannot find.
    by_size_without_crc: Index<u64>,
    /// Disks, by the SHA-1 the DAT lists them by; never a nodump Disk.
    by_disk_sha1: HashMap<String, Vec<usize>>,
    /// Where a software list's last ROM is read to, and the furthest any read of it reached, while unnamed ROMs that
    /// follow may still read on in its file.
    extent: Option<(u64, u64)>,
    /// Each string met so far, while it is parsed.
    texts: HashSet<Text>,
}

/// A size as DATs write it: decimal, or hexadecimal after `0x`.
fn parse_size(text: &str) -> Option<u64> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

fn attrs(e: &BytesStart) -> Result<HashMap<String, String>, Error> {
    let mut out = HashMap::new();
    for a in e.attributes() {
        let a = a.map_err(|err| Error::Dat(err.to_string()))?;
        let key = a.key.as_ref().to_string();
        let value = a
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|err| Error::Dat(err.to_string()))?;
        out.insert(key, value.into_owned());
    }
    Ok(out)
}

/// How many bytes of XML whitespace `bytes` starts with.
fn space_len(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .count()
}

/// How many bytes of a UTF-8 BOM `bytes` starts with.
fn bom_len(bytes: &[u8]) -> usize {
    if bytes.starts_with(b"\xef\xbb\xbf") {
        3
    } else {
        0
    }
}

/// Whether a DAT whose first content opens with `first` can be XML: an XML DAT opens with markup (`<?xml`, a doctype,
/// a comment, a processing instruction or its root), and anything else, such as ClrMamePro's `clrmamepro (`, is no
/// XML, whatever its text names later.
fn opens_markup(first: u8) -> bool {
    first == b'<'
}

/// The text `event` carries, with a reference resolved; `None` for an event that carries none.
fn text_of(event: &Event) -> Option<String> {
    Some(match event {
        Event::Text(t) => t.xml10_content().into_owned(),
        Event::CData(c) => AsRef::<str>::as_ref(c).to_owned(),
        Event::GeneralRef(r) => match r.resolve_char_ref() {
            Ok(Some(c)) => c.to_string(),
            _ => quick_xml::escape::resolve_predefined_entity(&r.xml10_content())
                .unwrap_or_default()
                .to_string(),
        },
        _ => return None,
    })
}

/// A header claim as a DAT Provider is recognised by: `None` when it is absent or blank, as [`Dat::parse`] keeps it.
fn claim(text: Option<&str>) -> Option<&str> {
    text.filter(|t| !t.trim().is_empty())
}

/// Which DAT a DAT file is, as its header says: its DAT Format, the DAT Provider its header signals, and its native
/// name, as [`Dat::parse`] reads them. It decides whether the DAT is an Arcade DAT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatIdentity {
    pub format: DatFormat,
    pub provider: Option<&'static str>,
    pub name: String,
}

impl DatIdentity {
    /// Whether it is an Arcade DAT (ADR 0027, amendment of 2026-12-05).
    pub fn is_arcade(&self) -> bool {
        is_arcade_dat(self.format, self.provider, &self.name)
    }
}

/// The format a DAT's root element names, or `None` for one this reader doesn't know.
fn root_format(root: &BytesStart) -> Option<DatFormat> {
    match root.local_name().as_ref() {
        "datafile" => Some(DatFormat::Logiqx),
        "mame" => Some(DatFormat::Listxml),
        "softwarelist" => Some(DatFormat::SoftwareList),
        _ => None,
    }
}

/// A number attribute; none if it is absent or no number.
fn number<T: std::str::FromStr>(a: &HashMap<String, String>, key: &str) -> Option<T> {
    a.get(key).and_then(|v| v.parse().ok())
}

/// A `yes`/`no` attribute; none if it is absent or neither.
fn yes(a: &HashMap<String, String>, key: &str) -> Option<bool> {
    match a.get(key).map(String::as_str) {
        Some("yes") => Some(true),
        Some("no") => Some(false),
        _ => None,
    }
}

/// A reader that hashes every byte it reads with SHA-256, so a DAT is hashed as it is parsed, never held whole.
struct Hashing<R> {
    inner: R,
    hasher: sha2::Sha256,
}

impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use sha2::Digest;
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
}

/// How much of a DAT is read at once.
const READ_BUFFER: usize = 64 << 10;

impl Dat {
    /// Reads the DAT file at `path`, as [`Dat::parse`] does, streamed from the file.
    pub fn read(path: &Path) -> Result<Dat, Error> {
        let file = std::fs::File::open(path)
            .map_err(|err| Error::Dat(format!("{}: {err}", path.display())))?;
        Dat::parse(file, path)
    }

    /// Parses the DAT file `reader` reads, to its end, hashing it as it goes; the path only labels errors. Only the
    /// parsed DAT is held, never the file's bytes.
    pub fn parse(reader: impl Read, path: &Path) -> Result<Dat, Error> {
        let io = |err: std::io::Error| Error::DatUnread(format!("{}: {err}", path.display()));
        let mut hashing = Hashing {
            inner: reader,
            hasher: sha2::Sha256::default(),
        };
        let unknown = || {
            Error::Dat(format!(
                "{}: not a Logiqx XML DAT, MAME ListXML or MAME software list",
                path.display()
            ))
        };
        let (head, markup) = Dat::opening(&mut hashing).map_err(io)?;
        if !markup {
            return Err(unknown());
        }
        let bytes = BufReader::with_capacity(READ_BUFFER, Cursor::new(head).chain(hashing));
        let mut reader = quick_xml::Reader::from_reader(bytes);
        let mut buf = Vec::new();
        let mut dat = Dat {
            sha256: String::new(),
            format: DatFormat::Logiqx,
            name: String::new(),
            description: None,
            author: None,
            homepage: None,
            url: None,
            version: String::new(),
            date: String::new(),
            header_rule: None,
            games: Vec::new(),
            descriptions: Vec::new(),
            cloneof: Vec::new(),
            machines: Vec::new(),
            roms: Vec::new(),
            game_by_name: HashMap::new(),
            by_name: Index::default(),
            by_size_crc: Index::default(),
            by_size_without_crc: Index::default(),
            by_disk_sha1: HashMap::new(),
            extent: None,
            texts: HashSet::new(),
        };
        let mut stack: Vec<String> = Vec::new();
        let mut root = None;
        loop {
            let event = reader.read_event_into(&mut buf).map_err(|err| match err {
                quick_xml::Error::Io(err) => io(std::io::Error::new(err.kind(), err.to_string())),
                err => Error::Dat(format!("{}: {err}", path.display())),
            })?;
            match event {
                Event::Start(e) if stack.is_empty() => {
                    let tag = e.local_name().as_ref().to_string();
                    let a = attrs(&e)?;
                    root = root_format(&e);
                    match root {
                        Some(DatFormat::Listxml) => {
                            dat.name = "MAME".into();
                            dat.version = a.get("build").cloned().unwrap_or_default();
                        }
                        Some(DatFormat::SoftwareList) => {
                            dat.name = a.get("name").cloned().unwrap_or_default();
                            dat.description = a.get("description").cloned();
                        }
                        Some(DatFormat::Logiqx) | None => {}
                    }
                    stack.push(tag);
                }
                Event::Start(e) => {
                    let tag = dat.open(&e, root)?;
                    stack.push(tag);
                }
                Event::Empty(e) => {
                    dat.open(&e, root)?;
                }
                Event::Text(_) | Event::GeneralRef(_) | Event::CData(_) => {
                    let text = text_of(&event).unwrap_or_default();
                    let in_header = root == Some(DatFormat::Logiqx)
                        && stack.len() >= 2
                        && stack[stack.len() - 2] == "header";
                    let parent = stack.len().checked_sub(2).map(|i| stack[i].as_str());
                    let in_game = matches!(parent, Some("game" | "machine" | "software"));
                    let in_machine = root != Some(DatFormat::SoftwareList)
                        && matches!(parent, Some("game" | "machine"));
                    let machine = dat.machines.last_mut().filter(|_| in_machine);
                    let field = match (stack.last().map(String::as_str), machine) {
                        (Some("year"), Some(machine)) => Some(&mut machine.year),
                        (Some("manufacturer"), Some(machine)) => Some(&mut machine.manufacturer),
                        _ => None,
                    };
                    if let Some(field) = field {
                        let so_far = field.as_deref().unwrap_or_default();
                        *field = Some(intern(&mut dat.texts, format!("{so_far}{text}")));
                    }
                    match stack.last().map(String::as_str) {
                        Some("description") if in_game => {
                            if let Some(description) = dat.descriptions.last_mut() {
                                description.push_str(&text);
                            }
                        }
                        Some("name") if in_header => dat.name.push_str(&text),
                        Some("version") if in_header => dat.version.push_str(&text),
                        Some("date") if in_header => dat.date.push_str(&text),
                        Some("description") if in_header => {
                            dat.description.get_or_insert_default().push_str(&text)
                        }
                        Some("author") if in_header => {
                            dat.author.get_or_insert_default().push_str(&text)
                        }
                        Some("homepage") if in_header => {
                            dat.homepage.get_or_insert_default().push_str(&text)
                        }
                        Some("url") if in_header => dat.url.get_or_insert_default().push_str(&text),
                        _ => {}
                    }
                }
                Event::End(_) => {
                    stack.pop();
                }
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
        let Some(format) = root else {
            return Err(unknown());
        };
        // The XML ends where its reader says so; anything after it is still the file's, and hashed.
        let mut rest = reader.into_inner();
        std::io::copy(&mut rest, &mut std::io::sink()).map_err(io)?;
        let (_, hashing) = rest.into_inner().into_inner();
        dat.sha256 = crate::hex(&sha2::Digest::finalize(hashing.hasher));
        dat.format = format;
        for claim in [
            &mut dat.description,
            &mut dat.author,
            &mut dat.homepage,
            &mut dat.url,
        ] {
            if claim.as_ref().is_some_and(|c| c.trim().is_empty()) {
                *claim = None;
            }
        }
        dat.settle();
        Ok(dat)
    }

    /// Once every entry is read: lets go of the room the parse left to grow, and indexes the ROMs.
    fn settle(&mut self) {
        self.texts = HashSet::new();
        self.games.shrink_to_fit();
        self.descriptions.shrink_to_fit();
        self.cloneof.shrink_to_fit();
        self.machines.shrink_to_fit();
        self.roms.shrink_to_fit();
        for machine in &mut self.machines {
            let lists = [
                &mut machine.device_refs,
                &mut machine.samples,
                &mut machine.controls,
            ];
            for list in lists.into_iter().flatten() {
                list.shrink_to_fit();
            }
            if let Some(displays) = &mut machine.displays {
                displays.shrink_to_fit();
            }
            if let Some(features) = &mut machine.features {
                features.shrink_to_fit();
            }
        }
        let roms = &self.roms;
        let matchable =
            || (roms.iter().enumerate()).filter(|(_, r)| r.status != DumpStatus::NoDump);
        self.by_name = Index::new(|| roms.iter().enumerate().map(|(i, r)| (r.name.clone(), i)));
        self.by_size_crc =
            Index::new(|| matchable().filter_map(|(i, r)| Some(((r.size, r.crc.clone()?), i))));
        self.by_size_without_crc = Index::new(|| {
            (matchable().filter(|(_, r)| r.crc.is_none() && !r.disk)).map(|(i, r)| (r.size, i))
        });
    }

    /// The format of the DAT `reader` reads, by its root element as [`Dat::parse`] finds it: the first element at the
    /// top level, however long the prologue before it. `None` when that root is no element this reader knows, when
    /// there is none, when the DAT doesn't open with markup, as a ClrMamePro DAT doesn't, or when the XML breaks
    /// before it. A DAT that doesn't open with markup is read no further than the piece that shows it. Only an I/O error is an
    /// error.
    pub fn format_of(reader: impl BufRead) -> Result<Option<DatFormat>, Error> {
        Ok(Dat::identity_of(reader)?.map(|identity| identity.format))
    }

    /// How the DAT `reader` reads opens: the bytes read past its BOM and any whitespace, to be read before the rest,
    /// and whether they open with markup. It reads until it has seen the whole BOM, if any, and the first other byte,
    /// or the end, however few bytes each read gives, and no further than the piece that holds that byte.
    fn opening(reader: &mut impl Read) -> std::io::Result<(Vec<u8>, bool)> {
        let mut head = Vec::new();
        let mut piece = [0; 4 << 10];
        let (mut past_bom, mut ended) = (false, false);
        loop {
            if !past_bom && (head.len() >= 3 || ended) {
                head.drain(..bom_len(&head));
                past_bom = true;
            }
            if past_bom {
                head.drain(..space_len(&head));
                if let Some(&first) = head.first() {
                    return Ok((head, opens_markup(first)));
                }
            }
            if ended {
                return Ok((head, false));
            }
            match reader.read(&mut piece) {
                Ok(0) => ended = true,
                Ok(n) => head.extend_from_slice(&piece[..n]),
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err),
            }
        }
    }

    /// The DAT Provider its format and header signal, or `None` when unknown.
    pub fn provider(&self) -> Option<&'static str> {
        self.provider_as(self.format)
    }

    /// The DAT Provider its header signals for a DAT of `format`.
    fn provider_as(&self, format: DatFormat) -> Option<&'static str> {
        recognise_provider(
            format,
            HeaderClaims {
                homepage: claim(self.homepage.as_deref()),
                url: claim(self.url.as_deref()),
                author: claim(self.author.as_deref()),
            },
        )
    }

    /// Whether it is an Arcade DAT, by which DAT it is (ADR 0027, amendment of 2026-12-05): MAME's ListXML, or
    /// FinalBurn Neo's arcade DAT, never another Logiqx DAT, whatever its entries look like.
    pub fn is_arcade(&self) -> bool {
        is_arcade_dat(self.format, self.provider(), &self.name)
    }

    /// Which DAT the DAT `reader` reads is, by its root element and, for Logiqx, its header, read no further than the
    /// header; `None` where [`Dat::format_of`] finds no format. Only an I/O error is an error.
    pub fn identity_of(mut reader: impl BufRead) -> Result<Option<DatIdentity>, Error> {
        let (head, markup) =
            Dat::opening(&mut reader).map_err(|err| Error::Dat(err.to_string()))?;
        if !markup {
            return Ok(None);
        }
        let mut reader = quick_xml::Reader::from_reader(Cursor::new(head).chain(reader));
        let mut buf = Vec::new();
        let mut stack: Vec<String> = Vec::new();
        let (mut name, mut author, mut homepage, mut url) =
            (String::new(), String::new(), String::new(), String::new());
        let logiqx = |name: String, author: &str, homepage: &str, url: &str| {
            let claims = HeaderClaims {
                homepage: claim(Some(homepage)),
                url: claim(Some(url)),
                author: claim(Some(author)),
            };
            Some(DatIdentity {
                format: DatFormat::Logiqx,
                provider: recognise_provider(DatFormat::Logiqx, claims),
                name,
            })
        };
        loop {
            let event = match reader.read_event_into(&mut buf) {
                Ok(event) => event,
                Err(quick_xml::Error::Io(err)) => return Err(Error::Dat(err.to_string())),
                Err(_) if stack.is_empty() => return Ok(None),
                Err(_) => break,
            };
            match &event {
                Event::Start(e) | Event::Empty(e) if stack.is_empty() => {
                    let a = attrs(e)?;
                    let format = root_format(e);
                    let other = |name: String| {
                        format.map(|format| DatIdentity {
                            format,
                            provider: recognise_provider(format, HeaderClaims::default()),
                            name,
                        })
                    };
                    match format {
                        Some(DatFormat::Logiqx) if matches!(event, Event::Start(_)) => {}
                        Some(DatFormat::Logiqx) => return Ok(logiqx(name, "", "", "")),
                        Some(DatFormat::Listxml) => return Ok(other("MAME".into())),
                        _ => return Ok(other(a.get("name").cloned().unwrap_or_default())),
                    }
                    stack.push(e.local_name().as_ref().to_string());
                }
                Event::Start(e) => {
                    let tag = e.local_name().as_ref().to_string();
                    if matches!(tag.as_str(), "game" | "machine") {
                        break;
                    }
                    stack.push(tag);
                }
                Event::End(_) => {
                    if stack.pop().as_deref() == Some("header") || stack.is_empty() {
                        break;
                    }
                }
                Event::Eof => break,
                event => {
                    let in_header = stack.len() >= 2 && stack[stack.len() - 2] == "header";
                    let field = match stack.last().map(String::as_str) {
                        Some("name") if in_header => &mut name,
                        Some("author") if in_header => &mut author,
                        Some("homepage") if in_header => &mut homepage,
                        Some("url") if in_header => &mut url,
                        _ => {
                            buf.clear();
                            continue;
                        }
                    };
                    field.push_str(&text_of(event).unwrap_or_default());
                }
            }
            buf.clear();
        }
        Ok(logiqx(name, &author, &homepage, &url))
    }

    /// Whether any of its machines says anything of `signal`: if none does, a filter on it is unavailable for this
    /// DAT (ADR 0027). Where it is carried, a machine that doesn't know it still says nothing, and a filter on it
    /// keeps that machine.
    pub fn carries(&self, signal: Signal) -> bool {
        self.machines.iter().any(|m| m.knows(signal))
    }

    /// Refuses a DAT that can't be imported, naming the file at `path` and why: one whose format gives it no native
    /// name, and HBMAME's ListXML, which shares MAME's `<mame>` root but is never a revision of MAME's DAT (ADR 0027,
    /// amendment of 2026-12-05).
    pub fn check_importable(&self, path: &Path) -> Result<(), Error> {
        if self.format == DatFormat::Listxml
            && let Some(version) = hbmame_version(&self.version)
        {
            return Err(Error::Dat(format!(
                "{}: this is HBMAME's ListXML (build {version}), not MAME's. HBMAME isn't supported yet, so it isn't \
                 imported.",
                path.display()
            )));
        }
        if !self.name.trim().is_empty() {
            return Ok(());
        }
        let missing = match self.format {
            DatFormat::Logiqx => "its header has no <name>",
            DatFormat::Listxml => "it has no name",
            DatFormat::SoftwareList => "its <softwarelist> has no name attribute",
        };
        Err(Error::Dat(format!(
            "{}: the DAT has no name to know it by: {missing}",
            path.display()
        )))
    }

    /// Handles an opening or empty tag inside the root and returns its name.
    fn open(&mut self, e: &BytesStart, root: Option<DatFormat>) -> Result<String, Error> {
        let tag = e.local_name().as_ref().to_string();
        match (root, tag.as_str()) {
            (Some(format @ (DatFormat::Logiqx | DatFormat::Listxml)), "game" | "machine") => {
                self.start_game(e)?;
                let a = attrs(e)?;
                let machine = match format {
                    DatFormat::Listxml => Machine::listxml(),
                    _ => Machine::default(),
                };
                let flag = |key: &str, default: Option<bool>| yes(&a, key).or(default);
                let mut text = |key: &str| Some(intern(&mut self.texts, a.get(key)?.as_str()));
                self.machines.push(Machine {
                    romof: text("romof"),
                    is_bios: flag("isbios", machine.is_bios),
                    is_device: flag("isdevice", machine.is_device),
                    is_mechanical: flag("ismechanical", machine.is_mechanical),
                    runnable: flag("runnable", machine.runnable),
                    sample_of: text("sampleof"),
                    source_file: text("sourcefile"),
                    ..machine
                });
            }
            (Some(DatFormat::SoftwareList), "software") => {
                self.start_game(e)?;
                self.machines.push(Machine::default());
            }
            // A software list's unnamed ROM has no file of its own: it reads on in the file of the named ROM before
            // it. As MAME's rom_file_size measures that file, one that continues or skips reads on from where the
            // last read ended, and one that reloads reads again from the start; the file is as large as the
            // furthest any read reaches. Any other, such as a fill, reads no file, and ends the run.
            (Some(DatFormat::SoftwareList), "rom") if !attrs(e)?.contains_key("name") => {
                let a = attrs(e)?;
                let read = |pos: u64| -> Result<u64, Error> {
                    a.get("size")
                        .and_then(|s| parse_size(s))
                        .map(|size| pos + size)
                        .ok_or_else(|| {
                            Error::Dat("a rom read in its file has no valid size".into())
                        })
                };
                self.extent = match (self.extent, a.get("loadflag").map(String::as_str)) {
                    (Some((pos, max)), Some("continue" | "ignore")) => Some((read(pos)?, max)),
                    (Some((_, max)), Some("reload" | "reload_plain")) => Some((read(0)?, max)),
                    _ => None,
                };
                if let Some((pos, max)) = self.extent
                    && pos > max
                {
                    self.extent = Some((pos, pos));
                    if let Some(rom) = self.roms.last_mut() {
                        rom.size = pos;
                    }
                }
            }
            (Some(_), "rom") => self.add_rom(e)?,
            // Disks come only from an Arcade DAT's machines (ADR 0026's amendment; ADR 0027's of 2026-12-05). A
            // Logiqx DAT's header comes before its games, so which DAT it is is known by its first disk.
            (Some(DatFormat::Listxml), "disk") => self.add_disk(e)?,
            (Some(DatFormat::Logiqx), "disk")
                if is_arcade_dat(
                    DatFormat::Logiqx,
                    self.provider_as(DatFormat::Logiqx),
                    &self.name,
                ) =>
            {
                self.add_disk(e)?
            }
            // An Arcade DAT in Logiqx says a screen's orientation by `<video>`, where ListXML says its rotation by
            // `<display>`: vertical is a quarter turn. A game without one says nothing of its screen.
            (Some(DatFormat::Logiqx), "video")
                if is_arcade_dat(
                    DatFormat::Logiqx,
                    self.provider_as(DatFormat::Logiqx),
                    &self.name,
                ) =>
            {
                let Some(machine) = self.machines.last_mut() else {
                    return Ok(tag);
                };
                let mut a = attrs(e)?;
                let rotate = match a.get("orientation").map(String::as_str) {
                    Some("vertical") => Some(90),
                    Some("horizontal") => Some(0),
                    _ => None,
                };
                machine.displays.get_or_insert_default().push(Display {
                    kind: a.remove("screen").map(|t| intern(&mut self.texts, t)),
                    rotate,
                });
            }
            (
                Some(DatFormat::Logiqx | DatFormat::Listxml),
                "device_ref" | "sample" | "driver" | "display" | "input" | "control"
                | "softwarelist" | "feature",
            ) => {
                let Some(machine) = self.machines.last_mut() else {
                    return Ok(tag);
                };
                let mut a = attrs(e)?;
                let mut text = |key: &str| Some(intern(&mut self.texts, a.remove(key)?));
                match tag.as_str() {
                    "device_ref" => machine
                        .device_refs
                        .get_or_insert_default()
                        .extend(text("name")),
                    "sample" => machine.samples.get_or_insert_default().extend(text("name")),
                    "driver" => {
                        let status = |key: &str| a.get(key).and_then(|v| driver_status(v));
                        machine.driver = Some(Driver {
                            status: status("status"),
                            emulation: status("emulation"),
                        });
                    }
                    "display" => machine.displays.get_or_insert_default().push(Display {
                        kind: text("type"),
                        rotate: number(&a, "rotate"),
                    }),
                    // A count left out keeps ListXML's 0, where MAME leaves out no coins; in Logiqx it stays unknown.
                    "input" => {
                        machine.players = number(&a, "players").or(machine.players);
                        machine.coins = number(&a, "coins").or(machine.coins);
                    }
                    "control" => machine
                        .controls
                        .get_or_insert_default()
                        .extend(text("type")),
                    "softwarelist" => machine.has_software_list = Some(true),
                    "feature" => {
                        if let Some(kind) = text("type") {
                            machine.features.get_or_insert_default().push(Feature {
                                kind,
                                status: text("status"),
                                overall: text("overall"),
                            });
                        }
                    }
                    _ => unreachable!("matched above"),
                }
            }
            (Some(DatFormat::Logiqx), "clrmamepro") if self.games.is_empty() => {
                if let Some(rule) = attrs(e)?.remove("header") {
                    self.header_rule = Some(rule);
                }
            }
            _ => {}
        }
        Ok(tag)
    }

    fn start_game(&mut self, e: &BytesStart) -> Result<(), Error> {
        let a = attrs(e)?;
        let name = a
            .get("name")
            .ok_or_else(|| Error::Dat("a game has no name".into()))?;
        self.game_by_name.insert(name.clone(), self.games.len());
        self.games.push(name.clone());
        self.descriptions.push(String::new());
        self.cloneof.push(a.get("cloneof").cloned());
        self.extent = None;
        Ok(())
    }

    fn add_rom(&mut self, e: &BytesStart) -> Result<(), Error> {
        let a = attrs(e)?;
        let name = a
            .get("name")
            .ok_or_else(|| Error::Dat("a rom has no name".into()))?
            .clone();
        let size = a
            .get("size")
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Error::Dat(format!("rom {name} has no valid size")))?;
        let rom = self.listed(&a, "rom", name, a.get("merge").cloned())?;
        let mut lower = |k: &str| Some(intern(&mut self.texts, a.get(k)?.to_ascii_lowercase()));
        let rom = Rom {
            size,
            crc: lower("crc"),
            md5: lower("md5"),
            sha1: lower("sha1"),
            sha256: lower("sha256"),
            ..rom
        };
        self.extent = Some((rom.size, rom.size));
        self.roms.push(rom);
        Ok(())
    }

    /// Adds a `<disk>` as a Disk of the last Game: a ROM named for its CHD, which a DAT gives no size, found by its
    /// name or by the SHA-1 a CHD's header records.
    fn add_disk(&mut self, e: &BytesStart) -> Result<(), Error> {
        let a = attrs(e)?;
        let chd = |name: &String| format!("{name}.chd");
        let name = chd(a
            .get("name")
            .ok_or_else(|| Error::Dat("a disk has no name".into()))?);
        let rom = self.listed(&a, "disk", name, a.get("merge").map(chd))?;
        self.extent = None;
        let sha1 = a.get("sha1").map(|v| v.to_ascii_lowercase());
        // No CHD matches a nodump Disk, whatever the DAT lists beside it (ADR 0025).
        if let Some(sha1) = sha1.as_ref().filter(|_| rom.status != DumpStatus::NoDump) {
            self.by_disk_sha1
                .entry(sha1.clone())
                .or_default()
                .push(self.roms.len());
        }
        self.roms.push(Rom {
            sha1: sha1.map(|sha1| intern(&mut self.texts, sha1)),
            disk: true,
            ..rom
        });
        Ok(())
    }

    /// A ROM of the last Game named `name`, with what its `element`'s attributes `a` say of it beside its size and
    /// checksums, which it leaves out.
    fn listed(
        &mut self,
        a: &HashMap<String, String>,
        element: &str,
        name: String,
        merge: Option<String>,
    ) -> Result<Rom, Error> {
        let game = self
            .games
            .len()
            .checked_sub(1)
            .ok_or_else(|| Error::Dat(format!("a {element} is outside any game")))?;
        Ok(Rom {
            game,
            name: intern(&mut self.texts, name),
            size: 0,
            crc: None,
            md5: None,
            sha1: None,
            sha256: None,
            merge: merge.map(|merge| intern(&mut self.texts, merge)),
            status: DumpStatus::parse(a.get("status").map(String::as_str)),
            optional: yes(a, "optional").unwrap_or(false),
            disk: false,
        })
    }

    /// The built-in Header Rule the header names; none if it names none, or one Stage Select does not know.
    pub fn header(&self) -> Option<HeaderRule> {
        self.header_rule.as_deref().and_then(HeaderRule::named)
    }

    /// What a Build expects of `rom`, one of this DAT's ROMs: its size and checksums, and the Header Rule they leave
    /// a Header out under.
    pub fn expected(&self, rom: &Rom) -> stage_select_api::build::ExpectedRom {
        let text = |given: &Option<Text>| given.as_ref().map(Text::to_string);
        stage_select_api::build::ExpectedRom {
            name: rom.name.to_string(),
            size: rom.size,
            crc: text(&rom.crc),
            md5: text(&rom.md5),
            sha1: text(&rom.sha1),
            sha256: text(&rom.sha256),
            header: self.header(),
        }
    }

    /// The index of the Game named `name`.
    pub fn game_index(&self, name: &str) -> Option<usize> {
        self.game_by_name.get(name).copied()
    }

    /// The Games whose ZIPs and folders count as Game `game`'s own (ADR 0025): itself, its `cloneof` parent, and each
    /// Game up its `romof` chain to its BIOS, in the order the walk reaches them.
    pub fn ancestors(&self, game: usize) -> Vec<usize> {
        self.reach(game, |g| {
            (self.cloneof[g].as_deref().into_iter())
                .chain(self.machines[g].romof.as_deref())
                .collect()
        })
    }

    /// Game `game`'s Dependencies (ADR 0025): every BIOS or device it reaches through `romof` and `device_ref`,
    /// transitively, in DAT order. A Game whose entry doesn't say it is a BIOS or a device is no Dependency, though the
    /// walk goes on through it.
    pub fn dependencies(&self, game: usize) -> Vec<usize> {
        let mut found: Vec<usize> = self
            .reach(game, |g| {
                let m = &self.machines[g];
                m.romof
                    .iter()
                    .chain(m.device_refs.iter().flatten())
                    .map(Text::as_str)
                    .collect()
            })
            .into_iter()
            .filter(|&g| {
                let m = &self.machines[g];
                g != game && (m.is_bios == Some(true) || m.is_device == Some(true))
            })
            .collect();
        found.sort_unstable();
        found
    }

    /// `game` and every Game reached from it through the Games `next` names, each once, in the order reached. A name
    /// the DAT has no Game of is passed over.
    fn reach<'a>(&'a self, game: usize, next: impl Fn(usize) -> Vec<&'a str>) -> Vec<usize> {
        let mut reached = vec![game];
        let mut seen = HashSet::from([game]);
        let mut i = 0;
        while let Some(&g) = reached.get(i) {
            for name in next(g) {
                if let Some(n) = self.game_index(name)
                    && seen.insert(n)
                {
                    reached.push(n);
                }
            }
            i += 1;
        }
        reached
    }

    /// The ROMs each Game's ZIP or folder holds under `layout` (ADR 0026), by the Game's index, each by its index in
    /// DAT order, its own first; none for a Game the layout gives no container of its own, a merged clone. A DAT other
    /// than an Arcade DAT has no Set Layout, so `layout` is none for it and each Game holds the ROMs it lists. Under a
    /// layout no container holds a Disk, which stays in a folder named for its family's parent whatever the layout,
    /// and no container holds two ROMs under one name: the first wins, and each other is in the second list, with the
    /// Game whose container leaves it out.
    ///
    /// Non-merged: every ROM the Game lists and every ROM of each of its Dependencies. Split: the ROMs the Game lists
    /// that it shares with no ancestor (no `merge=` that names a ROM of the Game it is `romof`). Merged: a parent holds
    /// what split gives it and each of its clones.
    pub fn laid_out(&self, layout: Option<SetLayout>) -> Laid {
        self.laid_out_apart(layout, |_| false)
    }

    /// As [`Dat::laid_out`], with each Game for which `kept_apart` holds, by its index, kept apart from the others, as
    /// a Placed Game is in a Library Folder (ADR 0026), and each clone of it, which has no parent beside it to share ROMs
    /// with: under any layout each is laid out apart, non-merged, and a merged parent holds none of its ROMs.
    pub fn laid_out_apart(
        &self,
        layout: Option<SetLayout>,
        kept_apart: impl Fn(usize) -> bool,
    ) -> Laid {
        let mut roms_of: Vec<Vec<usize>> = vec![Vec::new(); self.games.len()];
        for (r, rom) in self.roms.iter().enumerate() {
            roms_of[rom.game].push(r);
        }
        let Some(layout) = layout else {
            return Laid {
                roms: roms_of.into_iter().map(Some).collect(),
                left_out: Vec::new(),
                roots: (0..self.roms.len()).collect(),
                apart: vec![false; self.games.len()],
            };
        };
        let roots: Vec<usize> = (0..self.roms.len()).map(|r| self.shared_root(r)).collect();
        let own = |g: usize| roms_of[g].iter().copied().filter(|&r| !self.roms[r].disk);
        let unshared = |g: usize| own(g).filter(|&r| self.shared_with(r).is_none());
        let mut left_out = Vec::new();
        let mut gather = |g: usize, from: &mut dyn Iterator<Item = usize>| {
            self.gather(g, from, &|r| roots[r], &mut left_out)
        };
        let parents: Vec<Option<usize>> = (0..self.games.len())
            .map(|g| self.family_parent(g))
            .collect();
        let mut clones: Vec<Vec<usize>> = vec![Vec::new(); self.games.len()];
        for (c, parent) in parents.iter().enumerate() {
            if let Some(p) = parent {
                clones[*p].push(c);
            }
        }
        let apart: Vec<bool> = (0..self.games.len())
            .map(|g| kept_apart(g) || parents[g].is_some_and(&kept_apart))
            .collect();
        let mut roms = Vec::with_capacity(self.games.len());
        for g in 0..self.games.len() {
            let layout = match apart[g] {
                true => SetLayout::NonMerged,
                false => layout,
            };
            roms.push(match layout {
                SetLayout::NonMerged => {
                    let deps = self.dependencies(g);
                    let mut all = own(g).chain(deps.into_iter().flat_map(|d| own(d)));
                    Some(gather(g, &mut all))
                }
                SetLayout::Split => Some(gather(g, &mut unshared(g))),
                SetLayout::Merged => match parents[g] {
                    Some(_) => None,
                    None => {
                        let mut all = unshared(g).chain(
                            clones[g]
                                .iter()
                                .filter(|&&c| !apart[c])
                                .flat_map(|&c| unshared(c)),
                        );
                        Some(gather(g, &mut all))
                    }
                },
            });
        }
        Laid {
            roms,
            left_out,
            roots,
            apart,
        }
    }

    /// The ROMs of `from` one container of Game `g` holds, in order: the first of each name and of each root, each
    /// ROM `roots` gives the root of ([`Laid::roots`]). Each other ROM of a name held already, but not alike it, is
    /// pushed to `left_out`, with `g`.
    fn gather(
        &self,
        g: usize,
        from: &mut dyn Iterator<Item = usize>,
        roots: &dyn Fn(usize) -> usize,
        left_out: &mut Vec<(usize, usize)>,
    ) -> Vec<usize> {
        let mut held: Vec<usize> = Vec::new();
        let mut named: HashMap<&str, usize> = HashMap::new();
        let mut rooted: HashSet<usize> = HashSet::new();
        for r in from {
            let rom = &self.roms[r];
            match named.get(rom.name.as_str()) {
                // A nodump ROM gives no checksum, so is alike any ROM of its size; one a file can match stands
                // in for it, and is left out only when they differ in size.
                Some(&h)
                    if self.roms[h].status == DumpStatus::NoDump
                        && rom.status != DumpStatus::NoDump =>
                {
                    if !alike(&self.roms[h], rom) {
                        left_out.push((g, h));
                    }
                    if let Some(at) = held.iter().position(|&x| x == h) {
                        held[at] = r;
                    }
                    named.insert(&rom.name, r);
                    rooted.insert(roots(r));
                }
                Some(&h) if alike(&self.roms[h], rom) => {}
                Some(_) => left_out.push((g, r)),
                None if rooted.contains(&roots(r)) => {}
                None => {
                    named.insert(&rom.name, r);
                    rooted.insert(roots(r));
                    held.push(r);
                }
            }
        }
        held
    }

    /// The ROMs Game `game`'s self-contained ZIP holds, as a non-merged layout lays it out ([`Dat::laid_out`]): every
    /// ROM it lists and every ROM of each of its Dependencies, its own first, each name once. No Disk is one.
    pub fn self_contained(&self, game: usize) -> Vec<usize> {
        let own = |g: usize| self.roms_of_game(g).filter(|&r| !self.roms[r].disk);
        let mut all = own(game).chain(self.dependencies(game).into_iter().flat_map(own));
        self.gather(game, &mut all, &|r| self.shared_root(r), &mut Vec::new())
    }

    /// The ROMs Game `game` lists, by their indices: a DAT lists each Game's ROMs together, in the order of its Games.
    pub fn roms_of_game(&self, game: usize) -> std::ops::Range<usize> {
        let from = self.roms.partition_point(|rom| rom.game < game);
        from..self.roms.partition_point(|rom| rom.game <= game)
    }

    /// The ROM of the Game ROM `r`'s Game is `romof` that `r` shares (`merge=`): the one of that name, alike.
    pub fn shared_with(&self, r: usize) -> Option<usize> {
        let rom = &self.roms[r];
        let merge = rom.merge.as_deref()?;
        let romof = self.game_index(self.machines[rom.game].romof.as_deref()?)?;
        self.roms_named(merge)
            .iter()
            .copied()
            .find(|&s| self.roms[s].game == romof && alike(&self.roms[s], rom))
    }

    /// Where following ROM `r`'s `merge=` up the Games it is `romof` ends: the ROM it is shared from at the top.
    pub fn shared_root(&self, r: usize) -> usize {
        let mut at = r;
        let mut seen = HashSet::from([r]);
        while let Some(up) = self.shared_with(at)
            && seen.insert(up)
        {
            at = up;
        }
        at
    }

    /// The parent of Game `g`'s family, as `cloneof` names it, up to a Game that is no clone; none for a parent, or
    /// a clone whose parent the DAT doesn't list.
    pub fn family_parent(&self, g: usize) -> Option<usize> {
        let mut at = g;
        let mut seen = HashSet::from([g]);
        while let Some(up) = self.cloneof[at].as_deref().and_then(|p| self.game_index(p))
            && seen.insert(up)
        {
            at = up;
        }
        (at != g).then_some(at)
    }

    pub fn roms_named(&self, name: &str) -> &[usize] {
        self.by_name.get(name)
    }

    /// The Disks a CHD whose header records `sha1`, as lowercase hex, matches.
    pub fn disks_with_sha1(&self, sha1: &str) -> &[usize] {
        self.by_disk_sha1.get(sha1).map_or(&[], Vec::as_slice)
    }

    /// Where a merged CHD set keeps the Disk `disk`'s CHD, `<folder>/<file>`: under the name the furthest of its
    /// Game's ancestors that lists it gives it, its parent or BIOS (ADR 0025), in the folder of that one's family.
    /// A Game listing several Disks of one SHA-1 keeps a CHD for each: its nth of them is that ancestor's nth, or, where
    /// the ancestor lists fewer, its own.
    pub fn disk_home(&self, disk: &Rom) -> String {
        // A Disk without a SHA-1, a nodump one, is listed by no ancestor: it is its own Game's.
        let sha1 = disk.sha1.as_deref().unwrap_or_default();
        let alike = |game: usize| {
            self.disks_with_sha1(sha1)
                .iter()
                .map(|r| &self.roms[*r])
                .filter(move |d| d.game == game)
        };
        let nth = alike(disk.game)
            .position(|d| d.name == disk.name)
            .unwrap_or(0);
        let (holder, name) = self
            .ancestors(disk.game)
            .into_iter()
            .rev()
            .find(|&a| alike(a).next().is_some())
            .and_then(|a| alike(a).nth(nth).map(|d| (a, d.name.as_str())))
            .unwrap_or((disk.game, disk.name.as_str()));
        let family = self.cloneof[holder]
            .as_deref()
            .unwrap_or(&self.games[holder]);
        format!("{family}/{name}")
    }

    /// Whether Game `game` lists a Disk named `name`.
    pub fn lists_disk(&self, game: &str, name: &str) -> bool {
        self.roms_named(name)
            .iter()
            .any(|r| self.roms[*r].disk && self.games[self.roms[*r].game] == game)
    }

    /// Whether the DAT lists any Disk, so that a `.chd` file in a Source Set is read as one.
    pub fn has_disks(&self) -> bool {
        self.roms.iter().any(|r| r.disk)
    }

    /// The ROMs a payload of this size and CRC32 could match, never a nodump one; each must still be compared in full.
    pub fn candidates(&self, size: u64, crc: &str) -> impl Iterator<Item = usize> + '_ {
        let with_crc = self.by_size_crc.get(&(size, Text::from(crc)));
        let without_crc = self.by_size_without_crc.get(&size);
        with_crc.iter().chain(without_crc).copied()
    }
}
