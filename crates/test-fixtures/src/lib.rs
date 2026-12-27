//! The fixture writers the integration tests share: ZIPs, TorrentZips, Logiqx DATs, MAME ListXMLs and CHDs, built from
//! synthetic payloads at test time. A dev-dependency only, never shipped.
//!
//! Each writer's output is byte for byte what the copies it replaced wrote, so the tests that read it see the same
//! files.

use std::fs;
use std::io::{Cursor, Seek, Write};
use std::path::{Path, PathBuf};

use sha1::Digest;
use stage_select_engine::torrentzip;

pub mod chd;
pub mod disc;

/// A ROM as a DAT lists it: the checksums are computed from `payload` at test time.
pub struct RomSpec {
    pub name: &'static str,
    pub payload: Vec<u8>,
    pub sha256: bool,
    pub crc: bool,
    /// Whether it is listed with its SHA-1.
    pub sha1: bool,
    /// Whether its Game may run without it (`optional="yes"`).
    pub optional: bool,
}

/// A ROM listed with every checksum.
pub fn rom(name: &'static str, payload: &[u8]) -> RomSpec {
    RomSpec {
        name,
        payload: payload.to_vec(),
        sha256: true,
        crc: true,
        sha1: true,
        optional: false,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The `<rom>` element a DAT lists `r` with: `optional="yes"` when `r.optional` is on, its size, CRC-32 and MD5 unless
/// `r.crc` is off, SHA-1 unless `r.sha1` is off, and SHA-256 when `r.sha256` is on.
pub fn rom_xml(r: &RomSpec) -> String {
    let p = &r.payload;
    let mut checksums = String::new();
    if r.crc {
        checksums += &format!(
            r#" crc="{:08x}" md5="{}""#,
            crc32fast::hash(p),
            hex(&md5::Md5::digest(p))
        );
    }
    if r.sha1 {
        checksums += &format!(r#" sha1="{}""#, hex(&sha1::Sha1::digest(p)));
    }
    if r.sha256 {
        checksums += &format!(r#" sha256="{}""#, hex(&sha2::Sha256::digest(p)));
    }
    let optional = if r.optional { r#" optional="yes""# } else { "" };
    format!(
        r#"<rom name="{}"{optional} size="{}"{checksums}/>"#,
        r.name,
        p.len()
    )
}

/// The `<rom>` element MAME's ListXML lists `payload` with as `name`: its size, CRC-32 and SHA-1, after
/// `merge="…"` when it merges from its parent's ROM of that name.
pub fn mame_rom_xml(name: &str, merge: Option<&str>, payload: &[u8]) -> String {
    let merge = merge
        .map(|m| format!(r#" merge="{m}""#))
        .unwrap_or_default();
    format!(
        r#"<rom name="{name}"{merge} size="{}" crc="{:08x}" sha1="{}"/>"#,
        payload.len(),
        crc32fast::hash(payload),
        hex(&sha1::Sha1::digest(payload))
    )
}

/// A Logiqx DAT's file name and header. The default is `test.dat`, a No-Intro revision `20260101-000000` of
/// `Test - System`.
pub struct Dat<'a> {
    pub file: &'a str,
    pub name: &'a str,
    pub version: &'a str,
    /// `No-Intro` and `Redump` are named in the header the way their DATs name them; any other provider leaves the
    /// header naming none.
    pub provider: &'a str,
    /// The Header Rule the header names (`<clrmamepro header="…"/>`), as No-Intro's headerless DATs do.
    pub header_rule: Option<&'a str>,
}

impl Default for Dat<'_> {
    fn default() -> Self {
        Dat {
            file: "test.dat",
            name: "Test - System",
            version: "20260101-000000",
            provider: "No-Intro",
            header_rule: None,
        }
    }
}

/// Writes `dat` to `dir/<dat.file>` with `games`, each a name, the parent it is a clone of (`cloneof`) and its ROMs,
/// and returns its path.
pub fn write_logiqx(dir: &Path, dat: &Dat, games: &[(&str, Option<&str>, &[RomSpec])]) -> PathBuf {
    let Dat {
        file,
        name,
        version,
        provider,
        header_rule,
    } = dat;
    let clrmamepro = header_rule
        .map(|r| format!("    <clrmamepro header=\"{r}\"/>\n"))
        .unwrap_or_default();
    let homepage = match *provider {
        "No-Intro" => "    <homepage>No-Intro</homepage>\n",
        "Redump" => "    <homepage>redump.org</homepage>\n",
        _ => "",
    };
    let mut xml = format!(
        r#"<?xml version="1.0"?>
<datafile>
  <header>
    <name>{name}</name>
    <version>{version}</version>
{homepage}{clrmamepro}  </header>
"#
    );
    for (game, parent, roms) in games {
        let cloneof = parent
            .map(|p| format!(" cloneof=\"{p}\""))
            .unwrap_or_default();
        xml.push_str(&format!("  <game name=\"{game}\"{cloneof}>\n"));
        for r in *roms {
            xml.push_str(&format!("    {}\n", rom_xml(r)));
        }
        xml.push_str("  </game>\n");
    }
    xml.push_str("</datafile>\n");
    let path = dir.join(file);
    fs::write(&path, xml).unwrap();
    path
}

/// A ListXML machine: what its tag says beside its name, as written (such as `cloneof="p" romof="p"` or
/// `isdevice="yes"`), its ROMs, and the devices it names (`<device_ref>`).
pub struct MachineSpec {
    pub name: &'static str,
    pub attrs: &'static str,
    pub roms: Vec<RomSpec>,
    pub devices: &'static [&'static str],
}

/// Writes a MAME ListXML of `machines` to `dir/mame.xml` and returns its path.
pub fn write_listxml(dir: &Path, machines: &[MachineSpec]) -> PathBuf {
    let machines: Vec<_> = machines
        .iter()
        .map(|m| {
            let roms = m.roms.iter().map(|r| format!("    {}\n", rom_xml(r)));
            let devices = m
                .devices
                .iter()
                .map(|d| format!("    <device_ref name=\"{d}\"/>\n"));
            (m.name, m.attrs, roms.chain(devices).collect::<String>())
        })
        .collect();
    let path = dir.join("mame.xml");
    fs::write(&path, mame(&machines)).unwrap();
    path
}

/// A MAME ListXML of `machines`, each a name, what its tag says beside it, and a body written as given on the lines
/// after its description.
pub fn listxml(machines: &[(&str, &str, impl AsRef<str>)]) -> String {
    listxml_built("0.289 (mame0289)", machines)
}

/// As [`listxml`], with `build` as its root's `build`, as MAME's `-listxml` or another emulator's writes it.
pub fn listxml_built(build: &str, machines: &[(&str, &str, impl AsRef<str>)]) -> String {
    let machines: Vec<_> = machines
        .iter()
        .map(|(name, attrs, body)| (*name, *attrs, format!("{}\n", body.as_ref())))
        .collect();
    mame_built(build, &machines)
}

/// A FinalBurn Neo Logiqx DAT named `name`, with the header FinalBurn Neo's 1.0.0.02 DATs write (author `FinalBurn
/// Neo`, homepage and URL on `neo-source.com`), of `games`, each a name, what its tag says beside it, and a body written
/// as given on the lines after its description. Its arcade DAT is named `FinalBurn Neo - Arcade Games`.
pub fn finalburn_neo(name: &str, games: &[(&str, &str, impl AsRef<str>)]) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0"?>
<!DOCTYPE datafile PUBLIC "-//FinalBurn Neo//DTD ROM Management Datafile//EN" "http://www.logiqx.com/Dats/datafile.dtd">

<datafile>
	<header>
		<name>{name}</name>
		<description>FinalBurn Neo v1.0.0.02 Games</description>
		<category>Standard DatFile</category>
		<version>1.0.0.02</version>
		<author>FinalBurn Neo</author>
		<homepage>https://neo-source.com/</homepage>
		<url>https://neo-source.com/</url>
		<clrmamepro forcenodump="ignore"/>
	</header>
"#
    );
    for (game, attrs, body) in games {
        xml += &format!(
            "\t<game name=\"{game}\" {attrs}>\n\t\t<description>{game}</description>\n{}\n\t</game>\n",
            body.as_ref()
        );
    }
    xml += "</datafile>\n";
    xml
}

/// The ListXML of machines each with the lines of its body, each line ending in a newline.
fn mame(machines: &[(&str, &str, String)]) -> String {
    mame_built("0.289 (mame0289)", machines)
}

/// As [`mame`], built as `build`.
fn mame_built(build: &str, machines: &[(&str, &str, String)]) -> String {
    let mut xml = format!("<?xml version=\"1.0\"?>\n<mame build=\"{build}\">\n");
    for (name, attrs, lines) in machines {
        xml += &format!(
            "  <machine name=\"{name}\" {attrs}>\n    <description>{name}</description>\n{lines}  </machine>\n"
        );
    }
    xml += "</mame>\n";
    xml
}

/// Writes a MAME ListXML of `machines` machines shaped like MAME's own to `path`, streamed as it is generated, and
/// returns how many bytes it wrote. Families of four (a parent `mNNNNN` and three clones, each `romof` its parent and
/// sharing one ROM with it by `merge=`), three ROMs each, a BIOS and a device every parent names, a Disk on every
/// 25th parent, and, as MAME writes far more than a DAT reader keeps, a few KiB per machine of chips, displays,
/// inputs, DIP switches and ports. Its payloads are no file a test writes.
pub fn write_large_listxml(path: &Path, machines: usize) -> u64 {
    let file = fs::File::create(path).unwrap();
    let mut out = std::io::BufWriter::new(file);
    let rom = |name: &str, merge: Option<&str>, seed: &str| {
        let merge = merge
            .map(|m| format!(r#" merge="{m}""#))
            .unwrap_or_default();
        format!(
            r#"    <rom name="{name}"{merge} size="{}" crc="{:08x}" sha1="{}" region="maincpu" offset="0"/>"#,
            0x10000 + seed.len(),
            crc32fast::hash(seed.as_bytes()),
            hex(&sha1::Sha1::digest(seed.as_bytes()))
        )
    };
    let mut filler = String::new();
    filler += "    <chip type=\"cpu\" tag=\"maincpu\" name=\"Zilog Z80\" clock=\"3072000\"/>\n";
    filler += "    <chip type=\"audio\" tag=\"speaker\" name=\"Speaker\"/>\n";
    filler += "    <display tag=\"screen\" type=\"raster\" rotate=\"90\" width=\"224\" height=\"256\" \
               refresh=\"60.606061\" pixclock=\"6144000\" htotal=\"384\" hbend=\"0\" hbstart=\"256\" \
               vtotal=\"264\" vbend=\"16\" vbstart=\"240\"/>\n";
    filler += "    <sound channels=\"1\"/>\n";
    filler += "    <input players=\"2\" coins=\"2\">\n      <control type=\"joy\" player=\"1\" buttons=\"2\" \
               ways=\"8\"/>\n      <control type=\"joy\" player=\"2\" buttons=\"2\" ways=\"8\"/>\n    </input>\n";
    for d in 0..8 {
        filler += &format!(
            "    <dipswitch name=\"Switch {d}\" tag=\"DSW{d}\" mask=\"3\">\n      <diplocation name=\"SW1\" \
             number=\"{d}\"/>\n      <dipvalue name=\"Off\" value=\"0\" default=\"yes\"/>\n      <dipvalue \
             name=\"On\" value=\"1\"/>\n    </dipswitch>\n"
        );
    }
    for p in 0..4 {
        filler +=
            &format!("    <port tag=\":IN{p}\">\n      <analog mask=\"255\"/>\n    </port>\n");
    }
    filler += "    <driver status=\"good\" emulation=\"good\" savestate=\"supported\"/>\n";
    let mut written = 0u64;
    let mut put = |text: &str| {
        out.write_all(text.as_bytes()).unwrap();
        written += text.len() as u64;
    };
    put(
        "<?xml version=\"1.0\"?>\n<mame build=\"0.289 (mame0289)\" debug=\"no\" mameconfig=\"10\">\n",
    );
    put("  <machine name=\"bios0\" isbios=\"yes\">\n    <description>BIOS</description>\n");
    put(&format!(
        "{}\n  </machine>\n",
        rom("bios0.bin", None, "bios0")
    ));
    put(
        "  <machine name=\"dev0\" isdevice=\"yes\" runnable=\"no\">\n    <description>Device</description>\n",
    );
    put(&format!(
        "{}\n  </machine>\n",
        rom("dev0.bin", None, "dev0")
    ));
    for m in 0..machines {
        let parent = m - m % 4;
        let name = format!("m{m:05}");
        let family = format!("m{parent:05}");
        let attrs = match m == parent {
            true => r#" romof="bios0""#.to_owned(),
            false => format!(r#" cloneof="{family}" romof="{family}""#),
        };
        put(&format!(
            "  <machine name=\"{name}\" sourcefile=\"src/{family}.cpp\"{attrs}>\n    <description>Machine \
             {name}</description>\n    <year>1981</year>\n    <manufacturer>Maker</manufacturer>\n"
        ));
        let shared = format!("{family}.u1");
        let merge = (m != parent).then_some(shared.as_str());
        put(&format!("{}\n", rom(&shared, merge, &shared)));
        for r in 2..=3 {
            let own = format!("{name}.u{r}");
            put(&format!("{}\n", rom(&own, None, &own)));
        }
        if m == parent && m % 100 == 0 {
            let sha1 = hex(&sha1::Sha1::digest(name.as_bytes()));
            put(&format!(
                "    <disk name=\"{name}\" sha1=\"{sha1}\" region=\"ide:0:hdd\" index=\"0\" writable=\"no\"/>\n"
            ));
        }
        put("    <device_ref name=\"dev0\"/>\n");
        put(&filler);
        put("  </machine>\n");
    }
    put("</mame>\n");
    out.flush().unwrap();
    written
}

/// A generated non-merged arcade family (#499): one BIOS, `fambios`, with `bios_roms` ROMs, and `games` Games on it,
/// `g0000` on. Every fourth Game is a parent, and the three after it its clones, each listing its parent's graphics
/// under its parent's name. Each Game lists the BIOS's ROMs by `merge=`, as a ListXML does, and a non-merged ZIP of it
/// holds them, its parent's graphics, and a program of its own.
pub struct BiosFamily {
    pub bios_roms: usize,
    pub games: usize,
    /// Whether the BIOS's own ZIP is written.
    pub bios_zip: bool,
    /// When some, every Game whose number this divides has no ZIP: it is Missing, unless the BIOS's ZIP is there.
    pub absent_every: Option<usize>,
    /// Whether each Game's ZIP is written as TorrentZip, which a Build copies as it is.
    pub torrentzip: bool,
}

impl BiosFamily {
    /// The name of Game `g`.
    pub fn game(g: usize) -> String {
        format!("g{g:04}")
    }
}

/// Writes `family`'s ListXML to `dat_dir/family.xml` and its non-merged ZIPs to `set`, and returns the ListXML's path.
pub fn write_bios_family(dat_dir: &Path, set: &Path, family: &BiosFamily) -> PathBuf {
    let bios: Vec<(String, Vec<u8>)> = (0..family.bios_roms)
        .map(|r| (format!("bios{r}.u1"), format!("bios rom {r}").into_bytes()))
        .collect();
    let mut machines = vec![(
        "fambios".to_owned(),
        r#"isbios="yes""#.to_owned(),
        bios.iter()
            .map(|(name, payload)| format!("    {}\n", mame_rom_xml(name, None, payload)))
            .collect::<String>(),
    )];
    if family.bios_zip {
        let members: Vec<(&str, &[u8])> = bios
            .iter()
            .map(|(n, p)| (n.as_str(), p.as_slice()))
            .collect();
        write_zip(&set.join("fambios.zip"), &members);
    }
    for g in 0..family.games {
        let name = BiosFamily::game(g);
        let parent = BiosFamily::game(g - g % 4);
        let gfx = (
            format!("{parent}.gfx"),
            format!("{parent} graphics").into_bytes(),
        );
        let prog = (
            format!("{name}.prog"),
            format!("{name} program").into_bytes(),
        );
        let attrs = match g % 4 {
            0 => r#"romof="fambios""#.to_owned(),
            _ => format!(r#"cloneof="{parent}" romof="{parent}""#),
        };
        let mut body = String::new();
        for (n, p) in &bios {
            body += &format!("    {}\n", mame_rom_xml(n, Some(n), p));
        }
        let merge = (g % 4 != 0).then_some(gfx.0.as_str());
        body += &format!("    {}\n", mame_rom_xml(&gfx.0, merge, &gfx.1));
        body += &format!("    {}\n", mame_rom_xml(&prog.0, None, &prog.1));
        machines.push((name.clone(), attrs, body));
        if family.absent_every.is_some_and(|n| g % n == 0) {
            continue;
        }
        let mut members: Vec<(&str, &[u8])> = bios
            .iter()
            .map(|(n, p)| (n.as_str(), p.as_slice()))
            .collect();
        members.push((&gfx.0, &gfx.1));
        members.push((&prog.0, &prog.1));
        let zip = set.join(format!("{name}.zip"));
        match family.torrentzip {
            true => write_torrentzip(&zip, &members),
            false => write_zip(&zip, &members),
        }
    }
    let machines: Vec<(&str, &str, String)> = machines
        .iter()
        .map(|(n, a, b)| (n.as_str(), a.as_str(), b.clone()))
        .collect();
    let path = dat_dir.join("family.xml");
    fs::write(&path, mame(&machines)).unwrap();
    path
}

/// A ZIP of `members`, deflated, in memory.
pub fn zip_bytes(members: &[(&str, &[u8])]) -> Vec<u8> {
    zip_into(
        Cursor::new(Vec::new()),
        members,
        zip::CompressionMethod::Deflated,
    )
    .into_inner()
}

/// Writes the ZIP `path` of `members`, deflated, making its folder.
pub fn write_zip(path: &Path, members: &[(&str, &[u8])]) {
    zip_into(create(path), members, zip::CompressionMethod::Deflated);
}

/// As [`write_zip`], with members stored uncompressed, so a test can find and alter their bytes in the archive.
pub fn write_stored_zip(path: &Path, members: &[(&str, &[u8])]) {
    zip_into(create(path), members, zip::CompressionMethod::Stored);
}

/// Writes the TorrentZip `path` of `members`, in TorrentZip order whatever their order here, making its folder.
pub fn write_torrentzip(path: &Path, members: &[(&str, &[u8])]) {
    let mut members = members.to_vec();
    members.sort_by(|a, b| torrentzip::compare_names(a.0, b.0));
    let mut writer = torrentzip::Writer::new(create(path)).unwrap();
    for (name, payload) in members {
        writer
            .add(name, payload.len() as u64, &mut &payload[..])
            .unwrap();
    }
    writer.finish().unwrap();
}

/// Writes `members` to `path` with TorrentZip's structure, but deflated at zlib's `level` rather than its 9: not the
/// bytes the TorrentZip of those members is.
pub fn write_torrentzip_deflated_at(path: &Path, members: &[(&str, &[u8])], level: u32) {
    let mut members = members.to_vec();
    members.sort_by(|a, b| torrentzip::compare_names(a.0, b.0));
    let mut writer = torrentzip::Writer::deflating_at(create(path), level).unwrap();
    for (name, payload) in members {
        writer
            .add(name, payload.len() as u64, &mut &payload[..])
            .unwrap();
    }
    writer.finish().unwrap();
}

fn create(path: &Path) -> fs::File {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::File::create(path).unwrap()
}

fn zip_into<W: Write + Seek>(
    out: W,
    members: &[(&str, &[u8])],
    method: zip::CompressionMethod,
) -> W {
    let mut zip = zip::ZipWriter::new(out);
    let options = zip::write::SimpleFileOptions::default().compression_method(method);
    for (name, payload) in members {
        zip.start_file(*name, options).unwrap();
        zip.write_all(payload).unwrap();
    }
    zip.finish().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_torrentzip_is_written_in_torrentzip_order_whatever_the_order_its_members_are_given_in() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.zip");

        write_torrentzip(&path, &[("b.bin", b"b"), ("A.bin", b"a")]);

        let members = torrentzip::validate(&mut fs::File::open(&path).unwrap()).unwrap();
        let names: Vec<_> = members.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["A.bin", "b.bin"]);
    }
}
