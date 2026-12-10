//! What a DAT says about itself: its DAT Format, and the DAT Provider its header signals, if any.
//!
//! A DAT is identified as `<provider>/<name>`: a recognised DAT Provider and the DAT's native name, or, when no provider
//! is recognised, a reserved provider part naming its DAT Format, so that two unrelated DATs of one name in different
//! formats stay apart. Neither a format nor an author alone establishes a DAT Provider.

use serde::{Deserialize, Serialize};

/// The DAT Provider No-Intro, spelled as the platform table spells it.
pub const NO_INTRO: &str = "No-Intro";
/// The DAT Provider Redump, spelled as the platform table, storage defaults and fetching spell it.
pub const REDUMP: &str = "Redump";
/// The MAME family: a grouping of ListXML and software lists by their format, not proof of who published them.
pub const MAME: &str = "MAME";
/// The DAT Provider FinalBurn Neo, as its DATs' headers name their author.
pub const FINALBURN_NEO: &str = "FinalBurn Neo";
/// The name of FinalBurn Neo's arcade DAT, its one Arcade DAT; its console DATs are named for their systems.
pub const FINALBURN_NEO_ARCADE: &str = "FinalBurn Neo - Arcade Games";

/// Whether the DAT of `format` from `provider` named `name` is an Arcade DAT (ADR 0027, amendment of 2026-12-05):
/// MAME's ListXML, or FinalBurn Neo's arcade DAT. Which DAT it is decides, never its format alone: FinalBurn Neo's
/// console DATs and every other Logiqx DAT are not, whatever their entries look like.
pub fn is_arcade_dat(format: DatFormat, provider: Option<&str>, name: &str) -> bool {
    match format {
        DatFormat::Listxml => true,
        DatFormat::Logiqx => provider == Some(FINALBURN_NEO) && name == FINALBURN_NEO_ARCADE,
        DatFormat::SoftwareList => false,
    }
}

/// As [`is_arcade_dat`], for the DAT of `format` whose key is `dat`, `<provider>/<name>`.
pub fn is_arcade_key(format: DatFormat, dat: &str) -> bool {
    dat.split_once('/')
        .is_some_and(|(provider, name)| is_arcade_dat(format, known_provider(provider), name))
}

/// How a DAT file is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatFormat {
    /// Logiqx XML (`<datafile>`), as No-Intro and Redump publish.
    Logiqx,
    /// MAME's ListXML (`<mame>`).
    Listxml,
    /// A MAME software list (`<softwarelist>`).
    SoftwareList,
}

impl DatFormat {
    pub const ALL: [DatFormat; 3] = [
        DatFormat::Logiqx,
        DatFormat::Listxml,
        DatFormat::SoftwareList,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DatFormat::Logiqx => "logiqx",
            DatFormat::Listxml => "listxml",
            DatFormat::SoftwareList => "software_list",
        }
    }

    pub fn parse(s: &str) -> Option<DatFormat> {
        DatFormat::ALL.into_iter().find(|f| f.as_str() == s)
    }

    /// Its name for a reader.
    pub fn label(self) -> &'static str {
        match self {
            DatFormat::Logiqx => "Logiqx XML",
            DatFormat::Listxml => "MAME ListXML",
            DatFormat::SoftwareList => "MAME software list",
        }
    }

    /// The provider part of `<provider>/<name>` for a DAT of this format whose provider is unknown. No provider is
    /// recognised by this spelling, in any case.
    pub fn unknown_provider(self) -> &'static str {
        match self {
            DatFormat::Logiqx => "unknown-logiqx",
            DatFormat::Listxml => "unknown-listxml",
            DatFormat::SoftwareList => "unknown-software-list",
        }
    }
}

/// What a DAT's header says of where it comes from, as written; each is absent when the header doesn't give it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeaderClaims<'a> {
    pub homepage: Option<&'a str>,
    pub url: Option<&'a str>,
    pub author: Option<&'a str>,
}

/// The DAT Provider a DAT of `format` with these header claims is recognised as, or `None` when it is unknown.
///
/// A Logiqx DAT is No-Intro when its homepage is `No-Intro` or its URL is on `no-intro.org`, and Redump when its
/// homepage, URL or author names `redump.org`; signals for both, or neither, leave it unknown. An author never names
/// No-Intro: its DATs list their contributors there. FinalBurn Neo's is author `FinalBurn Neo` with a homepage or URL
/// on `neo-source.com`, wherever the file came from; a republisher's own DAT of its sets says neither. ListXML and
/// software lists are the MAME family.
pub fn recognise_provider(format: DatFormat, claims: HeaderClaims) -> Option<&'static str> {
    match format {
        DatFormat::Listxml | DatFormat::SoftwareList => Some(MAME),
        DatFormat::Logiqx => {
            let no_intro = claims
                .homepage
                .is_some_and(|h| h.trim().eq_ignore_ascii_case("No-Intro"))
                || claims.url.is_some_and(|u| names_host(u, "no-intro.org"));
            let redump = [claims.homepage, claims.url, claims.author]
                .into_iter()
                .flatten()
                .any(|text| names_host(text, "redump.org"));
            let finalburn_neo = claims
                .author
                .is_some_and(|a| a.trim().eq_ignore_ascii_case(FINALBURN_NEO))
                && [claims.homepage, claims.url]
                    .into_iter()
                    .flatten()
                    .any(|text| names_host(text, "neo-source.com"));
            match (no_intro, redump, finalburn_neo) {
                (true, false, false) => Some(NO_INTRO),
                (false, true, false) => Some(REDUMP),
                (false, false, true) => Some(FINALBURN_NEO),
                _ => None,
            }
        }
    }
}

/// HBMAME's version, such as `0.289.6x`, when a ListXML's `build` is HBMAME's rather than MAME's; `None` for any
/// other. Both write a `<mame>` root. HBMAME versions its build as `<MAME version>.<HBMAME revision>`, such as
/// `0.289.6x (…)`, where MAME's is `0.289 (…)`. Older HBMAME versions as MAME does, and is told by the git revision
/// after it: `0.180 (hbmame180)`, or, from tag181, `0.245 (tag245)`, where MAME's tags are `mame0NNN` (ADR 0027,
/// amendment of 2026-12-05). Its ListXML's `sourcefile` can't tell them apart: from tag181 to tag245 it is the bare
/// file name, as MAME's. A build from a source archive, such as `0.180 (unknown)`, says none of these and is taken
/// for MAME's.
pub fn hbmame_version(build: &str) -> Option<&str> {
    let mut words = build.trim_start().splitn(2, char::is_whitespace);
    let version = words.next().filter(|v| !v.is_empty())?;
    let revision = words.next().unwrap_or_default();
    let number = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<&str> = version.split('.').collect();
    let versioned = matches!(parts.as_slice(), [major, minor, revision]
        if number(major) && number(minor) && !revision.is_empty()
            && revision.bytes().all(|b| b.is_ascii_alphanumeric()));
    let revision = revision.trim().trim_start_matches('(').to_ascii_lowercase();
    let named = revision.contains("hbmame");
    let tagged = revision
        .strip_prefix("tag")
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    (versioned || named || tagged).then_some(version)
}

/// A DAT Revision's version as the workbench and CLI show it: a MAME build, as ListXML records it, by its version
/// alone, `0.289`; any other version as recorded. A build is `<version> (<revision>)`, with a revision MAME or HBMAME
/// prints: `unknown` from a build outside a release tree, MAME's `mame0289` (and `mame0289-12-g0123abc` between
/// releases), or HBMAME's `tag24532` or `hbmame180`. Any other tag stays, as it may be what tells two revisions apart,
/// such as `0.78 (split)` and `0.78 (merged)`. For a record whose DAT Format is known, use
/// [`DatRevisionRecord::shown_version`](crate::DatRevisionRecord::shown_version), which shortens ListXML's alone.
/// Display only: the store keeps the build as the DAT wrote it, and every comparison parses the recorded string
/// ([`version_number`](crate::support::version_number), [`hbmame_version`]).
pub fn shown_version(version: &str) -> &str {
    let trimmed = version.trim();
    let Some((word, rest)) = trimmed.split_once(char::is_whitespace) else {
        return version;
    };
    let Some(tag) = rest
        .trim()
        .strip_prefix('(')
        .and_then(|t| t.strip_suffix(')'))
    else {
        return version;
    };
    let tag = tag.to_ascii_lowercase();
    let printed = tag == "unknown"
        || tag.starts_with("mame0")
        || tag.starts_with("hbmame")
        || tag
            .strip_prefix("tag")
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    let mame = word.starts_with("0.")
        && (crate::support::version_number(word).is_some() || hbmame_version(trimmed).is_some());
    if printed && mame { word } else { version }
}

/// Whether `text` is `domain`, a host under it, or a URL on either, ignoring case.
fn names_host(text: &str, domain: &str) -> bool {
    let text = text.trim().to_ascii_lowercase();
    let rest = text
        .split_once("://")
        .map_or(text.as_str(), |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let host = host.split(':').next().unwrap_or_default();
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|sub| sub.ends_with('.'))
}

/// The provider part of the key of a DAT of `format` whose provider is `provider`.
pub fn provider_part(provider: Option<&str>, format: DatFormat) -> String {
    provider.map_or_else(|| format.unknown_provider().to_owned(), str::to_owned)
}

/// The DAT Provider a key's provider part names: `None` for a part reserved for a DAT whose provider is unknown.
pub fn known_provider(part: &str) -> Option<&str> {
    let reserved = DatFormat::ALL
        .iter()
        .any(|f| f.unknown_provider().eq_ignore_ascii_case(part));
    (!reserved).then_some(part)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn logiqx(
        homepage: Option<&str>,
        url: Option<&str>,
        author: Option<&str>,
    ) -> Option<&'static str> {
        recognise_provider(
            DatFormat::Logiqx,
            HeaderClaims {
                homepage,
                url,
                author,
            },
        )
    }

    #[test]
    fn a_no_intro_header_is_no_intro_by_its_homepage_or_url() {
        assert_eq!(
            logiqx(
                Some("No-Intro"),
                Some("https://www.no-intro.org"),
                Some("Alpha, Beta, Gamma")
            ),
            Some(NO_INTRO)
        );
        assert_eq!(logiqx(Some("no-intro"), None, None), Some(NO_INTRO));
        assert_eq!(
            logiqx(None, Some("https://no-intro.org/"), None),
            Some(NO_INTRO)
        );
        assert_eq!(logiqx(None, Some("https://not-no-intro.org"), None), None);
    }

    #[test]
    fn a_redump_header_is_redump_by_its_homepage_url_or_author() {
        assert_eq!(
            logiqx(
                Some("redump.org"),
                Some("http://redump.org/"),
                Some("redump.org")
            ),
            Some(REDUMP)
        );
        assert_eq!(logiqx(None, Some("http://redump.org/"), None), Some(REDUMP));
        assert_eq!(logiqx(None, None, Some("Redump.org")), Some(REDUMP));
        assert_eq!(logiqx(Some("redump.org.example"), None, None), None);
    }

    #[test]
    fn an_author_alone_never_names_no_intro() {
        assert_eq!(logiqx(None, None, Some("No-Intro")), None);
        assert_eq!(logiqx(None, None, Some("no-intro.org")), None);
    }

    #[test]
    fn signals_for_both_providers_or_neither_leave_the_provider_unknown() {
        assert_eq!(
            logiqx(Some("No-Intro"), Some("http://redump.org/"), None),
            None
        );
        assert_eq!(logiqx(Some("No-Intro"), None, Some("redump.org")), None);
        assert_eq!(logiqx(None, None, None), None);
        assert_eq!(
            logiqx(
                Some("Someone's site"),
                Some("https://example.com"),
                Some("Someone")
            ),
            None
        );
    }

    #[test]
    fn mame_formats_are_the_mame_family_whatever_their_header_says() {
        let claims = HeaderClaims {
            homepage: Some("No-Intro"),
            ..HeaderClaims::default()
        };
        assert_eq!(recognise_provider(DatFormat::Listxml, claims), Some(MAME));
        assert_eq!(
            recognise_provider(DatFormat::SoftwareList, HeaderClaims::default()),
            Some(MAME)
        );
    }

    #[test]
    fn a_finalburn_neo_header_is_finalburn_neo_by_its_author_and_neo_source_com() {
        let fbneo = Some(FINALBURN_NEO);
        assert_eq!(
            logiqx(
                Some("https://neo-source.com/"),
                Some("https://neo-source.com/"),
                Some("FinalBurn Neo")
            ),
            fbneo
        );
        assert_eq!(
            logiqx(
                None,
                Some("https://www.neo-source.com/"),
                Some("FinalBurn Neo")
            ),
            fbneo
        );
        assert_eq!(
            logiqx(Some("neo-source.com"), None, Some(" finalburn neo ")),
            fbneo
        );
        // The author alone, or the site alone, names no provider.
        assert_eq!(logiqx(None, None, Some("FinalBurn Neo")), None);
        assert_eq!(
            logiqx(
                Some("https://github.com/libretro/FBNeo"),
                None,
                Some("FinalBurn Neo")
            ),
            None
        );
        assert_eq!(logiqx(Some("https://neo-source.com/"), None, None), None);
        // A republisher's own DAT of FinalBurn Neo's sets says neither.
        assert_eq!(
            logiqx(
                Some("https://republisher.example"),
                None,
                Some("Pleasuredome")
            ),
            None
        );
        // Signals for two providers leave it unknown.
        assert_eq!(
            logiqx(
                Some("No-Intro"),
                Some("https://neo-source.com/"),
                Some("FinalBurn Neo")
            ),
            None
        );
    }

    #[test]
    fn which_dat_it_is_makes_a_dat_an_arcade_dat_never_its_format() {
        assert!(is_arcade_dat(DatFormat::Listxml, Some(MAME), "MAME"));
        assert!(is_arcade_dat(
            DatFormat::Logiqx,
            Some(FINALBURN_NEO),
            FINALBURN_NEO_ARCADE
        ));
        // FinalBurn Neo's console DATs, and the arcade DAT's name under any other provider, are not.
        assert!(!is_arcade_dat(
            DatFormat::Logiqx,
            Some(FINALBURN_NEO),
            "FinalBurn Neo - NES Games"
        ));
        assert!(!is_arcade_dat(
            DatFormat::Logiqx,
            None,
            FINALBURN_NEO_ARCADE
        ));
        assert!(!is_arcade_dat(DatFormat::Logiqx, None, "arcade"));
        assert!(!is_arcade_dat(DatFormat::Logiqx, Some(MAME), "MAME"));
        assert!(!is_arcade_dat(DatFormat::SoftwareList, Some(MAME), "nes"));
        // As a DAT's key, `<provider>/<name>`, says it.
        assert!(is_arcade_key(DatFormat::Listxml, "MAME/MAME"));
        assert!(is_arcade_key(
            DatFormat::Logiqx,
            "FinalBurn Neo/FinalBurn Neo - Arcade Games"
        ));
        assert!(!is_arcade_key(
            DatFormat::Logiqx,
            "unknown-logiqx/FinalBurn Neo - Arcade Games"
        ));
        assert!(!is_arcade_key(DatFormat::SoftwareList, "MAME/nes"));
    }

    #[test]
    fn a_mame_build_shows_as_its_version_and_any_other_version_as_recorded() {
        // MAME's ListXML build: a release, a build outside a release tree (#504), and one between releases.
        assert_eq!(shown_version("0.289 (mame0289)"), "0.289");
        assert_eq!(shown_version("0.289 (unknown)"), "0.289");
        assert_eq!(shown_version("0.289 (mame0289-12-g0123abc-dirty)"), "0.289");
        assert_eq!(shown_version("0.149u1 (mame0149u1)"), "0.149u1");
        // HBMAME's.
        assert_eq!(shown_version("0.289.6x (tag24532)"), "0.289.6x");
        // Already bare, or not a MAME build: as recorded.
        assert_eq!(shown_version("0.289"), "0.289");
        assert_eq!(shown_version(""), "");
        assert_eq!(shown_version("20240101-123456"), "20240101-123456");
        assert_eq!(shown_version("2024-01-01 12-34-56"), "2024-01-01 12-34-56");
        assert_eq!(shown_version("v1.0.0.03"), "v1.0.0.03");
        assert_eq!(shown_version("1.2 (beta)"), "1.2 (beta)");
        assert_eq!(shown_version("0.289 ()"), "0.289 ()");
        assert_eq!(shown_version("0.289 unknown"), "0.289 unknown");
        // A tag MAME and HBMAME never print stays: it may be what tells two revisions apart.
        assert_eq!(shown_version("0.78 (split)"), "0.78 (split)");
        assert_eq!(shown_version("0.78 (merged)"), "0.78 (merged)");
        assert_eq!(shown_version("1.2.3 (beta)"), "1.2.3 (beta)");
        assert_eq!(shown_version("0.289.1 (beta)"), "0.289.1 (beta)");
        assert_eq!(shown_version("0.289 (tagged)"), "0.289 (tagged)");
        // HBMAME's older tags.
        assert_eq!(shown_version("0.180 (hbmame180)"), "0.180");
        assert_eq!(shown_version("0.181 (tag181)"), "0.181");
    }

    #[test]
    fn only_a_listxml_revision_is_shown_by_its_version_alone() {
        let revision = |format, version: &str| crate::DatRevisionRecord {
            sha256: "s".into(),
            dat: "d/n".into(),
            format,
            provider: None,
            name: "n".into(),
            description: None,
            author: None,
            homepage: None,
            header_url: None,
            version: version.into(),
            date: None,
            file: "f".into(),
            imported_at: "t".into(),
            source_url: None,
            blob_present: true,
            cue_sheets: None,
            cue_sheets_uncovered: None,
            blockers: None,
        };
        assert_eq!(
            revision(DatFormat::Listxml, "0.289 (unknown)").shown_version(),
            "0.289"
        );
        // A Logiqx DAT, such as one a tool wrote from MAME, keeps its version whole.
        assert_eq!(
            revision(DatFormat::Logiqx, "0.289 (mame0289)").shown_version(),
            "0.289 (mame0289)"
        );
        assert_eq!(
            revision(DatFormat::SoftwareList, "0.289 (unknown)").shown_version(),
            "0.289 (unknown)"
        );
    }

    #[test]
    fn an_hbmame_build_is_its_mame_version_and_a_revision_of_its_own() {
        let is_hbmame = |build| hbmame_version(build).is_some();
        // HBMAME's makefile: `LONG_VERS := $(BARE_VERS).6x`, written as `LONG_BUILD_VERSION " (" BARE_VCS_REVISION ")"`.
        assert_eq!(hbmame_version("0.289.6x (tag24532)"), Some("0.289.6x"));
        assert!(is_hbmame("0.245.24"));
        assert!(is_hbmame(" 0.289.1 (unknown)"));
        // Older HBMAME, such as 0.180's makefile, versions as MAME does and names itself in the revision.
        assert_eq!(hbmame_version("0.180 (hbmame180)"), Some("0.180"));
        assert!(is_hbmame("0.180 (HBMAME180-dirty)"));
        // HBMAME's tags, from tag181 to now, give its git revision as `tagNNN`; MAME's are `mame0NNN`.
        assert_eq!(hbmame_version("0.181 (tag181)"), Some("0.181"));
        assert!(is_hbmame("0.245 (tag245-3-g0123abc)"));
        assert!(!is_hbmame("0.245 (mame0245-3-g0123abc)"));
        assert!(!is_hbmame("0.245 (tagged)"));
        // A build from a source archive says neither, and can't be told from MAME's.
        assert!(!is_hbmame("0.180 (unknown)"));
        // MAME's: `BARE_BUILD_VERSION " (" BARE_VCS_REVISION ")"`, a release or a build between releases.
        assert!(!is_hbmame("0.289 (mame0289)"));
        assert!(!is_hbmame("0.289 (mame0289-123-gabcdef0-dirty)"));
        assert!(!is_hbmame("0.37b5"));
        assert!(!is_hbmame(""));
        assert!(!is_hbmame("1.2.3.4"));
    }

    #[test]
    fn an_unknown_provider_keys_by_format_so_unrelated_dats_of_one_name_stay_apart() {
        let parts: Vec<String> = DatFormat::ALL
            .into_iter()
            .map(|f| provider_part(None, f))
            .collect();
        assert_eq!(
            parts,
            ["unknown-logiqx", "unknown-listxml", "unknown-software-list"]
        );
        for part in &parts {
            assert_eq!(known_provider(part), None);
            assert!(!part.contains('/'));
        }
        assert_eq!(known_provider("Unknown-Logiqx"), None);
        assert_eq!(provider_part(Some(NO_INTRO), DatFormat::Logiqx), "No-Intro");
        assert_eq!(known_provider("No-Intro"), Some("No-Intro"));
    }
}
