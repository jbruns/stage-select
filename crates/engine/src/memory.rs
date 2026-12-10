//! Reads the Service's memory: its cgroup v2 files where it runs in a container, or else its process's own figures.
//! Every file read is world-readable and read-only, so reading needs no capability, mount or write access
//! (ADR 0006). The readings are for the Operator to see: nothing is sized from them.

use std::path::{Path, PathBuf};

use stage_select_api::{MemoryLimit, MemorySource, ServiceMemory};

/// Where memory is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Files {
    /// The cgroup v2 folder: inside a container, `/sys/fs/cgroup` is its own cgroup.
    pub cgroup: PathBuf,
    /// The process's status file, read where the cgroup's files aren't there.
    pub process_status: PathBuf,
}

impl Default for Files {
    fn default() -> Files {
        Files {
            cgroup: PathBuf::from("/sys/fs/cgroup"),
            process_status: PathBuf::from("/proc/self/status"),
        }
    }
}

impl Files {
    /// The memory now: the cgroup's figures where its `memory.current` and `memory.stat` read, or else the
    /// process's; none where neither does. The root cgroup, outside a container, has no `memory.current`, so a
    /// Service run there reads its process.
    pub fn read(&self) -> Option<ServiceMemory> {
        self.cgroup().or_else(|| self.process())
    }

    fn cgroup(&self) -> Option<ServiceMemory> {
        let read = |name: &str| std::fs::read_to_string(self.cgroup.join(name)).ok();
        let total_bytes = read("memory.current")?.trim().parse().ok()?;
        let anon_bytes = stat_anon(&read("memory.stat")?)?;
        Some(ServiceMemory {
            source: MemorySource::Cgroup,
            anon_bytes,
            total_bytes,
            peak_bytes: read("memory.peak").and_then(|p| p.trim().parse().ok()),
            limit: Some(read("memory.max").map_or(MemoryLimit::Unread, |m| limit(&m))),
        })
    }

    fn process(&self) -> Option<ServiceMemory> {
        process_status(&std::fs::read_to_string(&self.process_status).ok()?)
    }

    /// Files under `dir`, as a test lays them out: `dir/cgroup` and `dir/status`.
    pub fn under(dir: &Path) -> Files {
        Files {
            cgroup: dir.join("cgroup"),
            process_status: dir.join("status"),
        }
    }
}

/// The `anon` line of `memory.stat`, in bytes.
fn stat_anon(stat: &str) -> Option<u64> {
    stat.lines()
        .find_map(|line| line.strip_prefix("anon "))
        .and_then(|n| n.trim().parse().ok())
}

/// `memory.max`: a number of bytes, or `max` for no limit; anything else is unread.
fn limit(max: &str) -> MemoryLimit {
    match max.trim() {
        "max" => MemoryLimit::Max,
        n => n.parse().map_or(MemoryLimit::Unread, MemoryLimit::Bytes),
    }
}

/// The process's figures from `/proc/self/status`: `RssAnon`, `VmRSS` and `VmHWM`, each in kB.
fn process_status(status: &str) -> Option<ServiceMemory> {
    let field = |name: &str| {
        status.lines().find_map(|line| {
            let value = line.strip_prefix(name)?.strip_prefix(':')?;
            let kib: u64 = value.trim().strip_suffix("kB")?.trim().parse().ok()?;
            Some(kib.saturating_mul(1024))
        })
    };
    Some(ServiceMemory {
        source: MemorySource::Process,
        anon_bytes: field("RssAnon")?,
        total_bytes: field("VmRSS")?,
        peak_bytes: field("VmHWM"),
        limit: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, text: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), text).unwrap();
    }

    const STAT: &str = "anon 104857600\nfile 734003200\nkernel 1048576\nanon_thp 0\n";
    const STATUS: &str = "Name:\tstage-select\nVmPeak:\t  900000 kB\nVmHWM:\t   61440 kB\n\
                          VmRSS:\t   51200 kB\nRssAnon:\t   40960 kB\nRssFile:\t   10240 kB\nThreads:\t9\n";

    #[test]
    fn the_cgroups_figures_are_read_and_a_limit_of_max_is_no_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let files = Files::under(tmp.path());
        write(&files.cgroup, "memory.current", "838860800\n");
        write(&files.cgroup, "memory.stat", STAT);
        write(&files.cgroup, "memory.peak", "1223688192\n");
        write(&files.cgroup, "memory.max", "max\n");
        assert_eq!(
            files.read(),
            Some(ServiceMemory {
                source: MemorySource::Cgroup,
                anon_bytes: 104_857_600,
                total_bytes: 838_860_800,
                peak_bytes: Some(1_223_688_192),
                limit: Some(MemoryLimit::Max),
            })
        );
        write(&files.cgroup, "memory.max", "1073741824\n");
        assert_eq!(
            files.read().unwrap().limit,
            Some(MemoryLimit::Bytes(1 << 30))
        );
        // memory.max unreadable while the rest reads: the limit is unknown, not absent.
        std::fs::remove_file(files.cgroup.join("memory.max")).unwrap();
        assert_eq!(files.read().unwrap().limit, Some(MemoryLimit::Unread));
        write(&files.cgroup, "memory.max", "garbled\n");
        assert_eq!(files.read().unwrap().limit, Some(MemoryLimit::Unread));
        write(&files.cgroup, "memory.max", "max\n");
        // A kernel before memory.peak.
        std::fs::remove_file(files.cgroup.join("memory.peak")).unwrap();
        assert_eq!(files.read().unwrap().peak_bytes, None);
    }

    #[test]
    fn with_no_cgroup_files_the_process_figures_are_read_and_with_neither_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let files = Files::under(tmp.path());
        assert_eq!(files.read(), None, "neither");
        write(tmp.path(), "status", STATUS);
        assert_eq!(
            files.read(),
            Some(ServiceMemory {
                source: MemorySource::Process,
                anon_bytes: 40960 * 1024,
                total_bytes: 51200 * 1024,
                peak_bytes: Some(61440 * 1024),
                limit: None,
            })
        );
        // The root cgroup outside a container has memory.stat but no memory.current.
        write(&files.cgroup, "memory.stat", STAT);
        assert_eq!(files.read().unwrap().source, MemorySource::Process);
    }

    #[test]
    fn unreadable_figures_read_as_none() {
        assert_eq!(stat_anon("file 1\nanon_thp 0\n"), None);
        assert_eq!(limit("lots"), MemoryLimit::Unread);
        assert_eq!(process_status("VmRSS:\t51200 kB\n"), None, "no RssAnon");
    }
}
