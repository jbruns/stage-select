# chd-compact: throwaway prototype for #514

Not part of the Stage Select workspace, never merged. It answers one question: can a MAME CHD be
verified (the raw-data SHA-1 and the overall SHA-1 that `chdman verify` checks) in a few MiB of
memory whatever its hunk count, and how fast?

## Design

- **v5 compressed map**: never expanded. The map stays on disk and two windowed bit cursors
  (64 KiB each) walk it in step: one over the Huffman+RLE compression-type section, one over the
  per-hunk section (lengths, CRC16s, self/parent references). A first pass over the type section
  only finds where the per-hunk section starts. The map CRC16 is computed as the walk goes and
  checked at the end.
- **Self references**: an LRU of decompressed hunks (`CHD_CACHE`, default 16) holds every hunk the
  pass reads or resolves. On a miss, the target's entry is found by decoding forward from the
  nearest checkpoint: the cursor state (about 64 bytes), saved every `CHD_CP` hunks (default
  4096). 42 million hunks make about 10,000 checkpoints, 640 KiB.
- **v5 uncompressed map** (4 bytes a hunk) and **v3/v4 map** (16 bytes a hunk): read through a
  4,096-entry window. A v3/v4 self reference reads its target's entry directly from the file.
- **Codecs**: chd-rs 0.4.0 (`codec_api`, BSD-3-Clause), pure Rust, so the binary cross-builds
  static. Its Huffman tree reader (`huffman_api`) reads the map's tree, which is then tabulated as
  an 8-bit lookup. Nothing of chd-rs's `Map` or `Chd` is used.
- Each stored hunk's CRC is checked (CRC16 for v5, CRC32 for v3/v4 unless the entry says it has
  none), as chdman does.
- **`--threads N`** (within one CHD): the calling thread decodes the map and decides cache
  hits, misses and slots; N workers read and decompress stored hunks; one hasher thread hashes
  hunks in order and keeps the cache slots. At most 4N+4 hunk buffers are in flight.
  `--jobs N` instead verifies N CHDs at once, each on its own thread(s).
- Not covered: parents (reported `skipped: has a parent`), CHD v1/v2 (`skipped`).

## Run

```sh
cargo build --release                       # macOS
CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
  cargo build --release --target x86_64-unknown-linux-musl   # static Linux binary

chd-compact verify [--jobs N] [--threads N] [--list FILE | PATH...]
chd-compact stats PATH...
```

`verify` opens each CHD read-only and prints one tab-separated line per CHD: path, version, hunk
count, hunk bytes, codecs, result (`ok`, `mismatch raw`, `mismatch overall`, `skipped: …`,
`error: …`), stored and computed raw SHA-1, seconds, logical MB/s, the process's peak resident
memory so far (`VmHWM`, Linux only; 0 elsewhere), threads, self-reference cache misses,
checkpoints, and seconds spent in map decode, file reads, decompression, CRC, SHA-1 and copying
(read/decomp/crc are only timed with one thread).
Then a `TOTAL` line.

`stats` walks only the map: entries by type and codec, distinct self-reference targets, how far
back self references reach (log2 histogram), and simulated LRU misses for 1 to 256 cached hunks.

## Evidence

`compare.sh WORKDIR [GIB]` (macOS) makes synthetic CHDs with real chdman, a hand-written CHD v4
(chdman no longer writes v4), and verifies each with `chdman verify`, `rchdman verify` (chd-rs)
and `chd-compact verify`, comparing SHA-1s with the header and with the raw image.
`BIG_GIB=160` adds a 160 GiB disk. Never commit what it generates.
