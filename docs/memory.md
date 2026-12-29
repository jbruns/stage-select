# Memory

How much memory Stage Select uses, what a deployment needs as a sum the Operator can read off, and how to measure it
again.

## The rule

The Service's memory doesn't grow without bound or without explanation. What it holds follows the DATs and Source Sets
it works on and the work it is given, and each kind of work that adds to it is bounded by a setting. So what a
deployment needs is a sum: what the Service holds for the Jobs it runs, as measured, and then each condition that adds
to that, with its cost and the setting that bounds it.

**What the Service holds, as measured.** On the Host on 0.22.0, one Job at a time, against the MAME 0.289 non-merged
Source Set (44,166 ZIPs and 687 Disk folders holding 1,042 CHDs as registered, 44,093 Games Complete) and the 0.289
ListXML: the most anonymous memory the Service held, by the workbench, but for planning, which is a request, not a
Job, and has the sampler's alone (see "Arcade sets on the Host, 0.22.0").

| Job or request                                   | Most held                                                  |
|--------------------------------------------------|------------------------------------------------------------|
| At rest                                          | 26 to 51 MiB, on 54 threads                                |
| Full Audit                                       | 466 and 475 MiB under 1G; 482 MiB under 2G, unthrottled    |
| Selection                                        | 220 MiB                                                    |
| Planning a Build, of a Selection or the full set | 357 MiB, sampled                                           |
| Build                                            | 309 MiB with nothing to do; 269 MiB under Single Copy      |

Each figure is the Service's own while the Job ran, so it counts what the Service holds at rest. None of them includes
reading a 7z or making a CHD: a 7z is read only in an Ingest Folder, and a MAME Build copies its Disks and makes no CHD.
A DAT much larger than this ListXML, or a Source Set of many more files, needs measuring again.

**What adds to it.**

- **Reading 7z**, which only an ingest scan, a Change Plan of an Ingest Folder, and a Repair or an Addition from one do:
  `archive_workers` × (`max_dictionary_mib` + 24 MiB), at least 32 MiB a worker, across every Job. With the defaults,
  2 workers and 128 MiB, 304 MiB. See "7z: the archive gate".
- **Making CHDs**, which only a Build of discs does: 2.5 MiB for each hash worker in force, since any of them may be
  compressing a CHD; for each Build making one, 1.5 MiB + 115 bytes × the hunks of its largest disc of at most 262,144
  hunks, 30.25 MiB at most; and `large_chds` × 199 MiB for the large CHDs in the making, 1 by default. See "Making a
  CHD".
- **Jobs at once**, at most the `concurrent` Ceiling. Each Job that runs beside another adds what it holds. Every figure
  above was measured one Job at a time, and none of Jobs running together, on the Host or off it.

So the Operator sizes the limit at about:

> the largest peak of a Job run alone, or the peaks of the Jobs that may run at once added together, each without 7z
> or a CHD being made + `archive_workers` × (`max_dictionary_mib` + 24 MiB, at least 32 MiB) + the hash workers in
> force × 2.5 MiB + for each Build that may run at once, 1.5 MiB + 115 bytes × the hunks
> of the largest disc of at most 262,144 hunks it makes a CHD of (30.25 MiB at most) + `large_chds` × 199 MiB

The terms add as an upper estimate. Adding peaks counts the Service at rest once for each Job, and nobody has measured
any two of these terms together on a Host.

A Disk's read is in an Audit's peak already, when the Audit's files include Disks, as the Host's MAME Source Set's do:
since #524 at most 4 MiB for each reader on a Disk, so under 192 MiB at the readers Ceiling of 48 (see "Many Disks at
once" below). A peak measured with no Disk among the files leaves out up to readers × 4 MiB.

**With the defaults, for the Host's MAME Source Set,** with the 48 hash workers every Job of the run had allowed (#532),
all in force at the unthrottled Pace, every term at its most:

| Term                                                   | MiB      |
|--------------------------------------------------------|---------:|
| The largest peak of a Job run alone, the full Audit    | 482      |
| 7z: 2 × (128 + 24)                                     | 304      |
| Hash workers making CHDs: 48 × 2.5                     | 120      |
| One Build's CHD: 1.5 + 30.25                           | 31.75    |
| Large CHDs: 1 × 199                                    | 199      |
| In all                                                 | 1,136.75 |

At the default Pace, half of each Ceiling, 1 archive worker and 24 hash workers make the 7z term 152 MiB and the hash
worker term 60 MiB, 924.75 MiB in all.

Where 1G sits: every kind of step measured on the Host ran under a real 1G limit, with no swap device, and none came
near it. The Audits peaked at about half the limit, and every other step held less. For this Source Set alone, one Job at a
time, none of the other terms arises: an Audit reads no 7z and makes no CHD, and a MAME Build makes none. They arise
with an Ingest Folder receiving 7z archives and a Source Set of discs whose Builds make CHDs. At their defaults the 7z
and CHD terms add 654.75 MiB to the Audit's 482, past 1G at the unthrottled Pace; neither was measured on a Host
(see "Not measured" under "Arcade sets on the Host, 0.22.0").

**The Service gives memory back when a Job ends.** Its own memory fell from 359 MiB to under 60 MiB within 4 s of the
first Audit ending, within 3 s of the second, and from 365 MiB to 58 MiB within 5 s of the third. At rest it holds 26 to
51 MiB on 54 threads, against 114 to 165 threads at most during an Audit. It stayed responsive under every step: no
fetch of `/metrics` failed, and the slowest took 0.16 s, during a full Audit at the unthrottled Pace.

How much room to leave above the sum is the Operator's choice. Room protects against what the sum doesn't hold: a DAT
or a Source Set larger than the one measured, Jobs running together, which nobody has measured, and page cache, which
the container is charged for and the kernel reclaims under the limit.

**A starting point of 2G.** The Operator decided (#532) that 2G is the limit the README suggests to start from, for an
Operator who would rather not work the sum out, and set the Host's limit at 2G. It covers the worked example above,
1,136.75 MiB with 7z, CHD making and a large CHD all in use beside an unthrottled full Audit of the Host's MAME Source
Set, with room left, so that turning on the heavier features doesn't surprise the Operator; 1G is enough for the
measured work alone. 2G is not measured: nothing ran that combination.

## Method

The Service reads its own memory and records it per Job (#528), so a Job's peaks are read from the workbench.

- **A Job's peaks.** Open the Job in Activity. Its detail shows **Memory the service held**, the most anonymous memory
  the Service held while the Job ran, and **Memory in all**, the most charged to the container in all, against the limit
  in force. Both are sampled twice a second and as the Job ends, and written to the store every 2 seconds once a peak
  has risen by a mebibyte, so a Job the kernel stopped at the limit (Interrupted, "the service stopped unexpectedly while
  the job was running", with these figures) keeps the most it saw up to its last write. They are the Service's figures while the Job ran, not the Job's
  alone: measure one Job at a time, with nothing else running, as the Results below were. The API has the same as the
  Job's `memory`: `anon_peak_bytes`, `total_peak_bytes` and `limit`.
- **Now.** Activity's strip shows the memory held and the total against the limit now, from `GET /api/v1/status`
  (`memory`) at rest and from each `throughput` event while Jobs run. Its tooltip gives `memory.peak`, the most
  since the container started.
- **Where they come from.** Inside the container, `/sys/fs/cgroup` is its own cgroup: memory held is `memory.stat`'s
  `anon`, the total is `memory.current`, the limit is `memory.max` (`max` reads as no limit, and a `memory.max` that
  can't be read as a limit unknown). They are world-readable
  and need no capability or mount. Where they aren't there, as outside a container, the workbench names its figures
  the process's own (`RssAnon`, `VmRSS` from `/proc/self/status`) and shows no limit.
- **Lead with memory held.** The total is mostly page cache under a generous limit, and the kernel reclaims it under a
  tight one, so the anonymous memory is what decides whether a Job fits.

A request that isn't a Job, such as planning a build, has no detail of its own, and the strip doesn't refresh while it
runs: read the Host's `memory.peak` as below.

### Without the workbench

The container's cgroup v2 `memory.peak` records the highest memory use since the cgroup was created. On Linux 6.12, a
write to `memory.peak` resets the peak only for the open file that wrote it. A reading therefore has to come from a
process that holds the file open for the whole measurement.

1. Find the container's cgroup folder: `/sys/fs/cgroup/docker/<container id>`.
2. Run a small helper container with that folder mounted read-write at `/cg`. The helper:
   - opens `/cg/memory.peak` and keeps it open;
   - writes `0` to it whenever it receives `SIGUSR1`, which resets its peak;
   - prints the peak every 5 seconds when it changes.

   ```python
   import os, time, signal
   fd = os.open("/cg/memory.peak", os.O_RDWR)
   def rd(): return int(os.pread(fd, 64, 0).decode())
   def reset(*a):
       os.write(fd, b"0"); print(time.strftime("%H:%M:%S"), "RESET", rd(), flush=True)
   signal.signal(signal.SIGUSR1, reset)
   reset()
   last = 0
   while True:
       time.sleep(5)
       p = rd()
       if p != last:
           print(time.strftime("%H:%M:%S"), "peak", p, "MiB", round(p / 1048576, 1), flush=True)
           last = p
   ```

3. Before each job you measure, send the helper `SIGUSR1` (`docker kill -s USR1 <helper>`). After the job, read the
   helper's log and match the timestamps to the job's start and end in the jobs list.
4. Remove the helper when you're done.

`memory.peak` counts page cache charged to the container as well as the service's own memory. The page cache holds
mostly the store, and the kernel reclaims it under the limit, so a peak is an upper bound. `memory.stat` gives the
split: at rest after these measurements, 14 MiB was anonymous memory and 20 MiB page cache.

## Results

### 0.4.0

Measured on version 0.4.0, with a 512M limit and one CPU, when selection ran Retool in Python, in a child process
inside the container. Selection now runs inside Stage Select, so the selection rows below no longer apply: see the
PlayStation measurements that follow. The Atari 2600 source set has 802 files and its DAT describes 872 games. The Game Boy Advance source set has 3,559 ZIPs, and the build wrote 961 games (3.3 GB).

| Job or request                      | Atari 2600 | Game Boy Advance |
|-------------------------------------|-----------:|-----------------:|
| Full audit                          | 17.6 MiB   | 26.3 MiB (7 min 19 s) |
| Incremental audit, nothing changed  | 18.8 MiB   |                  |
| Forced full audit                   | 18.1 MiB   |                  |
| Repair, planning                    | 17.2 MiB   |                  |
| Repair, with its follow-up audit    | 19.0 MiB   |                  |
| Selection                           | 28–32 MiB  | 77.5 MiB         |
| Selection profile preview           |            | 84.7 MiB         |
| Folder check, then build            |            | under 77.5 MiB (85 s) |
| Ingest scan, then addition          |            | under 33.9 MiB   |

The service idles at 16–19 MiB.

Audits, repairs and builds grow with the number of files, not with their size in bytes: a 3.3 GB build peaked lower
than the selection before it.

The selection engine, and the profile preview that runs it, use the most memory, and grow with the DAT. The Game Boy
Advance DAT is about four times the size of the Atari 2600 DAT, and used about 2.5 times the memory.

### PlayStation, 0.6.0 and 0.7.0

The PlayStation (America) source set has 2,027 games in ZIPs. Its Redump DAT is far larger than the Game Boy Advance
DAT. These are whole-container peaks since the container started, read from `memory.peak` without a reset, with a 512M
limit and one CPU. Each covers every job since that start, so it is an upper bound for any one of them.

| Version | Jobs since the container started                                                   | Peak       |
|---------|------------------------------------------------------------------------------------|-----------:|
| 0.6.0   | Full audit, repair, selections with shadow mode, a 3 h play-library build, and its check | 195.75 MiB |
| 0.7.0   | Selections for PlayStation, Atari 2600 and Game Boy Advance                        | 172 MiB    |

At rest after the 0.7.0 selections, the container held 12 MiB of anonymous memory and 10 MiB of page cache.

The limit was therefore set at 400M, by the rule of the time: twice the largest peak, 195.75 MiB, rounded up. Measure
again before adding a system whose DAT is much larger than PlayStation's, and raise the limit if its selection needs
it.

The image has no shell, so read `memory.peak` from the Host. If you can't reach Docker there, find the cgroup folder
from the service's process: `/sys/fs/cgroup` followed by the path in `/proc/<pid>/cgroup`.

### MAME ListXML, 0.16.1

A MAME 0.289 ListXML is 326,688,140 bytes and describes about 50,000 machines, far larger than any Redump or No-Intro
DAT. Dropped into an Ingest Folder on the Host under the 400M limit, the scan that assessed it was killed for memory.

These peaks were measured off the Host: a release build on macOS, with peak RSS from `/usr/bin/time -l` or from
sampling `ps`, each step in its own process. They are not `memory.peak` readings. The source set was registered
read-only against `MAME/MAME` and held 31 fake ZIPs named for real machines.

| Job or request                                                     | Peak RSS | Time   |
|--------------------------------------------------------------------|---------:|-------:|
| Ingest scan that assesses the ListXML                              | 534 MiB  | 1.9 s  |
| `dat import`                                                       | 558 MiB  | 1.5 s  |
| Audit: quick, full or incremental (empty folder or 31 ZIPs)        | 636–642 MiB | 1.8 s |
| `select`, with or without the curated list                         | 635–639 MiB | 1.4 s |
| Service: selection profile preview                                 | 516 MiB  | 1.5 s  |
| Service: selection job                                             | 651 MiB  | 1.6 s  |
| Service: plan a build, then run it (no game written)               | 876 MiB  | 5.2 s  |
| Ingest scan of a small file, with a source set following `MAME/MAME` | 608 MiB | 1.4 s |
| Service at rest                                                    | 22 MiB   |        |

Each peak follows the DAT, not the source set: the empty folder and the 31 ZIPs peak the same. Every job holds the
ListXML's raw bytes and the parsed DAT at once, and every Ingest scan parses every source set's DAT revision, so with
a MAME source set registered, even a scan of a 6-byte file needs about 600 MiB.

These are lower bounds for the Host. Its `memory.peak` counts page cache too, the image uses musl's allocator, a real
set adds per-file audit and build state, and CHD verification, repair planning and support files weren't measured.
By the rule of the time, a MAME source set needed a limit of about 2G: twice the largest peak, 876 MiB, plus the 7z term
below. Measure on the Host with `memory.peak` at the MAME acceptance.

### MAME ListXML, after #487

A DAT is now parsed as it is read and hashed as it streams, so no job holds its raw bytes beside the parsed DAT, and
an Ingest scan matches against each DAT Revision's Ingest index in the store instead of parsing a DAT. A fetched DAT
is decompressed to a scratch file rather than into memory. A DAT uploaded through the workbench was still held whole,
as the upload was, until #490.

Measured as above: a release build on macOS, peak RSS from `/usr/bin/time -l` for a command and from sampling `ps`
every 20 ms for the service, each step in its own process (a fresh service for each service step), with a local copy
of the same 0.289 ListXML (319,966,163 bytes on disk) and a read-only source set following `MAME/MAME` holding 31
fake ZIPs named for real machines.

| Job or request                                                     | 0.16.1   | After #487 | Time  |
|--------------------------------------------------------------------|---------:|-----------:|------:|
| Ingest scan that assesses the ListXML                              | 534 MiB  | 229 MiB    | 2.1 s |
| `dat import`, which now also builds the Ingest index               | 558 MiB  | 275 MiB    | 2.6 s |
| Audit: quick, full or incremental (31 ZIPs)                        | 636–642 MiB | 336–342 MiB | 2.0 s |
| `select`, with or without the curated list                         | 635–639 MiB | 324 MiB  | 1.5 s |
| Service: selection profile preview                                 | 516 MiB  | 332 MiB    | 1.6 s |
| Service: selection job                                             | 651 MiB  | 323 MiB    | 1.9 s |
| Service: plan a build, then run it (no game written)               | 876 MiB  | 567 MiB    | 6.1 s |
| Ingest scan of a small file, with a source set following `MAME/MAME` | 608 MiB | 54 MiB    | 0.1 s |
| Service at rest                                                    | 22 MiB   | 21 MiB     |       |

What is left follows the parsed DAT, about 210 MiB for this ListXML, and what each job builds from it; planning a
build still adds about 240 MiB beyond that. #490 holds the work to bring every job under about 400 MiB. By the rule
of the time, a MAME source set then needed a limit of about 1.2G: twice the largest peak, 567 MiB, plus the 7z term below.
The same caveats apply: these are lower bounds for the Host, to be confirmed with `memory.peak` at the MAME
acceptance.

The Ingest index of this ListXML holds 366,360 ROMs and Disks and 50,368 Games, and takes about 49 MiB of the store's
database, its indexes included. It is on disk, not in memory, and a revision's index is dropped with its file.

### Arcade sets on the Host, 0.17.0

Measured on the Host at the M9 acceptance (#491), with a 1G limit and 48 CPUs, by the method above. The helper also
sampled `anon` from `memory.stat` each second and kept the highest, and read `oom_kill` from `memory.events`. A restart
of the container replaces its cgroup folder, so the helper has to be started again after one.

The MAME 0.289 Source Set is non-merged: 44,166 ZIPs and 687 Disk folders holding 1,042 CHDs. The FinalBurn Neo
1.0.0.02 Source Set is split: 6,685 ZIPs and no CHDs, against a 10 MB DAT.

| Job or request                                                         | `memory.peak` | Highest anonymous |
|------------------------------------------------------------------------|--------------:|------------------:|
| MAME: Ingest scan that assesses the ListXML, then the approved import  | 296.5 MiB     | 262.1 MiB         |
| MAME: register the Source Set                                          | 121.8 MiB     | 100.6 MiB         |
| MAME: incremental Audit, unthrottled Pace (48 readers)                 | over 861 MiB, killed after 20 s | over 828 MiB |
| MAME: quick Audit, gentle Pace (12 readers)                            | over 914 MiB, killed after 4 min | over 897 MiB |
| FinalBurn Neo: upload and import the DAT through the DATs screen       | 104.5 MiB     | 82.0 MiB          |
| FinalBurn Neo: register, first Audit (incremental, 16.5 GB in 28 s)    | 164.2 MiB     | 140.3 MiB         |
| FinalBurn Neo: Selection                                               | 284.9 MiB     | 236.2 MiB         |
| FinalBurn Neo: plan and build 2,238 Games (9.9 GB written, 26 min)     | 332.0 MiB     | 284.4 MiB         |

Neither Audit of the MAME Source Set finished. They died of two separate causes (#499), both found by reading the
code and neither yet reproduced end to end:

- **An Entry listed every ROM its payload matched.** In a non-merged set a ROM shared by K Games is in K ZIPs, so K
  Entries each listed K ROMs. Counted from the 0.289 ListXML, a complete non-merged set gives about 362,000 Entries
  listing about 29 million ROMs between them, 6.9 million in the `aristmk6` family alone: gigabytes, built once every
  file had been read. This killed the quick Audit, which had grown by only 22 MiB a minute until then. A split set
  keeps a shared ROM in one ZIP, which is why FinalBurn Neo's stayed flat. ADR 0017's amendment of 2026-12-07 narrows
  the list, and since #499 an Entry lists only what it Counts Towards, and the full list is never built. Counted
  statically from the 0.289 non-merged DAT (its own Game's and its ancestors' ROMs of its name and payload), its
  384,825 Entries list about 396,000 ROMs, against about 40 million when each listed every ROM of its name and
  payload. The engine's `audit_memory` test pins the growth: on a generated family of one 8-ROM BIOS, doubling the
  family from 240 to 480 Games took a full Audit's peak from 40.8 MB to 154.5 MB before #499, and from 4.1 MB to
  8.1 MB after.
- **One `chdman verify` ran for each reader.** On 0.18.0 an incremental or full Audit proved each CHD with chdman, as
  a child process of the reader that reached it, so up to 48 ran at once. `memory.peak` and `memory.stat` count the whole
  container, child processes included. This killed the incremental Audit within 20 seconds. A quick Audit runs no
  chdman. Since #501 every chdman run took a permit of the archive gate, so at most `archive_workers` ran at once;
  since #520 no chdman runs at all: see "Making a CHD" below.

`chdman verify` alone, from the same image, in a container of its own on the Host with 2 CPUs:

| CHD size | `memory.peak` | Time   |
|---------:|--------------:|-------:|
| 0.5 GB   | 37 MiB        | 39 s   |
| 16.8 GB  | 145 MiB       | 17 min |
| 25.1 GB  | 121 MiB       | 15 min |

Those three were too few, and the wrong kind. chdman holds a CHD's whole hunk map, about 13 bytes a hunk, so its
memory follows the number of hunks, not the file's size: a sparse 80 GB hard disk of 19.5 million 4,096-byte hunks is
91.5 MB on disk and cost 257 MiB for over six minutes. On 0.18.0, with the gate holding chdman to two runs, the
incremental Audit was killed at the 1G limit after 56 seconds, and its second attempt ran 2 h 33 min at a peak of
1,024 MiB (898 MiB anonymous) with one chdman run OOM-killed, before the Operator stopped it. The Service's own
anonymous memory stayed between 432 and 474 MiB throughout. Single `chdman verify` runs seen by a sampler:

| CHD                                 | Hunks      | Resident memory |
|-------------------------------------|-----------:|----------------:|
| `cutrope/cutrope.chd`               | not read   | 282 MiB         |
| `acedriv3/adt1005-na-hdd0a.chd`     | 19,537,686 | 257 MiB         |
| `chasehq2/chase_hq_2_v2.0.6.jp.chd` | not read   | 257 MiB         |
| `chamrx1/chamrx1.chd`               | not read   | 201 MiB         |

By their headers, 78 of the Source Set's 1,042 CHDs have maps of 100 MiB or more at 12 bytes a hunk, 15 of 200 MiB or
more, and three of 447 MiB (39 million hunks), so about 480 MiB each for chdman. No limit sized by a rule fits two of
those at once beside the Service. ADR 0035 answers this by reading CHDs in process (#514): a prototype of that reader
verified all 1,042 on the Host, twelve at once, in 86 min 37 s at a 55 MiB peak for its container.

Since #515 an Audit, an Ingest scan and a Build that copies a Disk read its CHD with that reader, the `stage-select-chd`
crate, and run no chdman for it. A compressed v5 map is decoded as the read goes, with a checkpoint every 4,096 hunks
and at most 16 expanded hunks kept (1 MiB at most, since #524, which is one hunk of the largest) for those that refer
back; an uncompressed map, and a v4 one, are read through a 64 KiB window. Its reader hands its hash worker the stored
hunks in batches of at most 256 hunks, 256 KiB and one hunk, or compressed hunks that expand to 1 MiB and one hunk
(since #517), one batch ahead: see "Many Disks at once" below for what that comes to, and "One Disk on several hash
workers" for a large Disk's read. So a read holds a few MiB, and grows by one checkpoint, about 40 bytes, each 4,096 hunks: about 10 KiB
for the largest CHDs above. The crate's `memory` test pins it: from 65,536 hunks to 3,000,000, the peak allocation grows
by less than 128 KiB and stays under 2 MiB.

Measured off the Host (an Apple M-series laptop, release build, one reader and one hash worker, `/usr/bin/time -l`),
against `chdman verify` 0.289 on the same files:

| Synthetic CHD                                                 | Stage Select    | `chdman verify`   |
|---------------------------------------------------------------|-----------------|-------------------|
| 512 MiB hard disk, 131,072 4 KiB hunks, LZMA, 128 MiB on disk | 1.0 s, 3.9 MiB  | 3.2 s, 36 MiB     |
| 4.8 GiB of 10 million 512-byte hunks referring back, 29 MiB   | 11.0 s, 3.7 MiB | 31.0 s, 177 MiB   |

Each is the whole audit, its DAT parsed and its report written, against chdman alone. The second is the shape that
cost chdman 13 bytes a hunk on the Host.

### Arcade sets on the Host, 0.19.0

Measured at the same acceptance (#491) on 0.19.0, with 48 CPUs, 48 readers and 48 hash workers allowed, and the
same MAME 0.289 Source Set. The limit was raised to 8G on the running container to take these; under the 1G limit
the Service was OOM-killed (see below). A second helper sampled `anon` and the Service's open CHDs every 3 seconds.

| Job or request                                                                 | Time        | `memory.peak` | Highest anonymous |
|--------------------------------------------------------------------------------|-------------|--------------:|------------------:|
| Incremental Audit, the 2.62 TiB of Disks no earlier attempt had proven         | 30 min 25 s | 634 MiB       | 603 MiB           |
| Full Audit, forced, default Pace: 382,627 Entries, 6.40 TiB counted            | 57 min 15 s | 666 MiB       | 605 MiB           |
| Selection (profile of 3,154 Games; the curated list, 754 Games)                | 12 s; 6 s   | not taken     | 168 MiB; 314 MiB  |
| Plan a Build of 3,154 Games                                                    | 11 min 44 s | 1,167.5 MiB   | 1,126 MiB         |
| Plan a Build of 754 Games                                                      | 4 min 22 s  | 1,226 MiB     | 1,144 MiB         |
| Build of 754 Games under Single Copy: 748 placed, 8 Disks copied, 6 repacked   | 23 min 0 s  | 1,157 MiB     | 1,099 MiB         |

- **The full Audit** held a median of 479 MiB of anonymous memory. Under the default Pace at most 25 CHDs were open
  at once; of 1,184 samples two were over 600 MiB and none over 700 MiB.
- **Planning a Build is the largest peak,** and follows the Source Set, not the Selection: it reaches its level in
  about 30 seconds and holds it to the end, the same for 754 Games as for 3,154. Approving a plan reaches it again
  before the Build's first item, then the Build runs at about 800 MiB. #490 brings it down: see below.
- **Under the 1G limit** an incremental Audit with no Disk yet proven reached 1,002 MiB (937 MiB anonymous) three
  minutes in at the unthrottled Pace, with 48 CHDs open. After the Pace was set to default it held 550–600 MiB of
  anonymous memory for eleven minutes and was then OOM-killed, and killed again 23 seconds after it was queued again.
  Neither kill recurred with the limit raised, and neither is explained (#524).

The off-Host peaks above were taken with 31 fake ZIPs, so they measured the DAT and none of this. A peak that is to
set a limit has to come from a Source Set with the shape of a real one: its count of files, its shared ROMs, its CHDs.

### Many Disks at once, after #524

Each reader at work on a Disk holds that Disk's read, and nothing bounds what all of them hold together but the readers
Ceiling, so a Disk's read has to be small for 48 of them to fit. On 0.19.0 a reader made its Disk's digester, with its
kept hunks and codecs, before it had a hash worker, so a reader waiting for one already held them; and an open Disk held
up to four batches of 1 MiB and a hunk, and up to 4 MiB of kept hunks. Since #524 a reader holds nothing for a Disk, not
even its map, until its hash worker holds a permit; it keeps at most 1 MiB of expanded hunks, which is one hunk of the
largest it reads; and it hands over batches of at most 256 KiB and one hunk, none queued ahead, so the reader fills one
while its hash worker hashes the other.

Measured with a counting allocator, a release build on macOS, one Disk read on one thread (`verify`), on CHDs chdman
0.289 made from synthetic images:

| CHD                                   | Hunk         | Before #524 | After #524 |
|---------------------------------------|-------------:|------------:|-----------:|
| Hard disk, 4 codecs                   | 4,096 bytes  | 0.35 MiB    | 0.35 MiB   |
| CD, `cdlz`, `cdzl`, `cdfl`            | 19,584 bytes | 0.69 MiB    | 0.69 MiB   |
| Laserdisc, `avhu`, 720×480            | 348,812 bytes | 4.67 MiB   | 1.68 MiB   |
| Raw, LZMA                             | 1 MiB        | 5.60 MiB    | 2.60 MiB   |
| Raw, zstd                             | 1 MiB        | 5.54 MiB    | 2.54 MiB   |

And a full Audit of 48 Disks, each a CHD of 1 MiB hunks stored as they are, the costliest a hunk can be to hand over,
with 48 readers: the engine's `disk_memory` test, which fails above 4 MiB a reader. With 48 hash workers the peak
varies from run to run with how many Disks the threads have open at once, hence a range.

| Readers and hash workers        | Before #524 | After #524 |
|---------------------------------|------------:|-----------:|
| 48 and 48, the unthrottled Pace | 281 MiB     | 64–76 MiB  |
| 48 and 2                        | 212 MiB     | 6.7 MiB    |

So a reader holds at most about 4 MiB for a Disk of hunks of up to 1 MiB, the largest chdman makes: a few hundred KiB
for a hard disk or a CD, under 2 MiB for a laserdisc. With the readers Ceiling at 48, every Disk read together holds
under 192 MiB, and a reader waiting for a hash worker holds nothing. A CHD of hunks larger than 1 MiB, which chdman
doesn't make, is refused as unreadable and none of it is read, since a read holds about three of its hunks. The same
holds for a placed CHD whose tracks an Audit reads.

### One Disk on several hash workers, after #517

A Disk's read is one reader and one hash worker, so a laserdisc or a dense hard disk is bound by how fast one hash
worker expands its compressed hunks: on the Host, about 40 to 45 MB a second, 17 minutes for the largest. Since #517 a
Disk of at least 512 MiB, by its logical size, has each batch most of whose hunks are compressed expanded by a helper,
on a hash worker permit nobody is using: one is lent only when it is free and nobody waits for one, never waited for,
and given back once its batch is hashed, so a lower Pace, or a hash worker that wants one, has it back within the 8
batches a Disk holds ahead, and none is lent meanwhile.
Its hash worker hashes every batch in turn, whoever expanded it, so the hashes are those of a read on one worker. A
sparse hard disk, mostly zero hunks and hunks that refer back, has few such batches, and stays on its hash worker. No
setting chooses this; a Calibration measures what it did before.

A lent permit holds one batch, its stored bytes and then its expanded hunks, at most 1 MiB and one hunk, and its
helper's codecs while it expands: about 1 MiB for a hard disk, a CD or a laserdisc, and at most about 3 MiB for hunks
of 1 MiB. A Disk holds at most 8 batches ahead of its hash worker, each on a permit lent to it, or its hash worker's own
when none is free. So each hash worker at work on a Disk, its own or lent, holds at most about 4 MiB, and with the hash
workers Ceiling at 48, every Disk read together still holds under 192 MiB.

Measured with the engine's `disk_memory` test, a counting allocator and a full Audit of large Disks, each 512 MiB of
1 MiB hunks of which 48 are compressed and the rest refer back, which fails above 4 MiB for each hash worker at work:

| Disks, readers and hash workers | Hash workers at work at most | Held     |
|---------------------------------|-----------------------------:|---------:|
| 2, 2 and 16                     | 9                            | 9.5 MiB  |
| 4, 4 and 3                      | 3                            | 4.4 MiB  |

### Arcade sets, after #490

Planning a Build now reads the Audit's Entries once and keeps a short record of those that hold a ROM of the selected
Games, in place of every Entry and every read of the Audit. A parsed DAT keeps each repeated string once, with smaller
indexes. An uploaded DAT streams to a scratch file. Approving a plan and starting its Build recompute it, so they gain the
same.

Measured off the Host: a release build on macOS, peak RSS, each step in its own process, with a local copy of the 0.289
ListXML (319,966,163 bytes). The plans were made against a generated Audit of a complete non-merged set: 384,825
Entries in 44,166 ZIPs, with the ROMs the ListXML says each ZIP holds. The other Audits are of the set named in the
row.

| Job or request                                        | Before    | After #490 |
|-------------------------------------------------------|----------:|-----------:|
| Plan a Build of 754 Games                             | 1,106 MiB | 208 MiB    |
| Approve it, which plans it again                      | 1,099 MiB | 232 MiB    |
| Plan a Build of 3,154 Games                           | 1,184 MiB | 254 MiB    |
| Approve it                                            | 1,238 MiB | 335 MiB    |
| `select`, MAME                                        | 325 MiB   | 198 MiB    |
| `select`, MAME, with the curated list                 | 325 MiB   | 203 MiB    |
| `select`, FinalBurn Neo                               | 65 MiB    | 36 MiB     |
| `dat import` of the ListXML                           | 271 MiB   | 146 MiB    |
| Quick Audit of 31 fake ZIPs                           | 313 MiB   | 239 MiB    |
| Full Audit of 31 fake ZIPs                            | 313 MiB   | 194 MiB    |
| Full Audit of 44,166 files that can't be read as ZIPs | 348 MiB   | 246 MiB    |

Every plan and Selection measured came out identical before and after.

- **Why planning doesn't follow the Selection alone.** The ROMs of 754 Games are in 100,127 of the 384,825 Entries,
  since a non-merged set repeats a BIOS's or a device's ROM in every ZIP that uses it. Any of those ZIPs may be the
  source of one, so planning has to know of each: it keeps about 300 bytes for each such ZIP,
  where it kept over 1 KB for every Entry.
- **The parsed DAT** of this ListXML takes 91 MiB of heap where it took 222 MiB, and peaks at 117 MiB while it is
  parsed where it peaked at 223 MiB.
- **The sort for an Audit's `content_sha256`** costs 12 MiB and 0.1 s over 384,825 Entries, so it stays in memory.
- **Clone lists and the curated list:** an arcade Selection reads no clone lists, and its curated list costs about
  5 MiB.

The `plan_memory`, `dat_memory` and `upload_memory` tests pin these.

#### On the Host

#490 was to bring each Job under about 400 MiB of anonymous memory: a target, not a gate. Measured on the Host on
0.22.0, step by step, against the MAME Source Set and the 0.289 ListXML: see "Arcade sets on the Host, 0.22.0" below.

### Arcade sets on the Host, 0.22.0

Measured at the M10 acceptance (#532) on 0.22.0, against the same MAME 0.289 non-merged Source Set, under the limit
each row names, on a Host with no swap device. The Operator ran the Audits, the Selections, the plans and the first
Builds from the workbench, and the last steps were run through the API. A workbench tab stayed open on Activity and
Prometheus kept scraping throughout. Beside the Service, a read-only sampler read its cgroup every 3 s and a fetch of
`/metrics` ran every 15 s. Every Job ran with 48 payload readers and 48 hash workers allowed, on 48 CPUs, by the
Service's own records. Where a cell has two figures, the first is the workbench's, the Job's own record, and the
second the sampler's for memory held or the Host's counter for memory in all. Planning is a request, not a Job, so it
has the sampler's figures alone.

| Step | Limit | Time | Highest anonymous (workbench / sampled) | In all (workbench / Host's counter) | Threads, most | `/metrics` fetches (failed, slowest) |
|---|---|---|---|---|---|---|
| Full Audit, unthrottled | 2G | 40 min 27 s | 482 / 446 MiB | 498 / 517 MiB | 165 | 161 (0, 0.15 s) |
| Full Audit, default Pace | 1G | 47 min 16 s | 466 / 442 MiB | 478 / 515 MiB | 114 | 189 (0, 0.05 s) |
| Full Audit, unthrottled | 1G | 40 min 23 s | 475 / 463 MiB | 515 / 508 MiB sampled | 163 | 161 (0, 0.16 s) |
| Selection, Default with the curated list | 1G | 10 s | 187 MiB | 234 MiB | | |
| Selection, curated list dropped | 1G | 8 s | 220 MiB | 271 MiB | | |
| Plan a Build of the Selection | 1G | about 16 s | sampled over both plans: 357 MiB | 408 MiB | 63 | 45 over the window (0, 0.05 s) |
| Plan a Build of the full set | 1G | about 22 s | as above | as above | | |
| Build, nothing to do (the library already built) | 1G | 15 s | 309 MiB | 360 MiB | | |
| Build removing every built file: 748 returned, 14 kept | 1G | 3 min 16 s, 12 GiB read | 259 / 249 MiB | 310 / 301 MiB | 62 | 38 (0, 0.02 s) |
| Plan the Build again, into a new registration | 1G | 11 s | 269 MiB sampled | 306 MiB sampled | 53 | |
| Build under Single Copy: 748 placed by rename, 8 CHDs copied, 6 Games repacked | 1G | 22 min 6 s, 58.5 GiB read, 12.3 GiB written | 269 / 258 MiB | 287 / 276 MiB | 55 | 89 (0, 0.03 s) |

- **No OOM kill and no restart.** The Service's cgroup counted 0 `oom`, 0 `oom_kill` and 0 `max` events under each
  limit. #524's two kills under 1G did not recur: both Audits at 1G peaked at about half the limit.
- **Memory is given back within seconds.** The Service's own memory fell from 359 MiB to under 60 MiB within 4 s of the
  first Audit ending, within 3 s of the second, and from 365 MiB to 58 MiB within 5 s of the third. At rest it holds 26
  to 51 MiB on 54 threads.
- **All three Audits** found 44,093 Complete, 0 Incomplete and 0 Missing.
- **The Build's 22 minutes** were mostly one 10.8 GiB laserdisc CHD, read back after its copy on one thread: about 18
  minutes at one core. The Service stayed responsive throughout.
- **No Job read after its progress showed 100%,** as the Operator saw in the workbench, and RomM's arcade collection was
  back to 762 after the rebuild's scan.
- **The Build that removed every built file** unregistered the folder, as the code intends and the text doesn't say
  (#568), so the next plan went into a new registration.

Against 0.19.0 (see "Arcade sets on the Host, 0.19.0"), where the same step was run. 0.19.0's highest anonymous memory
is a sampler's, so it compares with the second figure here; its limit was raised to 8G to take them.

| Step                                                         | 0.19.0                                   | 0.22.0                               |
|--------------------------------------------------------------|------------------------------------------|--------------------------------------|
| Full Audit, default Pace                                     | 57 min 15 s, 605 MiB                     | 47 min 16 s, 466 / 442 MiB, under 1G |
| Planning a Build                                             | 4 min 22 s to 11 min 44 s, 1,126 to 1,144 MiB | about 16 to 22 s, 357 MiB sampled |
| Build of the curated list's 754 Games under Single Copy: 748 placed, 8 Disks copied, 6 repacked | 23 min 0 s, 1,099 MiB | 22 min 6 s, 269 / 258 MiB, under 1G |

0.19.0 planned Builds of 754 and of 3,154 Games; 0.22.0 planned one of a Selection and one of the full set, so the
planning rows compare the step, not the same plan.

#490's target, each Job under about 400 MiB of anonymous memory, step by step. It was a target, not a gate:

| Step                                                   | Highest anonymous                         | Under 400 MiB |
|--------------------------------------------------------|-------------------------------------------|---------------|
| Full Audit, the three runs                             | 466 to 482 MiB workbench, 442 to 463 sampled | No         |
| Selection, the two runs                                | 187 and 220 MiB                           | Yes           |
| Selection Profile preview                              | not measured                              |               |
| Plan a Build, of the Selection and of the full set     | 357 MiB sampled                           | Yes           |
| Plan the Build again                                   | 269 MiB sampled                           | Yes           |
| Build, the three runs                                  | 309, 259 and 269 MiB workbench            | Yes           |

So every step meets it but the full Audit, which is above it.

#### Not measured

- **Making a CHD in process.** A MAME Build makes no CHDs, and the Operator left making them out of this
  milestone. What making a CHD holds, and the 199 MiB of a large one, are measured off the Host (see "Making a CHD").
- **The 7z terms.** Neither the archive gate's term nor the Service's own reading for a Job reading a large solid 7z
  was measured on the Host (see "What one 7z holds").
- **A Selection Profile preview.**
- **Anything running beside an Audit,** or any two Jobs at once: every step ran alone.
- **Approving a plan** apart from its Build, and whether planning the full set read no Source Set file.

## 7z: the archive gate

Decoding a 7z (ADR 0018) needs its dictionary in memory: LZMA and LZMA2 grow their window to the dictionary as the
block decodes, and zstd allocates its window. Beside it a 7z holds at most 24 MiB, as measured below: its header's
entries and names, its decoder's tables and its buffers. Members stream through the hasher, the writer or scratch on
disk, and nothing decoded is kept.

- The dictionary each block declares is read from the header before anything is decoded. An archive that needs more
  than `[ingest] max_dictionary_mib` (128 MiB by default) is refused without allocating it. The test
  `crates/engine/tests/sevenz_memory.rs` shows that the peak allocation for a refused 1.5 GiB dictionary stays under
  1 MiB and does not grow with the dictionary. A block of several coders, such as the serial LZMA coders 7-Zip
  writes with `-m0=LZMA -m1=LZMA`, is held to the sum of their dictionaries, as it was before #529, and since #529
  also to the sum of their dictionaries and their literal tables past one coder's widest, 6 MiB: what one decode at
  the limit holds. A block over that is refused as one over the dictionary limit is, with what it needs of each, each
  figure to a tenth of a MiB, rounded up, and their sum as the total.
- The header is bounded before the 7z crate parses it. A raw or decoded header over 8 MiB is refused unread, and Stage
  Select walks the header itself to read its counts of files, blocks, packed streams and substreams; any over 4096 is
  refused before the crate allocates an entry for each. The walk reads the files' properties as the crate does, by their
  contents, and refuses an archive naming an entry over 4096 bytes in UTF-8 (#529). The bound is on a member's whole
  path within the archive, its folders and its name, not on one component. It is Linux's `PATH_MAX`, which counts a
  path's terminating NUL, so that no path is so long. Such a name could be written nowhere, even before it is joined
  under a folder, and match no ROM, and the crate would hold it twice as it parsed it. Names whose declared size runs
  past the header's end are checked as far as it, as the crate reads them. A compressed header is decoded under the
  same dictionary check, into a buffer of the size it declares, allocated once: a decode that runs past that size is
  refused at the byte past it, so the buffer never grows. `sevenz_memory.rs` shows that a header listing millions of
  entries and one too large for a game's archive are both refused at a small, fixed peak.
- zstd's window is checked on every frame, not only the first: the packed stream is followed frame by frame as it
  is read, and a frame whose header declares a window that, with the dictionaries of the block's other coders, is
  over the limit (or alone over 128 MiB) stops the decode before libzstd sees that header. The refusal is shown in
  `crates/engine/tests/it/sevenz.rs`, and what libzstd holds for a window at the limit below.
- One global gate in the Store lets at most `[ingest] archive_workers` (2 by default, before the Pace's share) archives
  be read at once, across every ingest scan and Change Plan. The permit is taken before the header is read and held
  to the last member, so header decoding counts against it too. Each permit is one archive on one thread: everything
  below is per permit, and nothing a 7z holds is shared between permits or grows with their number.
- The gate bounded chdman too, from #501 until #520 (ADR 0018's amendment of 2026-12-07). Since #515 a Disk's CHD is
  read in process, since #516 so are a disc's tracks, and since #520 a Build makes a disc's CHD in process too
  (ADR 0013): nothing runs chdman, and nothing but a 7z takes a permit of the gate.
- A repack decodes each solid block once, and so does a Repair filling a Game loose from a 7z (#531), which decodes
  the whole archive once. Members needed later are staged in the Store's `tmp/7z-<id>` and bounded by their declared
  sizes while they stream, so this uses disk, not memory, however large the block. A staged member is held in memory
  by its index alone, and its path in scratch is built when it is used, so what a read holds doesn't grow with the
  length of the scratch directory's path. Interrupted-move recovery at startup removes any staging a kill left behind.

### What one 7z holds

Measured for #529 on synthetic archives built at test time, each declaring the default 128 MiB dictionary and holding
129 MiB of zeros, so that the window fills whole. Three methods:

- **Counting allocator**: the tests of `crates/engine/tests/sevenz_memory.rs`, which fail above the bounds they
  state, run on macOS. They count Rust's allocations alone. They count a reallocation as the block growing where it
  lies, as the Service's allocator grows a large one (see below).
- **libzstd's own count**: libzstd allocates through C malloc, which the counting allocator can't see, so the test
  decodes the same frame with libzstd's streaming decoder, as the 7z crate's decoder does, and reads
  `ZSTD_sizeof_DStream`: its context, window and buffers.
- **Peak resident memory** of a fresh process doing one decode, which sees both: `ru_maxrss` on macOS, and `VmHWM` in
  a `rust:1.99.1-alpine` container (musl, statically linked, the toolchain the image builds the Service with) on
  Linux aarch64. A one-off check, not a test.

The counting allocator misses two things C allocates. A repack's TorrentZip deflates through zlib (ADR 0007), whose
workspace at level 9 is about 256 KiB by zlib's own formula, so the repack figures below leave it out. And the zstd
figures for a header below are estimates that leave out libzstd's context and buffers, 0.47 MiB for a payload frame.

| Archive, decoded whole into scratch                          | Beside the dictionary, counted | macOS, peak rise | musl, peak rise |
|--------------------------------------------------------------|-------------------------------:|-----------------:|----------------:|
| LZMA, lc 3 lp 0                                              |                       0.09 MiB |       130.78 MiB |      128.41 MiB |
| LZMA, lc 8 lp 4, the widest literal tables                   |                       6.08 MiB |                  |                 |
| LZMA2                                                        |                       0.09 MiB |       130.67 MiB |      128.34 MiB |
| zstd, a 128 MiB window and no content size                   |   0.13 MiB + libzstd 0.47 MiB |       129.11 MiB |      128.84 MiB |

So one decode holds its dictionary and well under a MiB, but for LZMA's literal tables: 1.5 KiB × 2^(lc + lp), 6 MiB
at lc 8 lp 4, the most an LZMA stream may declare (LZMA2 holds lc + lp to 4). lzma-rust2 clones those tables for a
speculative decode only in its push decoder, which the 7z crate doesn't use. A block of serial LZMA coders holds each
one's tables, which the limit counts past the first 6 MiB: two coders of lc 8 lp 4 and 5 MiB each, at a limit of
16 MiB, which their dictionaries and tables make, held 22.14 MiB with both windows filled, the limit + 6.14 MiB (the
test fails at the limit + 7 MiB).

The rest grows with the header, never with a block's size or a member's: up to 4096 entries, and their names, which
the header stores as UTF-16 and the crate decodes to UTF-8, so 8 MiB of header can hold 12 MiB of names. The costliest
archive read, an encoded header of 8 MiB declaring a 128 MiB dictionary, listing 4096 members in one LZMA block of
lc 8 lp 4, each named with 1,020 characters of three UTF-8 bytes, staged in a scratch directory whose path is about
900 bytes long, holds beside its dictionary (counting allocator; the test fails at 21 MiB):

| Read          | Beside the dictionary |
|---------------|----------------------:|
| `unpack`      |             18.73 MiB |
| probe         |             19.63 MiB |
| repack        |             18.85 MiB |
| `write_loose` |             18.50 MiB |

Names are the most a header's bytes can cost: each UTF-16 byte of a name is up to 1.5 bytes decoded. A coder's
properties are copied byte for byte, and every other table, of sizes, checksums, coders and bit vectors, is parsed into
at most 4096 rows of a fixed size each, whatever the header's length: a few hundred KiB at most. Under the 4096-byte
bound on a name, the crate's buffer for the name it is decoding stays under 8 KiB, so names spread over 4096 entries, as
above, are the worst: 12 MiB of them.

Before #529, an ingest scan's probe and a Repair's `unpack` copied every member's name beside the parsed header's,
31.6 and 31.5 MiB beside the dictionary; each now takes the name from the header once the blocks are decoded.
`unpack` also held a full path in scratch for each staged member while the block decoded, each with room to spare:
4096 of them took it to 26.64 MiB beside the dictionary with the 900-byte scratch path above, 7.9 MiB more, and more
yet with a longer path. It now holds each member by its index. And a
header of one entry whose name was nearly all of its 8 MiB, of characters of three UTF-8 bytes, held 35.97 MiB as the
crate parsed it: the header and the crate's copy, the name as UTF-16 and the name as 12 MiB of UTF-8. It is now
refused, at a peak of the raw header alone (the test fails at 9 MiB).

Before any block is decoded, reading that header holds at most 28.3 MiB, plain or encoded by LZMA2 or by LZMA with lc 8
lp 4, each declaring the default dictionary (the same tests, which fail at 32 MiB): most of it as the crate parses the
decoded header, its copy and its entries and names beside it, once the raw header and the decoder are gone. The block's
dictionary isn't allocated yet, and an LZMA or LZMA2 header decoder's window grows only to the header's 8 MiB. A
zstd-encoded header's decoder allocates the window its frame declares, up to the limit, beside the raw and decoded
header, so at most the dictionary + 16 MiB by libzstd's count, and its context and buffers, though it writes no more
than the header's 8 MiB of the window. An encoded header whose decode runs past the size it declares, the largest
raw header and a stored LZMA2 stream that emits one byte past 8 MiB within an 8 MiB dictionary, held 32.07 MiB as
its decoded header doubled to hold the extra byte; it is now refused at that byte, at 24.07 MiB: the raw header, the
window and the declared size (the test fails at 32 MiB).

So one 7z holds at most `max_dictionary_mib` + 24 MiB, and 32 MiB under a `max_dictionary_mib` of 8, where reading
its header is the larger.

**The allocator.** lzma-rust2 grows its window by doubling it. musl's allocator, which the Service is statically
linked with, moves a large block's pages with `mremap` when it grows, so the old window is never held beside the new:
the musl column shows it. An allocator that copied a growing block would hold the old window beside the new for a
moment, half the dictionary more: counting each reallocation as a copy, LZMA and LZMA2 held 192.09 MiB at the default.
The rule assumes the Service's allocator; a build of the Service against another would need 1.5 × `max_dictionary_mib`
in the term.

These figures are measured off the Host, and none is from the Service's own recorded memory: #529 asked for that
measure too, and it is not taken here. The Service records its memory only on Linux, from its cgroup, so its own
reading, the memory it held for a Job reading a large solid 7z, belonged to the acceptance on the Host (#532). That
acceptance didn't measure it, so it is still not taken: see "Arcade sets on the Host, 0.22.0".

### What 7z adds

7z therefore adds at most `archive_workers` × (`max_dictionary_mib` + 24 MiB) to the peaks of the Jobs that read it,
counting a `max_dictionary_mib` under 8 as 8: the 7z term of the rule at the top of this file.

## Making a CHD

Since #520 a Build makes a disc's CHD in process with chd-rs's writer (ADR 0013), laid out as chdman 0.289 lays it
out, and chdman runs nowhere. The Build reads the disc's hunks on its own thread and compresses them on others,
writing them in order; it compresses on permits of the hash workers every Job shares, one waited for and as many more
as nobody is using, up to the pace's share of the Ceiling. So every CHD being made and every Job's hashing together
use at most the hash workers in force, never one thread a core unless that is the Ceiling. A Build makes one CHD at a
time, so at most as many CHDs are made at once as Builds run at once, and of the large ones at most `large_chds`.

What making one CHD holds, measured with a counting allocator, a release build on macOS, from synthetic discs (the
`making` tests of the chd crate's `memory` test binary, which fail above the bounds in the last column). CI runs those
tests as a debug build on Linux: they count the same allocations, which the optimizer doesn't change. Their bounds sit
about a fifth above what was measured, but for the DVD's, which is the rule's own: 1.5 MiB, 2.5 MiB a thread and 115
bytes a hunk, and 115 bytes for each hunk more from the smaller DVD to the larger.

| Disc                                             | Threads | Peak         | Test fails above                  |
|--------------------------------------------------|--------:|-------------:|-----------------------------------|
| CD: data and two songs, 3,141 frames, 394 hunks  | 1       | 3.74 MiB     | 5 MiB                             |
| The same CD                                      | 4       | 11.25 MiB    | 3 MiB more a thread               |
| GD-ROM: 3 tracks, padded to 45,000 frames        | 1       | 3.81 MiB     | 5 MiB                             |
| DVD, 16,384 hunks of 4 KiB (64 MiB)              | 1       | 2.78 MiB     | not a test                        |
| DVD, 57,345 hunks, its index growing at the end  | 1       | 6.87 MiB     | 4 MiB + 115 bytes a hunk          |
| DVD, 114,689 hunks, its index growing at the end | 1       | 13.06 MiB    | that, and 115 bytes more a hunk   |
| DVD, 262,144 hunks (1 GiB)                       | 1       | 25.5 MiB     | not a test                        |
| DVD, 917,505 hunks, its index growing at the end | 1       | 99.68 MiB    | not a test                        |
| DVD, 2,085,856 hunks, a dual-layer DVD's size    | 1       | 198.7 MiB    | not a test                        |
| DVD, 2,359,296 hunks, a 9 GiB image, the limit   | 1       | 198.68 MiB   | 199 MiB, only with `--ignored`    |

Each thread compresses with its own codecs and holds two hunks in flight: 2.5 MiB a thread for a CD or a GD-ROM, whose
codecs keep more state, and about 1 MiB for a DVD, measured once on four threads and not pinned by a test: the
rule counts every thread at the CD's 2.5 MiB. The rest grows with the disc: chd-rs's writer keeps its map in
memory until it writes it at the end, 12 bytes a hunk in a vector that doubles as it fills, and an index of every
distinct hunk it has stored so that a repeat is stored once. That index is a hash table of 29 bytes a slot, which
doubles once it is seven eighths full, and holds its old table beside the new one while it moves its entries over:
at that moment, the most it ever holds, the two tables and the map come to 113 bytes a distinct hunk (three tables'
29 bytes, and the map's 12, for each of 8/7 slots a hunk). The table above shows it: each DVD whose last hunk is the
first past a growth, at 57,345, 114,689 and 917,505 hunks, measures 0.7 MB + 113.1 bytes a hunk, and 917,505 hunks,
a 3.76 GB image, comes to 99.7 MiB. Between growths it holds less: the dual-layer DVD's index last grew at hunk
1,835,009, and the 2,085,856 hunks peak there. chd-rs's writer takes no hunk count to size the index by ahead, which
would avoid the growth.

So the rule counts 115 bytes for every hunk, distinct or not, an upper bound with the growth in it: about 5 MiB for
a full 80-minute CD (45,000 hunks) and 126 MiB for a single-layer DVD; a large CHD is counted by what was measured
instead (see "Large CHDs" below). A disc of repeated hunks holds less: the GD-ROM's padding is one hunk stored once.

So making a CHD costs at most 1.5 MiB + 2.5 MiB × its threads + 115 bytes × its hunks, and making CHDs costs at most
the hash workers in force × 2.5 MiB, plus 1.5 MiB + 115 bytes a hunk for each Build making one, as the rule above has
it.
Only that last term grows with the disc, and only a DVD makes it large: the map and the index are chd-rs's, and
shrinking them would take a change to its writer.

### Large CHDs

A CHD of more than 262,144 hunks, which only a DVD image over 1 GiB has, is a large one (`LARGE_CHD_HUNKS`). At that
size the hunk term, 115 bytes × 262,144 = 28.75 MiB (25.5 MiB measured above), is already more than the rest of what
making it holds on up to ten threads (1.5 MiB + 2.5 MiB a thread), and it grows with the disc. A full
80-minute CD is 45,000 hunks and a GD-ROM, padded to its high-density area, under 70,000, so neither is ever large,
nor is a DVD image of 1 GiB or less. The hunks are those of the layout the maker will write, worked out from the DAT's sizes
before the CHD is begun (`engine::chd::is_large`): a DVD image's in 4,096-byte hunks, a CD's frames in hunks of eight,
each track padded to four, with a GD-ROM's single-density area padded up to sector 45,000 and its pregaps moved as
the maker moves them. Counting only the input's tracks would miss that padding: a GD-ROM of 300, 228 and 2,096,624
sectors comes to 262,144 hunks by its files and 267,704 as made.

Since #565 no CHD is made of a DVD image over 9 GiB (`DVD_IMAGE_LIMIT`, in the API's settings), nor of any disc of
more hunks than such an image's 2,359,296 (`MOST_HUNKS`): the maker refuses one before it holds anything for it. A
plan keeps such an image TorrentZip, saying why, and every other disc of its release with it, as it keeps a disc whose
cue sheet the maker refuses; a CHD of one already in place and as built stays, and so does one no Build made, which a
cleanup adopts once it gives back the DAT's image, or a plan sets aside, if the Operator chooses, as it builds the image
TorrentZip: reading a CHD holds a few MiB however many its hunks (see the
chd crate's `memory` test, which verifies one of 3,000,000 hunks in under 2 MiB), so adopting one of any size, like
an Audit of it, needs no turn among the large CHDs. Making a CHD of a 9 GiB image holds
198.68 MiB, measured in the table above, on one thread: its index last grows at hunk 1,835,009, so a dual-layer DVD
peaks at the same, and nothing past it holds more. One large CHD therefore holds at most 199 MiB (`LARGE_CHD_MIB`),
measured at the limit; 115 bytes × its hunks would give 258.75 MiB there. The test that measures it makes the whole
image, eight minutes in a release build, so it runs only with `--ignored`, and fails unless the peak falls within the
stated MiB.

Across every Job, at most the `large_chds` Ceiling of large CHDs are made at once: 1 by default, at most 16, set
under Settings with the other Ceilings and shared out by the Pace like them (never less than 1). A Build takes its
turn before it waits for a hash worker, so a CHD waiting its turn holds no permit of the hash workers, and takes no
permit of the archive gate at all, so it can't deadlock against either; a cancel ends its wait, and a raised Ceiling
lets a waiting one in at once. The large CHDs together hold at most `large_chds` × 199 MiB, the term in the rule
above; each compresses on the shared hash workers, so more at once add no threads beyond them, but compete for them
with Audits and other Builds.
