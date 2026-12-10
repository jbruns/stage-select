mod calibration;
mod client;

use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use stage_select_api::dat::shown_version;
use stage_select_api::ingest::Proposal;
use stage_select_api::lifecycle::{Holds, RegistrationKind, Unregistration};
use stage_select_api::roots::{RootKind, RootSpec, VoidedPlanKind};
use stage_select_api::selection::SelectionProfile;
use stage_select_api::{JobState, SourceSetChanged};
use stage_select_engine::{AuditEvidence, EvidenceLevel, Finding, GameStatus, Report};
use stage_select_server::Settings;
use stage_select_store::{FixdatScope, ImportOutcome, Store};

/// Audits your source sets against DAT revisions.
#[derive(Parser)]
#[command(version = version())]
struct Cli {
    /// The store directory: the database and the DAT blobs.
    #[arg(long, global = true, env = "STAGE_SELECT_STORE")]
    store: Option<PathBuf>,
    /// The file holding your operator token: the service accepts it, and `audit --server` and `calibrate` send it.
    #[arg(long, global = true, env = "STAGE_SELECT_OPERATOR_TOKEN_FILE")]
    token_file: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Audit a source set against a DAT revision and print a JSON report.
    /// Reads only; never changes the source set.
    ///
    /// With `--dat <file> <dir>` the audit is stateless. With `--set <name>` it audits a registered source set
    /// and records the audit in the store. With `--server <url> --set <name>` the service at `<url>` runs it as a
    /// job, which this follows to completion, showing progress and a summary on stderr.
    ///
    /// An incremental audit, the default, reuses the payload read recorded for a file whose device, inode, size,
    /// modification time and status change time are all unchanged since it was read. That change test is a
    /// heuristic: a file rewritten in place with its times restored passes it. Use `--evidence full` to read every
    /// payload again.
    Audit {
        /// The Logiqx XML DAT file to audit against.
        #[arg(long, required_unless_present = "set", conflicts_with = "set")]
        dat: Option<PathBuf>,
        /// The registered source set to audit, by name.
        #[arg(long)]
        set: Option<String>,
        /// With `--set`, the DAT revision to audit against, by a prefix of its SHA-256. Defaults to the latest
        /// audit's DAT revision, else the newest revision of the source set's DAT.
        #[arg(long, requires = "set")]
        revision: Option<String>,
        /// The service to run the audit, such as `http://127.0.0.1:8080`. Sends your operator token.
        #[arg(long, requires = "set")]
        server: Option<String>,
        /// How the audit gets each entry's checksums: `quick` takes a ZIP member's size and CRC32 from the
        /// archive's directory as claim evidence, without reading its payload; `incremental` reads only payloads
        /// of files that look changed (a heuristic); `full` reads every payload. A stateless audit has no earlier
        /// reads to reuse, so `incremental` there reads every payload and reports `full`.
        #[arg(long, default_value = "incremental", value_parser = parse_evidence)]
        evidence: AuditEvidence,
        /// Write the report to this file instead of stdout.
        #[arg(long)]
        output: Option<PathBuf>,
        /// The source set's directory.
        #[arg(required_unless_present = "set", conflicts_with = "set")]
        source_set: Option<PathBuf>,
    },
    /// Export a fixdat: a Logiqx XML DAT of what a source set lacks by its latest audit, against that audit's
    /// DAT revision. It lists the missing games, and only the missing ROMs of incomplete games, with every size and
    /// hash the DAT gives. Reads only; it never fetches or acquires a game.
    ///
    /// When the source set has a coverage, it lists only the games in it by default, and its header names that
    /// coverage; `--scope dat` lists every game of the DAT instead.
    Fixdat {
        /// The registered source set, by name.
        source_set: String,
        /// List the games in the source set's coverage (`coverage`, the default when it has one) or every game of
        /// the DAT (`dat`, the default otherwise).
        #[arg(long, value_enum, conflicts_with = "selection")]
        scope: Option<FixdatScopeArg>,
        #[command(flatten)]
        export: ExportArgs,
    },
    /// Export a have/miss CSV of a source set by its latest audit: one row per game, with its status and the ROMs
    /// it has and lacks. ROM names in a cell are separated by `|`. Reads only.
    HaveMiss {
        /// The registered source set, by name.
        source_set: String,
        #[command(flatten)]
        export: ExportArgs,
    },
    /// Manage DATs and their DAT revisions.
    Dat {
        #[command(subcommand)]
        command: DatCommand,
    },
    /// Manage Redump cue packs: the `.cue` sheets a repair fills or replaces a disc's cue sheet from.
    CuePack {
        #[command(subcommand)]
        command: CuePackCommand,
    },
    /// Manage MAME support files: catver.ini, languages.ini and bestgames.ini from progetto-SNAPS, which
    /// selecting arcade machines will read. With fetching from MAME on, the service fetches them for you.
    SupportFile {
        #[command(subcommand)]
        command: SupportFileCommand,
    },
    /// Manage the source set registry.
    Set {
        #[command(subcommand)]
        command: SetCommand,
    },
    /// Manage Ingest Folders: roots of kind `ingest` where new files arrive.
    Ingest {
        #[command(subcommand)]
        command: IngestCommand,
    },
    /// Manage play library folders.
    Library {
        #[command(subcommand)]
        command: LibraryCommand,
    },
    /// Manage additions sets.
    Additions {
        #[command(subcommand)]
        command: AdditionsCommand,
    },
    /// Register, edit, unregister and list your roots: the folders Stage Select reads, and writes to where you let it.
    Root {
        #[command(subcommand)]
        command: RootCommand,
    },
    /// Retire or restore selection profiles.
    Profile {
        #[command(subcommand)]
        command: ProfileCommand,
    },
    /// List what you unregistered, whose history stays readable, and forget it.
    Unregistered {
        #[command(subcommand)]
        command: UnregisteredCommand,
    },
    /// Run the service: the `/api/v1` JSON API and the audit and selection jobs. It holds the store until it stops.
    Serve {
        /// The address to listen on.
        #[arg(long, env = "STAGE_SELECT_LISTEN", default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
        /// The workbench's built bundle (`target/site` after `cargo leptos build`), served at `/`.
        #[arg(long, env = "STAGE_SELECT_UI")]
        ui: Option<PathBuf>,
        /// The clone lists that `tools/clone-lists/fetch` fetches, for selections and previews. Defaults to
        /// `/opt/clone-lists`. Without them the service still runs audits.
        #[arg(long, env = stage_select_selection::CLONE_LISTS_ENV)]
        clone_lists: Option<PathBuf>,
        /// The request header your authenticating reverse proxy names you in, such as `Remote-User`. Needs
        /// `--trusted-proxies`.
        #[arg(long, env = stage_select_server::IDENTITY_HEADER.1)]
        identity_header: Option<String>,
        /// The proxies whose identity header the service trusts, as comma-separated CIDRs such as
        /// `10.89.0.2/32`. Any peer inside them can claim any identity, so list only your proxy's own address.
        /// Needs `--identity-header`.
        #[arg(long, env = stage_select_server::TRUSTED_PROXIES.1, value_delimiter = ',')]
        trusted_proxies: Vec<String>,
        /// For development: the identity every request with no other credential is taken as. Only allowed when
        /// `--listen` is a loopback address.
        #[arg(long, env = stage_select_server::DEV_IDENTITY.1)]
        dev_identity: Option<String>,
        /// The chdman that makes CHDs and extracts them to check them. A disk's CHD is read without it. Defaults to
        /// `chdman` on the `PATH`.
        #[arg(long, env = stage_select_engine::chd::CHDMAN_ENV)]
        chdman: Option<PathBuf>,
    },
    /// Select from a DAT with a selection profile, using the pinned clone lists, and print the explained selection
    /// as JSON: every game group's kept games, clones and games left out, with the rule responsible for each.
    Select {
        /// The Logiqx XML DAT file to select from.
        #[arg(long)]
        dat: PathBuf,
        /// The selection profile, as JSON.
        #[arg(long)]
        profile: PathBuf,
        /// The clone lists that `tools/clone-lists/fetch` fetches. Defaults to `/opt/clone-lists`.
        #[arg(long, env = stage_select_selection::CLONE_LISTS_ENV)]
        clone_lists: Option<PathBuf>,
        /// Seconds the selection engine may run before it is stopped.
        #[arg(long, default_value_t = stage_select_selection::DEFAULT_TIMEOUT.as_secs(), value_parser = clap::value_parser!(u64).range(1..))]
        timeout: u64,
        /// Write the selection to this file instead of stdout.
        #[arg(long)]
        output: Option<PathBuf>,
        /// A MAME support file, catver.ini, languages.ini or bestgames.ini, for selecting from an arcade DAT.
        /// Repeat it for each file you have, one of each kind; without them, category comes from the DAT alone.
        #[arg(long = "support-file")]
        support_files: Vec<PathBuf>,
    },
    /// Calibrate: measure how fast the host hashes as hash workers are added, and how fast each root reads as
    /// payload readers are added, and print the results. The service at `<url>` runs it as a job, which this
    /// follows to its end.
    ///
    /// It reads only; it never writes to a root. It waits for running jobs to finish, and no other job starts
    /// until it ends. A filesystem that caches what it reads, such as ZFS with its ARC, can make a root look faster
    /// than it is, so calibrate after a quiet period.
    Calibrate {
        /// The service to run the calibration, such as `http://127.0.0.1:8080`. Sends your operator token.
        #[arg(long)]
        server: String,
    },
    /// Check that the service is up, for a container healthcheck. Prints nothing on success; exits 1 with the
    /// reason on stderr otherwise.
    Health {
        /// The service's health endpoint.
        #[arg(long, default_value = "http://127.0.0.1:8080/api/v1/health")]
        url: String,
        /// Seconds to wait for the whole check, from 1 to 300.
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=300))]
        timeout: u64,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum FixdatScopeArg {
    Dat,
    Coverage,
}

#[derive(clap::Args)]
struct ExportArgs {
    /// Limit the export to the games this selection kept, by its id. It must be a selection of the same source set,
    /// against the DAT revision of its latest audit.
    #[arg(long)]
    selection: Option<i64>,
    /// Write to this file instead of stdout. Given a folder, it writes the file there under its own name, such as
    /// `fixdat_<DAT name> (<date>).dat`.
    #[arg(long)]
    output: Option<PathBuf>,
}

#[derive(Subcommand)]
enum DatCommand {
    /// Import an unmodified DAT file as a DAT revision. Its name, provider, version and other details are read from
    /// the file. Importing the same bytes again changes nothing, except to restore the file if the store had
    /// dropped it.
    Import {
        file: PathBuf,
        /// Where the file was downloaded from.
        #[arg(long)]
        source_url: Option<String>,
    },
    /// Delete a DAT revision nothing depends on: it leaves the list of DAT revisions and the store deletes its copy
    /// of the DAT file. No game file is touched. Refused, saying why and changing nothing, while a registered source
    /// set uses its DAT, or an audit, selection, plan, build, file or job still does. Importing the same file again
    /// adds it back.
    Delete {
        /// The DAT revision's SHA-256.
        sha256: String,
    },
}

#[derive(Subcommand)]
enum CuePackCommand {
    /// Import an unmodified cue pack, a ZIP of `.cue` sheets, for a DAT you imported. A repair then fills a
    /// missing cue sheet, or replaces one that doesn't match, from it. Importing the same bytes again changes
    /// nothing.
    Import {
        file: PathBuf,
        /// The DAT its cue sheets are for, as `<provider>/<name>`, for example `Redump/Sony - PlayStation`.
        #[arg(long)]
        dat: String,
        /// Where the file was downloaded from.
        #[arg(long)]
        source_url: Option<String>,
    },
    /// List the cue packs you imported.
    List,
}

#[derive(Subcommand)]
enum SupportFileCommand {
    /// Import an unmodified catver.ini, languages.ini or bestgames.ini. Its header says which it is and the MAME
    /// version it is for. Importing the same bytes again changes nothing.
    Import {
        file: PathBuf,
        /// Where the file was downloaded from.
        #[arg(long)]
        source_url: Option<String>,
    },
    /// List the support files you imported or the service fetched.
    List,
}

#[derive(Subcommand)]
enum SetCommand {
    /// Register a folder in a root as a source set, bound to a DAT. With no path, the path template proposes
    /// one from the DAT: by default `{provider}/{dat}`, such as `No-Intro/Atari - Atari 2600`.
    Add {
        /// The root's name.
        root: String,
        /// The source set's folder, relative to the root. Leave it out to use the path the template proposes.
        path: Option<String>,
        /// The DAT to audit it against, as `<provider>/<name>`.
        #[arg(long)]
        dat: String,
        /// The path template to propose the path from, instead of the source set path template in your
        /// settings. Its tokens are `{provider}`, `{dat}` and `{platform}`.
        #[arg(long, conflicts_with = "path")]
        template: Option<String>,
        /// A region your source set covers: an audit then reports only the games it covers as missing. Repeat it
        /// for each region. Leave out every coverage option to cover every game.
        #[arg(long = "coverage-region", value_name = "REGION")]
        coverage_regions: Vec<String>,
        /// A coverage preset whose regions your source set covers, such as `Europe + Australia`. Repeat it, and
        /// combine it with `--coverage-region`.
        #[arg(long = "coverage-preset", value_name = "PRESET")]
        coverage_presets: Vec<String>,
        /// The clone lists to check region names against. Defaults to `/opt/clone-lists`.
        #[arg(long, env = stage_select_selection::CLONE_LISTS_ENV)]
        clone_lists: Option<PathBuf>,
        /// Don't let Stage Select change the source set: no repair may write to its folder, and single copy copies
        /// its games instead of placing them in your play library folders. By default it may change it.
        #[arg(long)]
        read_only: bool,
        /// If the folder is missing, create it, and the missing folders above it in the root: an empty source set
        /// for ingest to fill. Stage Select must be able to change the source set.
        #[arg(long, conflicts_with = "read_only")]
        create: bool,
    },
    /// Show whether Stage Select may change a source set: whether repairs may write to its folder, and single copy
    /// may place its games in your play library folders. With `--may-change` or `--read-only`, change it.
    /// Making it read-only voids each approved plan, not yet started, that would write to it, and lists them.
    ///
    /// With `--dat`, bind the source set to another imported DAT of the same kind, in place: its name, path,
    /// history, kept files and marker stay, and it is stale until you audit it against the new DAT. Each approved
    /// plan, not yet started, made from the old DAT is voided and listed; its coverage is cleared if no game of the
    /// new DAT is in its regions; and each play library folder built from it is stale until you build a selection
    /// of the new DAT there. Refused while work on it is under way, or any of its games is placed under single copy.
    Edit {
        name: String,
        /// Let Stage Select change the source set.
        #[arg(long, conflicts_with = "read_only")]
        may_change: bool,
        /// Stop Stage Select changing the source set.
        #[arg(long)]
        read_only: bool,
        /// The DAT to bind the source set to, as `<provider>/<name>`.
        #[arg(long, value_name = "PROVIDER/NAME", conflicts_with_all = ["may_change", "read_only"])]
        dat: Option<String>,
    },
    /// Show a source set's coverage: the regions of its DAT's games it keeps. With `--region` or `--preset`, set
    /// it to those regions; with `--clear`, cover every game again. Changing it moves no file and needs no new audit.
    ///
    /// The presets are `USA + Canada`, `Latin America`, `Europe + Australia` and `Asia`. A game is covered when any
    /// of its regions is; a World game always is. A game whose name tags no region has the region `Unknown`, which
    /// no preset includes: name it with `--region Unknown` to cover those games.
    Coverage {
        name: String,
        /// A region to cover. Repeat it for each region.
        #[arg(long = "region", value_name = "REGION")]
        regions: Vec<String>,
        /// A preset whose regions to cover. Repeat it, and combine it with `--region`.
        #[arg(long = "preset", value_name = "PRESET")]
        presets: Vec<String>,
        /// Cover every game.
        #[arg(long, conflicts_with_all = ["regions", "presets"])]
        clear: bool,
        /// The clone lists to check region names against. Defaults to `/opt/clone-lists`.
        #[arg(long, env = stage_select_selection::CLONE_LISTS_ENV)]
        clone_lists: Option<PathBuf>,
    },
    /// List the source sets with the DAT revision each was last verified against.
    List,
    /// List a source set's audits, newest first, with time, DAT revision, counts and evidence.
    History { name: String },
    /// Show what holds a source set registered: each reason it can't be unregistered yet.
    Holds { name: String },
    /// Unregister a source set. No game file is touched; its audits and selections stay readable as unregistered.
    /// Refused while anything holds it.
    Unregister { name: String },
}

#[derive(Subcommand)]
enum LibraryCommand {
    /// Show what holds a play library folder registered.
    Holds { id: i64 },
    /// Unregister a play library folder. What was built in it stays as files Stage Select no longer manages.
    Unregister { id: i64 },
    /// Plan removing games from a play library folder, from the selection it was last built from. Nothing changes
    /// until you approve the plan in the workbench; every later build then leaves the games out until you restore them.
    Remove {
        id: i64,
        /// The games to remove, by their names in the DAT.
        #[arg(required = true)]
        games: Vec<String>,
        /// What becomes of their files.
        #[arg(long, value_enum, default_value_t = RemoveActionArg::SetAside)]
        action: RemoveActionArg,
    },
    /// Plan deleting a play library folder, from the selection it was last built from: games placed in it under
    /// single copy go back to their source set, every other file Stage Select wrote there is deleted, the folder is
    /// removed unless files Stage Select didn't write are left in it, and then it is unregistered. Nothing changes
    /// until you approve the plan in the workbench.
    Delete { id: i64 },
    /// Plan recreating a play library folder whose folder or marker is gone: it creates the folder, forgets what Stage
    /// Select recorded of the files and kept files no longer there, gives up each placed game whose only copy was lost
    /// there, and writes a new marker. Nothing changes until you approve the plan in the workbench, confirming each
    /// game it gives up; the next build writes the folder again.
    Recreate { id: i64 },
    /// Restore games you removed from a play library folder: the next build puts them back.
    Restore {
        id: i64,
        #[arg(required = true)]
        games: Vec<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
enum RemoveActionArg {
    /// Return a game placed here under single copy to its source set.
    SendBack,
    /// Keep its files aside as kept files.
    SetAside,
    /// Keep its files aside, then delete them. A placed game is deleted too, and never returned to its source set.
    Delete,
}

impl From<RemoveActionArg> for stage_select_api::build::RemoveAction {
    fn from(arg: RemoveActionArg) -> Self {
        match arg {
            RemoveActionArg::SendBack => Self::SendBack,
            RemoveActionArg::SetAside => Self::SetAside,
            RemoveActionArg::Delete => Self::Delete,
        }
    }
}

#[derive(Subcommand)]
enum AdditionsCommand {
    /// Show what holds the additions set of a system registered.
    Holds { system: String },
    /// Unregister the additions set of a system. No addition's file is touched.
    Unregister { system: String },
}

#[derive(Subcommand)]
enum RootCommand {
    /// List your roots: each one's path, kind, where Stage Select may write to it, and your ceilings for it.
    List,
    /// Register a folder as a root. Refused unless the folder exists, or you give `--create`, and unless Stage Select
    /// can write to it when its kind is a writable one. There can be only one root of kind `additions`.
    Register {
        /// Its name, fixed once registered: what you register in the root refers to it by name.
        name: String,
        /// The folder's absolute path.
        path: PathBuf,
        /// If the folder is missing, create it, and the missing folders above it, as the service's user.
        #[arg(long)]
        create: bool,
        #[command(flatten)]
        options: RootOptions,
    },
    /// Change a root's path, kind or ceilings; its name can't change. What you leave out keeps its value. A path
    /// change waits for the jobs running on the root and the approved plans that write there; a kind change waits
    /// until nothing is registered in the root.
    Edit {
        name: String,
        /// The folder's new absolute path.
        #[arg(long)]
        path: Option<PathBuf>,
        #[command(flatten)]
        options: RootOptions,
    },
    /// Unregister a root; no file is touched. Refused while anything is registered in it, it holds kept files you can
    /// still delete, or unfinished work reads or writes in it.
    Unregister { name: String },
    /// Show what is registered in a root.
    Holds { name: String },
}

/// What `root register` and `root edit` set.
#[derive(clap::Args)]
struct RootOptions {
    /// What the root holds, which also says whether Stage Select may write to it: `sources` for source sets,
    /// read-only but for the source sets you let Stage Select change (`set edit` switches one); `library` for play
    /// library folders, writable; `ingest` for an ingest folder, writable; or `additions` for the additions sets,
    /// writable. A new root is `sources` unless you say otherwise.
    #[arg(long, value_name = "sources|library|ingest|additions", value_parser = |s: &str| s.parse::<RootKind>())]
    kind: Option<RootKind>,
    /// Payload readers across every job reading the root, or `default` for the calibration's or the CPU count.
    #[arg(long, value_name = "N|default", value_parser = parse_ceiling)]
    readers: Option<CeilingArg>,
    /// The MiB per second every job may read from the root, or `default`.
    #[arg(long, value_name = "N|default", value_parser = parse_ceiling)]
    read_mib_per_s: Option<CeilingArg>,
    /// The MiB per second every job may write to the root, or `default`.
    #[arg(long, value_name = "N|default", value_parser = parse_ceiling)]
    write_mib_per_s: Option<CeilingArg>,
}

impl RootOptions {
    /// `spec` with these options applied.
    fn apply(self, mut spec: RootSpec) -> RootSpec {
        if let Some(kind) = self.kind {
            spec = spec.of_kind(kind);
        }
        for (ceiling, given) in [
            (&mut spec.readers, self.readers),
            (&mut spec.read_mib_per_s, self.read_mib_per_s),
            (&mut spec.write_mib_per_s, self.write_mib_per_s),
        ] {
            if let Some(CeilingArg(given)) = given {
                *ceiling = given;
            }
        }
        spec
    }
}

/// A ceiling you give: a whole number, or none of your own for `default`.
#[derive(Clone, Copy)]
struct CeilingArg(Option<u64>);

fn parse_ceiling(s: &str) -> Result<CeilingArg, String> {
    match s {
        "default" => Ok(CeilingArg(None)),
        _ => s
            .parse()
            .map(|n| CeilingArg(Some(n)))
            .map_err(|_| "expected a whole number or `default`".to_owned()),
    }
}

/// Who `root register`, `edit` and `unregister` record as having made the change.
const ACTOR: &str = "command line";

/// One root as `root list` prints it.
fn root_line(root: &stage_select_api::Root) -> String {
    let writes = match (root.writable, root.writable_paths.as_slice()) {
        (true, _) => "writable".to_owned(),
        (false, []) => "read-only".to_owned(),
        (false, paths) => format!("read-only but for {}", paths.join(", ")),
    };
    let mut line = format!(
        "{}\t{}\t{}\t{writes}",
        root.name,
        root.path,
        root.kind.as_str()
    );
    for (what, value) in [
        ("readers", root.readers.map(|v| v.to_string())),
        ("reads", root.read_mib_per_s.map(|v| format!("{v} MiB/s"))),
        ("writes", root.write_mib_per_s.map(|v| format!("{v} MiB/s"))),
    ] {
        if let Some(value) = value {
            line.push_str(&format!("\t{what} {value}"));
        }
    }
    line
}

#[derive(Subcommand)]
enum ProfileCommand {
    /// Retire a selection profile: it is hidden from new choices, and its versions stay for the selections that
    /// used them. Refused while a play library folder uses it.
    Retire { name: String },
    /// Restore a retired selection profile.
    Restore { name: String },
}

#[derive(Subcommand)]
enum UnregisteredCommand {
    /// List what you unregistered, newest first, with the history the store still holds for each.
    List,
    /// Show the history an unregistered source set, play library folder, additions set or ingest folder left: its
    /// audits, selections, builds and jobs, newest first. Read by its id, as its name may be registered again.
    History {
        /// `source_set`, `library_folder`, `additions_set` or `ingest_folder`.
        #[arg(value_parser = parse_kind)]
        kind: RegistrationKind,
        id: i64,
    },
    /// Forget an unregistered source set, play library folder, additions set or ingest folder: its audits,
    /// selections, builds and jobs are removed from the store. No file is touched.
    Forget {
        /// `source_set`, `library_folder`, `additions_set` or `ingest_folder`.
        #[arg(value_parser = parse_kind)]
        kind: RegistrationKind,
        id: i64,
    },
}

#[derive(Subcommand)]
enum IngestCommand {
    /// Register an ingest root as an ingest folder of this store, writing its marker. Stage Select scans and
    /// changes an ingest folder only once it is registered.
    Register {
        /// The root's name; it must be of kind `ingest`.
        root: String,
    },
    /// Show what holds an ingest folder registered.
    Holds { root: String },
    /// Unregister an ingest folder. No file in it is touched.
    Unregister { root: String },
    /// Scan an ingest folder now: note what arrived, changed or went, and assess each item that has settled.
    /// Changes nothing in the folder.
    Scan {
        /// The ingest root's name.
        root: String,
    },
    /// List an ingest folder's items with their states and what is proposed for each.
    Items {
        /// The ingest root's name.
        root: String,
    },
}

/// The package version, then the clone-list commit selection is pinned to.
fn version() -> &'static str {
    static VERSION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let package = env!("CARGO_PKG_VERSION");
        match stage_select_selection::clone_lists() {
            Ok(pinned) => format!(
                "{package}\nclone lists and metadata: {} at {}",
                pinned.repository, pinned.commit,
            ),
            Err(err) => format!("{package}\n{err}"),
        }
    });
    &VERSION
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("stage-select: {message}");
            ExitCode::FAILURE
        }
    }
}

fn open_store(cli_store: Option<&Path>) -> Result<Store, String> {
    let dir = cli_store.ok_or("no store: pass --store <dir> or set STAGE_SELECT_STORE")?;
    let store = Store::open(dir).map_err(|e| e.to_string())?;
    // Without the clone lists, whatever reads a source set's coverage says so.
    if let Ok(regions) =
        stage_select_selection::Engine::locate(None).and_then(|engine| engine.regions())
    {
        store.set_regions(move |game| regions.of(game));
    }
    Ok(store)
}

/// The trusted proxies' CIDRs, such as `10.0.0.0/8`, ignoring whitespace around each and empty ones.
fn parse_cidrs(cidrs: &[String]) -> Result<Vec<stage_select_server::IpNet>, String> {
    let (flag, env) = stage_select_server::TRUSTED_PROXIES;
    cidrs
        .iter()
        .map(|cidr| cidr.trim())
        .filter(|cidr| !cidr.is_empty())
        .map(|cidr| {
            cidr.parse()
                .map_err(|_| format!("{flag} ({env}): {cidr:?} is not a CIDR, such as 10.0.0.0/8"))
        })
        .collect()
}

fn read_profile(path: &Path) -> Result<SelectionProfile, String> {
    serde_json::from_slice(&std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The shape of the selection `select` prints: its name, then its version, which goes up with each breaking change
/// (ADR 0028). The audit report carries its own, [`stage_select_api::SCHEMA`].
const SELECTION_SCHEMA: &str = "stage-select.selection/1";

/// A JSON output with its `schema` first.
#[derive(serde::Serialize)]
struct Versioned<'a, T> {
    schema: &'static str,
    #[serde(flatten)]
    body: &'a T,
}

fn write_report(report: &impl serde::Serialize, output: Option<PathBuf>) -> Result<(), String> {
    let mut json = serde_json::to_vec_pretty(report).map_err(|e| e.to_string())?;
    json.push(b'\n');
    match output {
        Some(path) => std::fs::write(&path, json).map_err(|e| format!("{}: {e}", path.display())),
        None => std::io::stdout()
            .write_all(&json)
            .map_err(|e| e.to_string()),
    }
}

/// Writes an export to stdout, or to `output`: a file, or a folder to write it into under its own name.
fn write_export(export: stage_select_store::Export, output: Option<PathBuf>) -> Result<(), String> {
    let Some(output) = output else {
        return std::io::stdout()
            .write_all(export.content.as_bytes())
            .map_err(|e| e.to_string());
    };
    let path = match output.is_dir() {
        true => output.join(&export.file_name),
        false => output,
    };
    std::fs::write(&path, export.content).map_err(|e| format!("{}: {e}", path.display()))?;
    eprintln!("wrote {}", path.display());
    Ok(())
}

fn parse_kind(s: &str) -> Result<RegistrationKind, String> {
    serde_json::from_value(serde_json::Value::String(s.replace('-', "_"))).map_err(|_| {
        "expected source_set, library_folder, additions_set or ingest_folder".to_owned()
    })
}

/// Prints what holds a registration, one reason a line.
fn print_holds(holds: Holds) {
    if holds.holds.is_empty() {
        println!("nothing holds it; you can unregister it");
    }
    for hold in holds.holds {
        println!("{hold}");
    }
}

fn print_unregistration(done: Unregistration) {
    println!(
        "{} {}: unregistered; no game file was touched, and its history stays readable as unregistered",
        done.kind.label(),
        done.name
    );
    for note in done.notes {
        println!("{note}");
    }
}

/// The Coverage `regions` and `presets` name, checked against the engine's region names; `None` when they name none.
fn coverage(
    regions: Vec<String>,
    presets: Vec<String>,
    clone_lists: Option<&Path>,
) -> Result<Option<Vec<String>>, String> {
    use stage_select_api::coverage;
    if regions.is_empty() && presets.is_empty() {
        return Ok(None);
    }
    let mut names = regions;
    for name in presets {
        let preset = coverage::preset(&name).ok_or_else(|| {
            let known: Vec<&str> = coverage::PRESETS.iter().map(|p| p.name).collect();
            format!(
                "coverage: no preset named {name}; the presets are {}",
                known.join(", ")
            )
        })?;
        names.extend(preset.regions.iter().map(|r| (*r).to_owned()));
    }
    let known = stage_select_selection::Engine::locate(clone_lists)
        .and_then(|engine| engine.names())
        .map_err(|e| e.to_string())?
        .regions;
    coverage::canonical(&names, &known).map(Some)
}

/// Whether Stage Select may change a source set, as `set add` and `set edit` say it.
fn may_change_line(on: bool) -> &'static str {
    match on {
        true => {
            "Stage Select may change it: repairs may write to it, and single copy may place its games"
        }
        false => {
            "read-only: no repair writes to it, and single copy copies its games instead of placing them"
        }
    }
}

/// A voided plan's kind, as the CLI says it.
fn voided_kind(kind: VoidedPlanKind) -> &'static str {
    match kind {
        VoidedPlanKind::Build => "build",
        VoidedPlanKind::Repair => "repair",
    }
}

/// "covers every game", "covers USA, Canada".
fn covers(coverage: Option<&[String]>) -> String {
    match coverage {
        Some(regions) => format!("covers {}", regions.join(", ")),
        None => "covers every game".to_owned(),
    }
}

fn parse_evidence(s: &str) -> Result<AuditEvidence, String> {
    AuditEvidence::parse(s).ok_or_else(|| "expected quick, incremental or full".to_owned())
}

/// How many Entries' checksums the Audit read, reused or took as claims.
fn payloads_line(report: &Report) -> String {
    let (mut read, mut reused, mut claimed) = (0, 0, 0);
    for evidence in report.entries.iter().filter_map(|e| e.evidence.as_ref()) {
        match (evidence.level, evidence.reused) {
            (EvidenceLevel::Claim, _) => claimed += 1,
            (_, Some(_)) => reused += 1,
            (_, None) => read += 1,
        }
    }
    format!(
        "{} audit: {read} entries read, {reused} reused because their files looked unchanged (a heuristic), \
         {claimed} claimed from ZIP directories without reading payloads",
        report.evidence.as_str()
    )
}

fn run(cli: Cli) -> Result<(), String> {
    let store = cli.store.as_deref();
    match cli.command {
        Command::Audit {
            set: Some(set),
            revision,
            server: Some(server),
            evidence,
            output,
            ..
        } => {
            let report = client::audit(client::Request {
                server: &server,
                set,
                revision,
                evidence,
                token_file: cli.token_file.as_deref(),
            })?;
            write_report(&report, output)
        }
        Command::Audit {
            dat: Some(dat),
            source_set: Some(source_set),
            evidence,
            output,
            ..
        } => {
            let file = dat
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let evidence = match evidence {
                AuditEvidence::Quick => AuditEvidence::Quick,
                AuditEvidence::Incremental => {
                    eprintln!(
                        "this audit has no store and so no earlier payload reads to reuse: it ran as a full \
                         audit"
                    );
                    AuditEvidence::Full
                }
                AuditEvidence::Full => AuditEvidence::Full,
            };
            let report = stage_select_engine::audit_with(
                &dat,
                &source_set,
                &stage_select_engine::Options {
                    file,
                    confine: None,
                    workers: stage_select_engine::ONE_WORKER_EACH,
                    pools: None,
                    progress: None,
                    evidence,
                    reads: None,
                    tally: Default::default(),
                    placed: &[],
                },
            )
            .map_err(|e| e.to_string())?;
            write_report(&report, output)
        }
        Command::Audit {
            set: Some(set),
            revision,
            evidence,
            output,
            ..
        } => {
            let audit = open_store(store)?
                .audit_source_set(&set, revision.as_deref(), evidence)
                .map_err(|e| e.to_string())?;
            eprintln!("{}", payloads_line(&audit.report));
            write_report(&audit.report, output)
        }
        Command::Fixdat {
            source_set,
            scope,
            export,
        } => write_export(
            open_store(store)?
                .fixdat(
                    &source_set,
                    match (scope, export.selection) {
                        (Some(FixdatScopeArg::Dat), _) => Some(FixdatScope::Dat),
                        (Some(FixdatScopeArg::Coverage), _) => Some(FixdatScope::Coverage),
                        (None, selection) => selection.map(FixdatScope::Selection),
                    },
                )
                .map_err(|e| e.to_string())?,
            export.output,
        ),
        Command::HaveMiss { source_set, export } => write_export(
            open_store(store)?
                .have_miss(&source_set, export.selection)
                .map_err(|e| e.to_string())?,
            export.output,
        ),
        Command::Audit { .. } => unreachable!("clap requires --dat with a directory, or --set"),
        Command::Serve {
            listen,
            ui,
            clone_lists,
            identity_header,
            trusted_proxies,
            dev_identity,
            chdman,
        } => {
            let store = store.ok_or("no store: pass --store <dir> or set STAGE_SELECT_STORE")?;
            stage_select_server::run(Settings {
                store: store.to_path_buf(),
                auth: stage_select_server::AuthSettings {
                    identity_header,
                    trusted_proxies: parse_cidrs(&trusted_proxies)?,
                    dev_identity,
                },
                chdman,
                listen,
                token_file: cli.token_file,
                ui,
                clone_lists,
                hold_jobs: false,
                fetch_endpoints: None,
                romm_scan_timing: None,
                calibration_limits: None,
                notify_backoff: None,
                mount_points: None,
            })
            .map_err(|e| e.to_string())
        }
        Command::Select {
            dat,
            profile,
            clone_lists,
            timeout,
            output,
            support_files,
        } => {
            let profile = read_profile(&profile)?;
            let outcome = stage_select_selection::Engine::locate(clone_lists.as_deref())
                .and_then(|engine| {
                    engine.run(
                        &dat,
                        &profile,
                        &stage_select_selection::RunOptions {
                            timeout: std::time::Duration::from_secs(timeout),
                            support_files,
                            ..stage_select_selection::RunOptions::new()
                        },
                    )
                })
                .map_err(|e| e.to_string())?;
            for warning in &outcome.warnings {
                eprintln!("stage-select: selection engine warning: {warning}");
            }
            write_report(
                &Versioned {
                    schema: SELECTION_SCHEMA,
                    body: &outcome.selection,
                },
                output,
            )
        }
        Command::Calibrate { server } => {
            let (job, measured, now) = client::calibrate(&server, cli.token_file.as_deref())?;
            print!("{}", calibration::table(&measured));
            for line in calibration::stale(&now) {
                eprintln!("{line}");
            }
            match job.state {
                JobState::Succeeded => Ok(()),
                state => Err(format!(
                    "job {} {}: {}",
                    job.id,
                    state.as_str(),
                    job.error.as_deref().unwrap_or("no reason given")
                )),
            }
        }
        Command::Health { url, timeout } => {
            client::health(&url, std::time::Duration::from_secs(timeout))
        }
        Command::Dat {
            command: DatCommand::Import { file, source_url },
        } => {
            let (revision, outcome) = open_store(store)?
                .import_dat(&file, source_url.as_deref())
                .map_err(|e| e.to_string())?;
            let what = imported(outcome);
            println!(
                "{}: DAT revision {} (version {}) {what}",
                revision.dat,
                revision.sha256,
                revision.shown_version()
            );
            if revision.provider.is_none() {
                println!(
                    "Its header doesn't say which provider publishes it, so it is kept by its format and name as {}.",
                    revision.dat
                );
            }
            Ok(())
        }
        Command::Dat {
            command: DatCommand::Delete { sha256 },
        } => {
            let deleted = open_store(store)?
                .delete_dat_revision(&sha256)
                .map_err(|e| e.to_string())?;
            println!("{}: DAT revision {} deleted", deleted.dat, deleted.sha256);
            if deleted.dat_removed {
                println!(
                    "It was the last revision of {}, so the DAT is no longer listed.",
                    deleted.dat
                );
            }
            Ok(())
        }
        Command::CuePack {
            command:
                CuePackCommand::Import {
                    file,
                    dat,
                    source_url,
                },
        } => {
            let (pack, outcome) = open_store(store)?
                .import_cue_pack(&file, &dat, source_url.as_deref())
                .map_err(|e| e.to_string())?;
            let what = imported(outcome);
            println!(
                "{}: cue pack {} ({}) {what}",
                pack.dat,
                pack.sha256,
                cue_sheets(pack.cues)
            );
            Ok(())
        }
        Command::CuePack {
            command: CuePackCommand::List,
        } => {
            for pack in open_store(store)?.cue_packs().map_err(|e| e.to_string())? {
                println!(
                    "{}\t{}\t{}\t{}\t{}{}",
                    pack.dat,
                    pack.file,
                    cue_sheets(pack.cues),
                    pack.imported_at,
                    pack.sha256,
                    if pack.blob_present {
                        ""
                    } else {
                        "\tfile deleted; import it again to use it"
                    }
                );
            }
            Ok(())
        }
        Command::SupportFile {
            command: SupportFileCommand::Import { file, source_url },
        } => {
            let size = std::fs::metadata(&file)
                .map_err(|e| format!("{}: {e}", file.display()))?
                .len();
            if size > stage_select_store::SUPPORT_FILE_LIMIT {
                return Err(format!(
                    "{}: a support file is at most {} bytes",
                    file.display(),
                    stage_select_store::SUPPORT_FILE_LIMIT
                ));
            }
            let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (kept, outcome) = open_store(store)?
                .import_support_file(&bytes, &name, source_url.as_deref())
                .map_err(|e| e.to_string())?;
            let what = imported(outcome);
            println!(
                "{} for MAME {}: support file {} {what}",
                kept.kind.file_name(),
                kept.mame_version,
                kept.sha256
            );
            Ok(())
        }
        Command::SupportFile {
            command: SupportFileCommand::List,
        } => {
            for kept in open_store(store)?
                .support_files()
                .map_err(|e| e.to_string())?
            {
                let origin = match &kept.commit {
                    Some(commit) => format!("fetched at {commit}"),
                    None => "imported".to_owned(),
                };
                println!(
                    "{}\tMAME {}\t{}\t{origin}\t{}\t{}",
                    kept.kind.file_name(),
                    kept.mame_version,
                    kept.file,
                    kept.imported_at,
                    kept.sha256
                );
            }
            Ok(())
        }
        Command::Set {
            command:
                SetCommand::Add {
                    root,
                    path,
                    dat,
                    template,
                    coverage_regions,
                    coverage_presets,
                    clone_lists,
                    read_only,
                    create,
                },
        } => {
            let store = open_store(store)?;
            let coverage = coverage(coverage_regions, coverage_presets, clone_lists.as_deref())?;
            let path = match path {
                Some(path) => path,
                None => store
                    .propose_source_set_path(&dat, template.as_deref())
                    .map_err(|e| e.to_string())?,
            };
            let set = store
                .register_source_set(
                    &root,
                    &path,
                    &dat,
                    coverage.as_deref(),
                    Some(!read_only),
                    create,
                    ACTOR,
                )
                .map_err(|e| e.to_string())?;
            if set.folder_created.is_some() {
                println!("created folder {} in root {}", set.path, set.root);
            }
            let covering = match set.coverage {
                Some(_) => format!("; {}", covers(set.coverage.as_deref())),
                None => String::new(),
            };
            println!(
                "{}: added from {}:{}, bound to {}{covering}; {}",
                set.name,
                set.root,
                set.path,
                set.dat,
                may_change_line(set.repairs_may_change)
            );
            Ok(())
        }
        Command::Set {
            command:
                SetCommand::Edit {
                    name,
                    dat: Some(dat),
                    ..
                },
        } => {
            let store = open_store(store)?;
            let changed = store
                .change_source_set_dat(&name, &dat, ACTOR)
                .map_err(|e| e.to_string())?;
            println!(
                "{}: now bound to {}, was {}. Audit it to check it against its new DAT.",
                changed.source_set.name, changed.to, changed.from
            );
            if let Some(regions) = &changed.cleared_coverage {
                if changed.into_arcade() {
                    println!(
                        "coverage of {} cleared: arcade source sets have no coverage; it covers every game",
                        regions.join(", ")
                    );
                } else {
                    println!(
                        "coverage cleared: no game of {} is in {}; it covers every game",
                        changed.to,
                        regions.join(", ")
                    );
                }
            }
            for voided in changed.voided {
                println!(
                    "voided {} plan {} (job {}): it was made from the old DAT, to write to {}",
                    voided_kind(voided.kind),
                    voided.plan,
                    voided.job,
                    voided.writes_to
                );
            }
            for folder in changed.library_folders {
                println!(
                    "play library folder {}/{} is stale until you build a selection of the new DAT there",
                    folder.root, folder.path
                );
            }
            Ok(())
        }
        Command::Set {
            command:
                SetCommand::Edit {
                    name,
                    may_change,
                    read_only,
                    dat: None,
                },
        } => {
            let store = open_store(store)?;
            let changed = match may_change || read_only {
                true => store.set_repairs_may_change(&name, may_change, ACTOR),
                false => store.source_set(&name).map(|source_set| SourceSetChanged {
                    source_set,
                    voided: Vec::new(),
                }),
            }
            .map_err(|e| e.to_string())?;
            let set = changed.source_set;
            println!("{}: {}", set.name, may_change_line(set.repairs_may_change));
            for voided in changed.voided {
                println!(
                    "voided {} plan {} (job {}): it wrote to {}, which Stage Select may no longer change",
                    voided_kind(voided.kind),
                    voided.plan,
                    voided.job,
                    voided.writes_to
                );
            }
            Ok(())
        }
        Command::Set {
            command:
                SetCommand::Coverage {
                    name,
                    regions,
                    presets,
                    clear,
                    clone_lists,
                },
        } => {
            let store = open_store(store)?;
            let set = match coverage(regions, presets, clone_lists.as_deref())? {
                Some(regions) => store.set_coverage(&name, Some(&regions)),
                None if clear => store.set_coverage(&name, None),
                None => store.source_set(&name),
            }
            .map_err(|e| e.to_string())?;
            println!("{}: {}", set.name, covers(set.coverage.as_deref()));
            Ok(())
        }
        Command::Ingest {
            command: IngestCommand::Register { root },
        } => {
            let folder = open_store(store)?
                .register_ingest_folder(&root)
                .map_err(|e| e.to_string())?;
            println!(
                "{}: registered as an ingest folder at {}",
                folder.root, folder.path
            );
            Ok(())
        }
        Command::Ingest {
            command: IngestCommand::Scan { root },
        } => {
            let job = open_store(store)?
                .scan_ingest_folder(&root, "the Operator")
                .map_err(|e| e.to_string())?;
            match job.error {
                Some(error) if job.state != JobState::Succeeded => {
                    Err(format!("the scan of {root} failed: {error}"))
                }
                _ => {
                    // No Service scans the folder again on its own here, so say when another scan could assess
                    // what this one left settling.
                    match job.settling {
                        Some(left) => println!(
                            "{root}: scanned (job {}); {} still settling; scan again from {}",
                            job.id,
                            match left.items {
                                1 => "1 item is".to_owned(),
                                n => format!("{n} items are"),
                            },
                            left.settles_at
                        ),
                        None => println!("{root}: scanned (job {})", job.id),
                    }
                    Ok(())
                }
            }
        }
        Command::Ingest {
            command: IngestCommand::Items { root },
        } => {
            for item in open_store(store)?
                .ingest_items(&root)
                .map_err(|e| e.to_string())?
            {
                let proposal = match &item.assessment.proposal {
                    Some(Proposal::SourceSet {
                        source_set,
                        game,
                        need,
                    }) => format!("{source_set}: {game} ({})", need.label()),
                    Some(Proposal::Addition {
                        system: Some(system),
                    }) => {
                        format!("addition for {system}")
                    }
                    Some(Proposal::Addition { system: None }) => "addition".to_owned(),
                    Some(Proposal::DatImport) => "DAT import".to_owned(),
                    Some(Proposal::SupportFileImport) => "support file import".to_owned(),
                    None => item.reason.clone().unwrap_or_default(),
                };
                println!(
                    "{}\t{}\t{}\t{proposal}",
                    item.id,
                    item.state.as_str(),
                    item.name
                );
            }
            Ok(())
        }
        Command::Set {
            command: SetCommand::Holds { name },
        } => {
            print_holds(
                open_store(store)?
                    .source_set_holds(&name)
                    .map_err(|e| e.to_string())?,
            );
            Ok(())
        }
        Command::Set {
            command: SetCommand::Unregister { name },
        } => {
            print_unregistration(
                open_store(store)?
                    .unregister_source_set(&name)
                    .map_err(|e| e.to_string())?,
            );
            Ok(())
        }
        Command::Ingest {
            command: IngestCommand::Holds { root },
        } => {
            print_holds(
                open_store(store)?
                    .ingest_folder_holds(&root)
                    .map_err(|e| e.to_string())?,
            );
            Ok(())
        }
        Command::Ingest {
            command: IngestCommand::Unregister { root },
        } => {
            print_unregistration(
                open_store(store)?
                    .unregister_ingest_folder(&root)
                    .map_err(|e| e.to_string())?,
            );
            Ok(())
        }
        Command::Library {
            command: LibraryCommand::Holds { id },
        } => {
            print_holds(
                open_store(store)?
                    .library_folder_holds(id)
                    .map_err(|e| e.to_string())?,
            );
            Ok(())
        }
        Command::Library {
            command: LibraryCommand::Unregister { id },
        } => {
            print_unregistration(
                open_store(store)?
                    .unregister_library_folder(id)
                    .map_err(|e| e.to_string())?,
            );
            Ok(())
        }
        Command::Library {
            command: LibraryCommand::Remove { id, games, action },
        } => {
            let plan = open_store(store)?
                .plan_game_removal(
                    id,
                    &stage_select_api::build::RemoveGames {
                        games,
                        action: action.into(),
                    },
                )
                .map_err(|e| e.to_string())?;
            println!(
                "planned removing them as plan {}; review and approve it in the workbench",
                plan.id
            );
            Ok(())
        }
        Command::Library {
            command: LibraryCommand::Delete { id },
        } => {
            let plan = open_store(store)?
                .plan_folder_deletion(id)
                .map_err(|e| e.to_string())?;
            println!(
                "planned deleting the folder as plan {}; review and approve it in the workbench",
                plan.id
            );
            if let Some(deletion) = &plan.content.folder_deletion {
                for left in &deletion.left {
                    println!("left\t{}\t{}", left.name, left.why);
                }
            }
            Ok(())
        }
        Command::Library {
            command: LibraryCommand::Recreate { id },
        } => {
            let plan = open_store(store)?
                .plan_library_folder_recreation(id)
                .map_err(|e| e.to_string())?;
            println!(
                "planned recreating the folder as recreation {}; review and approve it in the workbench",
                plan.id
            );
            for folder in &plan.creates {
                println!("creates\t{folder}");
            }
            for game in &plan.abandons {
                println!(
                    "gives up\t{}\tits only copy was lost in the folder",
                    game.game
                );
            }
            Ok(())
        }
        Command::Library {
            command: LibraryCommand::Restore { id, games },
        } => {
            let folder = open_store(store)?
                .restore_games(id, &stage_select_api::build::RestoreGames { games })
                .map_err(|e| e.to_string())?;
            println!(
                "restored; the next build of play library folder {} puts them back",
                folder.id
            );
            for game in &folder.removed {
                println!("still removed\t{}", game.name);
            }
            Ok(())
        }
        Command::Additions {
            command: AdditionsCommand::Holds { system },
        } => {
            print_holds(
                open_store(store)?
                    .additions_set_holds(&system)
                    .map_err(|e| e.to_string())?,
            );
            Ok(())
        }
        Command::Additions {
            command: AdditionsCommand::Unregister { system },
        } => {
            print_unregistration(
                open_store(store)?
                    .unregister_additions_set(&system)
                    .map_err(|e| e.to_string())?,
            );
            Ok(())
        }
        Command::Root {
            command: RootCommand::Holds { name },
        } => {
            let holds = open_store(store)?
                .root_holds(&name)
                .map_err(|e| e.to_string())?;
            if holds.holds.is_empty() {
                println!(
                    "nothing is registered in {name}; you can unregister it with `stage-select root unregister {name}`"
                );
            }
            for hold in holds.holds {
                println!("{hold}");
            }
            Ok(())
        }
        Command::Root {
            command: RootCommand::List,
        } => {
            let roots = open_store(store)?.roots_view();
            if roots.is_empty() {
                println!("no roots are registered; register one with `stage-select root register`");
            }
            for root in roots {
                println!("{}", root_line(&root));
            }
            Ok(())
        }
        Command::Root {
            command:
                RootCommand::Register {
                    name,
                    path,
                    create,
                    options,
                },
        } => {
            let spec = RootSpec {
                create,
                ..options.apply(RootSpec::new(&name, path))
            };
            let store = open_store(store)?;
            let root = store
                .register_root(&spec, ACTOR)
                .map_err(|e| e.to_string())?;
            let created = store
                .root_changes(&name)
                .map_err(|e| e.to_string())?
                .pop()
                .and_then(|c| c.created_folder);
            if let Some(created) = created {
                println!("created folder {created}");
            }
            println!("registered {}", root_line(&root.view()));
            Ok(())
        }
        Command::Root {
            command:
                RootCommand::Edit {
                    name,
                    path,
                    options,
                },
        } => {
            let store = open_store(store)?;
            let mut spec = store
                .roots_view()
                .iter()
                .find(|r| r.name == name)
                .map(RootSpec::from)
                .ok_or_else(|| format!("there is no root {name}"))?;
            if let Some(path) = path {
                spec.path = path.display().to_string();
            }
            let spec = options.apply(spec);
            let edited = store
                .edit_root(&name, &spec, ACTOR)
                .map_err(|e| e.to_string())?;
            println!("edited {}", root_line(&edited.root));
            for voided in edited.voided {
                println!(
                    "voided {} plan {} (job {}): it wrote to {}, where {name} no longer lets Stage Select write",
                    voided_kind(voided.kind),
                    voided.plan,
                    voided.job,
                    voided.writes_to
                );
            }
            Ok(())
        }
        Command::Root {
            command: RootCommand::Unregister { name },
        } => {
            open_store(store)?
                .unregister_root(&name, ACTOR)
                .map_err(|e| e.to_string())?;
            println!("{name}: unregistered; no file was touched");
            Ok(())
        }
        Command::Profile {
            command: ProfileCommand::Retire { name },
        } => {
            open_store(store)?
                .retire_profile(&name)
                .map_err(|e| e.to_string())?;
            println!("{name}: retired; it is hidden from new choices until you restore it");
            Ok(())
        }
        Command::Profile {
            command: ProfileCommand::Restore { name },
        } => {
            open_store(store)?
                .restore_profile(&name)
                .map_err(|e| e.to_string())?;
            println!("{name}: restored");
            Ok(())
        }
        Command::Unregistered {
            command: UnregisteredCommand::List,
        } => {
            for record in open_store(store)?
                .unregistered()
                .map_err(|e| e.to_string())?
            {
                println!(
                    "{}\t{}\t{}\t{}:{}\tunregistered {}\taudits={} selections={} builds={} jobs={} kept_files={}",
                    record.kind.as_str(),
                    record.id,
                    record.name,
                    record.root,
                    record.path,
                    record.unregistered_at,
                    record.audits,
                    record.selections,
                    record.builds,
                    record.jobs,
                    record.kept_files
                );
            }
            Ok(())
        }
        Command::Unregistered {
            command: UnregisteredCommand::History { kind, id },
        } => {
            let history = open_store(store)?
                .unregistered_history(kind, id)
                .map_err(|e| e.to_string())?;
            let record = &history.record;
            println!(
                "{} {} ({}:{}): registered {}, unregistered {}",
                record.kind.label(),
                record.name,
                record.root,
                record.path,
                record.registered_at,
                record.unregistered_at
            );
            for audit in &history.audits {
                println!(
                    "audit\t{}\t{}\t{}",
                    audit.id,
                    audit.finished_at,
                    shown_version(&audit.dat_revision_version)
                );
            }
            for selection in &history.selections {
                println!(
                    "selection\t{}\t{}\t{} v{}",
                    selection.id,
                    selection.created_at,
                    selection.profile.name,
                    selection.profile.version
                );
            }
            for build in &history.builds {
                println!(
                    "build\t{}\t{}\t{}",
                    build.id,
                    build.state.as_str(),
                    build.started_at
                );
            }
            for job in &history.jobs {
                println!(
                    "job\t{}\t{}\t{}\t{}",
                    job.id,
                    job.kind.as_str(),
                    job.state.as_str(),
                    job.created_at
                );
            }
            Ok(())
        }
        Command::Unregistered {
            command: UnregisteredCommand::Forget { kind, id },
        } => {
            let forgotten = open_store(store)?
                .forget(kind, id)
                .map_err(|e| e.to_string())?;
            println!(
                "{} {}: forgotten: {} audits, {} selections, {} builds, {} jobs and {} DAT revisions nothing else \
                 used were removed from the store; no file was touched",
                forgotten.kind.label(),
                forgotten.name,
                forgotten.audits,
                forgotten.selections,
                forgotten.builds,
                forgotten.jobs,
                forgotten.dat_revisions
            );
            Ok(())
        }
        Command::Set {
            command: SetCommand::List,
        } => {
            for set in open_store(store)?
                .source_sets()
                .map_err(|e| e.to_string())?
            {
                let last = match &set.last_verified_against {
                    Some(l) => format!(
                        "last verified against {} ({})",
                        l.sha256,
                        shown_version(&l.version)
                    ),
                    None => "never audited".to_owned(),
                };
                println!(
                    "{}\t{}:{}\t{}\t{last}",
                    set.name, set.root, set.path, set.dat
                );
            }
            Ok(())
        }
        Command::Set {
            command: SetCommand::History { name },
        } => {
            for audit in open_store(store)?
                .history(&name)
                .map_err(|e| e.to_string())?
            {
                let findings = Finding::ALL
                    .iter()
                    .map(|f| format!("{}={}", f.as_str(), audit.findings[f]));
                let games = GameStatus::ALL
                    .iter()
                    .map(|g| format!("{}={}", g.as_str(), audit.games[g]));
                let warnings = audit
                    .warnings
                    .iter()
                    .map(|(w, n)| format!("{}={n}", w.as_str()));
                let counts: Vec<String> = findings.chain(games).chain(warnings).collect();
                println!(
                    "{}\t{}\t{} ({})\t{}\tevidence={}\t{}",
                    audit.id,
                    audit.finished_at,
                    audit.dat_revision_sha256,
                    shown_version(&audit.dat_revision_version),
                    counts.join(" "),
                    audit.evidence.as_str(),
                    if audit.pruned { "summary" } else { "full" }
                );
            }
            Ok(())
        }
    }
}

/// What importing a DAT revision, cue pack or support file did, as the end of its line.
fn imported(outcome: ImportOutcome) -> &'static str {
    match outcome {
        ImportOutcome::Added => "imported",
        ImportOutcome::AlreadyImported => "already imported",
        ImportOutcome::Restored => "already imported; its file is restored",
    }
}

/// "1 cue sheet", "2 cue sheets".
fn cue_sheets(n: u64) -> String {
    match n {
        1 => "1 cue sheet".into(),
        n => format!("{n} cue sheets"),
    }
}
