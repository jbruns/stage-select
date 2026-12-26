#!/bin/bash
# PROTOTYPE for #519. Runs inside the runner container (see run.sh): makes one synthetic disc, builds a CHD from it
# with real chdman and with chd-writer, and checks ours against chdman's. Prints one tab-separated result line.
#
#   compare.sh CASE [SCALE] [THREADS]
set -u
CASE=$1; SCALE=${2:-1}; TH=${3:-1}
W=/work/$CASE-$TH
rm -rf "$W"; mkdir -p "$W/in"
chd-writer gen "$CASE" "$W/in" "$SCALE" || exit 1
if [[ $CASE == dvd* ]]; then kind=createdvd; in=$W/in/disc.iso; else kind=createcd; in=$W/in/disc.cue; fi

measure() { # NAME CMD...: wall seconds, CPU seconds and peak RSS (KiB) into NAME.time
  local name=$1; shift
  /usr/bin/time -f '%e %U %S %M' -o "$W/$name.time" "$@" >"$W/$name.log" 2>&1 || { echo "$name failed:"; cat "$W/$name.log"; }
}
sync; echo 3 >/proc/sys/vm/drop_caches 2>/dev/null
measure chdman chdman "$kind" -i "$in" -o "$W/chdman.chd" -np "$TH"
sync; echo 3 >/proc/sys/vm/drop_caches 2>/dev/null
measure ours chd-writer "$kind" -i "$in" -o "$W/ours.chd" --threads "$TH"

field() { grep -m1 "^$2:" "$W/$1.info" | sed 's/^[^:]*: *//'; }
for x in chdman ours; do chdman info -v -i "$W/$x.chd" >"$W/$x.info" 2>&1; done
sha_c=$(field chdman SHA1); sha_o=$(field ours SHA1)
raw_c=$(field chdman "Data SHA1"); raw_o=$(field ours "Data SHA1")
[[ -n $sha_o && $sha_c == "$sha_o" ]] && sha=equal || sha=DIFFERENT
[[ -n $raw_o && $raw_c == "$raw_o" ]] && raw=equal || raw=DIFFERENT
diff <(sed -n '/^Metadata/,/^$/p' "$W/chdman.info") <(sed -n '/^Metadata/,/^$/p' "$W/ours.info") >"$W/meta.diff" \
  && meta=equal || meta=DIFFERENT

chdman verify -i "$W/ours.chd" >"$W/verify.log" 2>&1 && grep -q 'Overall SHA1 verification successful' "$W/verify.log" \
  && verify=pass || verify=FAIL

# Extract with real chdman and compare with the inputs, track by track (one file a track, or the single bin).
extract() { # CHD → "pass" or "FAIL ..."
  local chd=$1 ex=$W/ex-$(basename "$1" .chd)
  rm -rf "$ex"; mkdir -p "$ex"
  if [[ $kind == createdvd ]]; then
    chdman extractdvd -i "$chd" -o "$ex/disc.iso" >"$ex.log" 2>&1 || { echo "FAIL extract"; return; }
    cmp -s "$ex/disc.iso" "$in" && echo pass || echo "FAIL iso differs"
  elif [[ -f $W/in/disc.bin ]]; then
    chdman extractcd -i "$chd" -o "$ex/disc.cue" -ob "$ex/disc.bin" >"$ex.log" 2>&1 || { echo "FAIL extract"; return; }
    cmp -s "$ex/disc.bin" "$W/in/disc.bin" && echo pass || echo "FAIL bin differs"
  else
    chdman extractcd -i "$chd" -o "$ex/disc.cue" -ob "$ex/t%02t.bin" -sb >"$ex.log" 2>&1 || { echo "FAIL extract"; return; }
    local n=1 bad=""
    while [[ -f "$W/in/disc (Track $n).bin" ]]; do
      cmp -s "$W/in/disc (Track $n).bin" "$(printf '%s/t%02d.bin' "$ex" "$n")" || bad="$bad $n"
      n=$((n+1))
    done
    [[ -z $bad ]] && echo "pass ($((n-1)) tracks)" || echo "FAIL tracks$bad"
  fi
}
ex_o=$(extract "$W/ours.chd"); ex_c=$(extract "$W/chdman.chd")

read -r tc uc sc mc <"$W/chdman.time"; read -r to uo so mo <"$W/ours.time"
size_in=$(du -cb "$W"/in/*.bin "$W"/in/*.iso 2>/dev/null | tail -1 | cut -f1)
printf '%s\t%s\tthreads=%s\tin=%s\tsha1=%s\traw=%s\tmeta=%s\tverify=%s\textract(ours)=%s\textract(chdman)=%s\tchdman: %ss cpu=%ss %sKiB %sB\tours: %ss cpu=%ss %sKiB %sB\n' \
  "$CASE" "$sha_o" "$TH" "$size_in" "$sha" "$raw" "$meta" "$verify" "$ex_o" "$ex_c" \
  "$tc" "$(echo "$uc + $sc" | bc)" "$mc" "$(stat -c %s "$W/chdman.chd")" \
  "$to" "$(echo "$uo + $so" | bc)" "$mo" "$(stat -c %s "$W/ours.chd")"
[[ ${KEEP:-} ]] || rm -rf "$W/in" "$W"/ex-*
