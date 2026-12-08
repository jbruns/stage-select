#!/usr/bin/env python3
"""Generate synthetic inputs for the #514 prototype comparison (never commit the outputs).

  gen.py hd   OUT.img GIB      sparse hard-disk image with scattered random and repeated blocks
  gen.py cd   OUTDIR [SCALE]   cue/bin with a data track and an audio track
  gen.py v4   IN.img OUT.chd   hand-written CHD v4 (zlib) from a raw image: compressed,
                               uncompressed, mini and self hunks, CRC32s, GDDD metadata
"""
import hashlib
import math
import os
import random
import struct
import sys
import zlib

HUNK = 4096


def hd(out, gib):
    size = gib << 30
    hunks = size // HUNK
    rnd = random.Random(514)
    with open(out, "wb") as f:
        f.truncate(size)
        # Hunk 0 stays zero, so every later zero hunk refers back to it (far references).
        # 8 distinct non-zero patterns, each written at 3000 scattered hunks: self references
        # to a few targets, near and far.
        patterns = [bytes([i + 1]) * 64 + rnd.randbytes(HUNK - 64) for i in range(8)]
        for p in patterns:
            for _ in range(3000):
                f.seek(rnd.randrange(1, hunks) * HUNK)
                f.write(p)
        # 16 hunks that repeat an 8-byte pattern (v3/v4 "mini" hunks), 200 places each.
        for _ in range(16):
            p = rnd.randbytes(8) * (HUNK // 8)
            for _ in range(200):
                f.seek(rnd.randrange(1, hunks) * HUNK)
                f.write(p)
        # 30000 unique random-ish blocks (half incompressible, half compressible text).
        for i in range(30000):
            f.seek(rnd.randrange(1, hunks) * HUNK)
            if i % 2:
                f.write(rnd.randbytes(HUNK))
            else:
                words = [rnd.choice(["alpha", "beta", "gamma", "delta", "hunk", "map"]) for _ in range(800)]
                f.write((" ".join(words).encode() * 2)[:HUNK])
        # A 64 MiB stretch of compressible data, then the same 1024 distinct blocks twice
        # (sequential self references).
        f.seek((hunks // 3) * HUNK)
        for _ in range(64 * 256):
            f.write(bytes(rnd.randrange(0, 16) for _ in range(256)) * 16)
        seq = [rnd.randbytes(HUNK // 2) * 2 for _ in range(1024)]
        for rep in range(3):
            f.seek((hunks // 2 + rep * 5000) * HUNK)
            for b in seq:
                f.write(b)
        # Audio-like samples so the FLAC codec has something to win.
        f.seek((2 * hunks // 3) * HUNK)
        for n in range(16 * 256):
            f.write(b"".join(struct.pack("<hh", int(8000 * math.sin((n * 1024 + k) / 37.0)),
                                         int(8000 * math.sin((n * 1024 + k) / 53.0))) for k in range(1024)))


def cd(outdir, scale=1):
    os.makedirs(outdir, exist_ok=True)
    rnd = random.Random(1514)
    data_frames, audio_frames = 9000 * scale, 12000 * scale
    with open(os.path.join(outdir, "cd.bin"), "wb") as f:
        for i in range(data_frames):
            if i % 7 == 0:
                body = rnd.randbytes(2352)
            elif i % 7 in (1, 2):
                body = bytes(2352)
            elif i % 7 == 3:
                body = (b"stage select %d " % (i // 100)) * 200
            else:
                body = bytes([i % 7]) * 2352
            f.write(body[:2352])
        for i in range(audio_frames):
            if 4000 <= i % 12000 < 5000:
                f.write(bytes(2352))  # silence
                continue
            f.write(b"".join(struct.pack("<hh", int(9000 * math.sin((i * 588 + k) / 23.0)),
                                         int(7000 * math.sin((i * 588 + k) / 31.0)) + rnd.randrange(-50, 50))
                             for k in range(588)))
    m, s, fr = data_frames // (75 * 60), (data_frames // 75) % 60, data_frames % 75
    with open(os.path.join(outdir, "cd.cue"), "w") as f:
        f.write('FILE "cd.bin" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n'
                f'  TRACK 02 AUDIO\n    INDEX 01 {m:02d}:{s:02d}:{fr:02d}\n')


def v4(inp, out):
    data = open(inp, "rb").read()
    logical = len(data)
    hunks = (logical + HUNK - 1) // HUNK
    data += bytes(hunks * HUNK - logical)
    meta = b"CYLS:%d,HEADS:16,SECS:63,BPS:512\0" % (logical // (16 * 63 * 512))
    header_len, map_len = 108, hunks * 16 + 16
    meta_off = header_len + map_len
    data_off = meta_off + 16 + len(meta)
    seen = {}
    entries, blob = [], bytearray()
    for h in range(hunks):
        d = data[h * HUNK:(h + 1) * HUNK]
        crc = zlib.crc32(d)
        if d in seen:
            entries.append(struct.pack(">QIHBB", seen[d], crc, 0, 0, 4))  # self
            continue
        seen[d] = h
        if d[:8] * (HUNK // 8) == d:
            entries.append(struct.pack(">QIHBB", struct.unpack(">Q", d[:8])[0], crc, 0, 0, 3))  # mini
            continue
        c = zlib.compressobj(9, zlib.DEFLATED, -15)
        z = c.compress(d) + c.flush()
        off = data_off + len(blob)
        if len(z) < HUNK:
            blob += z
            entries.append(struct.pack(">QIHBB", off, crc, len(z) & 0xffff, len(z) >> 16, 1))
        else:
            blob += d
            entries.append(struct.pack(">QIHBB", off, crc, HUNK & 0xffff, HUNK >> 16, 2))
    raw_sha1 = hashlib.sha1(data[:logical]).digest()
    overall = hashlib.sha1(raw_sha1 + b"GDDD" + hashlib.sha1(meta).digest()).digest()
    hdr = b"MComprHD" + struct.pack(">IIIIIQQI", header_len, 4, 0, 1, hunks, logical, meta_off, HUNK)
    hdr += overall + bytes(20) + raw_sha1
    assert len(hdr) == header_len
    with open(out, "wb") as f:
        f.write(hdr)
        f.write(b"".join(entries))
        f.write(b"EndOfListCookie\0")
        f.write(b"GDDD" + struct.pack(">IQ", (1 << 24) | len(meta), 0) + meta)
        f.write(blob)


if __name__ == "__main__":
    cmd = sys.argv[1]
    if cmd == "hd":
        hd(sys.argv[2], int(sys.argv[3]))
    elif cmd == "cd":
        cd(sys.argv[2], int(sys.argv[3]) if len(sys.argv) > 3 else 1)
    elif cmd == "v4":
        v4(sys.argv[2], sys.argv[3])
