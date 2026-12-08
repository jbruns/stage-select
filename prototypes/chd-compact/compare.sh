#!/usr/bin/env bash
# Prototype for #514: make synthetic CHDs with real chdman, then verify each with
# `chdman verify`, chd-rs's `rchdman verify` and `chd-compact verify`, and compare.
# macOS only (uses mkfile-style sparse files via Python and /usr/bin/time -l).
#
#   compare.sh WORKDIR [GIB]      GIB: size of the sparse hard disk (default 16)
#
# Env: CHDMAN (default chdman), RCHDMAN (default rchdman on PATH, optional),
#      CHD_COMPACT (default the release binary in the shared cargo target dir).
# The generated images and CHDs stay in WORKDIR; never commit them.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=${1:?usage: compare.sh WORKDIR [GIB]}
gib=${2:-16}
chdman=${CHDMAN:-chdman}
rchdman=${RCHDMAN:-$(command -v rchdman || true)}
compact=${CHD_COMPACT:-$HOME/.cache/cargo-target/release/chd-compact}
mkdir -p "$work"
cd "$work"

quiet() { "$@" 2>&1 | tr '\r' '\n' | grep -v -E 'complete\.\.\.' || true; }

# --- inputs ---------------------------------------------------------------------------------
[ -f hd.img ] || python3 -I "$here/gen.py" hd hd.img "$gib"
[ -f hd.chd ] || quiet "$chdman" createhd -i hd.img -o hd.chd -f >/dev/null
[ -f small.img ] || python3 -I "$here/gen.py" hd small.img 1
[ -f hd-none.chd ] || quiet "$chdman" createhd -i small.img -o hd-none.chd -c none -f >/dev/null
[ -f hd-small.chd ] || quiet "$chdman" createhd -i small.img -o hd-small.chd -f >/dev/null
[ -d cd ] || python3 -I "$here/gen.py" cd cd
[ -f cd.chd ] || quiet "$chdman" createcd -i cd/cd.cue -o cd.chd -f >/dev/null
[ -f v4.chd ] || python3 -I "$here/gen.py" v4 small.img v4.chd

# Ground truth for disks: the SHA-1 of the raw image itself.
[ -f hd.img.sha1 ] || shasum -a 1 hd.img | cut -d' ' -f1 >hd.img.sha1
[ -f small.img.sha1 ] || shasum -a 1 small.img | cut -d' ' -f1 >small.img.sha1
truth_of() { case $1 in hd.chd) cat hd.img.sha1 ;; cd.chd) echo - ;; *) cat small.img.sha1 ;; esac; }

timed() { # timed LOG CMD... -> prints "secs peak_mib"
  local log=$1; shift
  /usr/bin/time -l "$@" >"$log" 2>&1 || true
  awk '/ real /{s=$1} /maximum resident set size/{m=$1/1048576} END{printf "%.2f %.1f\n", s, m}' "$log"
}

printf '%-13s %-8s %-28s %-26s %-26s %-44s\n' chd "info" "chdman verify (s, MiB)" "rchdman verify (s, MiB)" "chd-compact (s, MiB)" "SHA-1s"
for c in hd.chd hd-none.chd hd-small.chd cd.chd v4.chd; do
  info_sha=$("$chdman" info -i "$c" | awk -F': *' '/^Data SHA1/{print $2}')
  ver=$("$chdman" info -i "$c" | awk -F': *' '/^File Version/{print "v"$2}')
  read -r cs cm < <(timed "$c.chdman.log" "$chdman" verify -i "$c")
  if grep -q "Overall SHA1 verification successful" "$c.chdman.log"; then cres=ok
  elif grep -q "Raw SHA1 verification successful" "$c.chdman.log"; then cres=raw-ok
  else cres=$(grep -m1 -i -E "error|cannot|no verification" "$c.chdman.log" | cut -c1-30 | tr ' ' '_'); fi
  rres=n/a rs=- rm=-
  if [ -n "$rchdman" ]; then
    read -r rs rm < <(timed "$c.rchdman.log" "$rchdman" verify -i "$c")
    if grep -qi "overall sha1 verification successful" "$c.rchdman.log"; then rres=ok
    elif grep -qi "raw sha1 verification successful" "$c.rchdman.log"; then rres=raw-ok
    else rres=$(tail -1 "$c.rchdman.log" | cut -c1-30 | tr ' ' '_'); fi
  fi
  read -r ks km < <(timed "$c.compact.log" "$compact" verify "$c")
  line=$(awk -F'\t' -v c="$c" '$1==c' "$c.compact.log")
  kres=$(echo "$line" | cut -f6)
  kraw=$(echo "$line" | cut -f8 | sed 's/computed=//')
  if [ -z "$info_sha" ]; then agree="header:none"
  elif [ "$kraw" = "$info_sha" ]; then agree="header:SAME"
  else agree="header:DIFFERENT"; fi
  truth=$(truth_of "$c")
  if [ "$truth" = - ]; then :
  elif [ "$truth" = "$kraw" ]; then agree="$agree image:SAME"
  else agree="$agree image:DIFFERENT"; fi
  printf '%-13s %-8s %-28s %-26s %-26s %s\n' "$c" "$ver" "$cres $cs $cm" "$rres $rs $rm" "$kres $ks $km" \
    "$agree ${kraw:0:12}"
done
echo
echo "stats:"
"$compact" stats hd.chd hd-small.chd hd-none.chd cd.chd v4.chd | grep -v peak_rss

# Optional: a disk of BIG_GIB GiB (160 gives ~42 million 4 KiB hunks, the size of the largest
# real CHDs). chdman verify is skipped here (it takes many minutes); the reference is the raw
# image's SHA-1 and the header's.
if [ -n "${BIG_GIB:-}" ]; then
  [ -f big.img ] || python3 -I "$here/gen.py" hd big.img "$BIG_GIB"
  [ -f big.chd ] || quiet "$chdman" createhd -i big.img -o big.chd -f >/dev/null
  [ -f big.img.sha1 ] || shasum -a 1 big.img | cut -d' ' -f1 >big.img.sha1
  echo
  echo "big.chd ($BIG_GIB GiB): image $(cat big.img.sha1), header $("$chdman" info -i big.chd | awk -F': *' '/^Data SHA1/{print $2}')"
  if [ -n "$rchdman" ]; then
    read -r rs rm < <(timed big.chd.rchdman.log "$rchdman" verify -i big.chd)
    echo "  rchdman:     $rs s, $rm MiB: $(grep -i -c 'verification successful' big.chd.rchdman.log)/2 successful"
  fi
  read -r ks km < <(timed big.chd.compact.log "$compact" verify big.chd)
  echo "  chd-compact: $ks s, $km MiB: $(head -1 big.chd.compact.log | cut -f6,8)"
  read -r ks km < <(timed big.chd.compact4.log "$compact" verify --jobs 4 big.chd big.chd big.chd big.chd)
  echo "  chd-compact --jobs 4 (same CHD 4 times): $ks s, $km MiB: $(grep TOTAL big.chd.compact4.log)"
  "$compact" stats big.chd | grep -v peak_rss
fi
