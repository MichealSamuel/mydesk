#!/usr/bin/env bash
# Big-transfer test: a 500 MB file from the (fake) phone to the PC while the
# phone streams video and the PC sends input, plus a file the other way, all
# over 127.0.0.1. Uses `mydesk --headless` and `mydesk-fakehost`.
#
# By default the traffic goes through `mydesk-netsim`, a UDP relay that acts
# like a phone hotspot: RATE_MBIT (default 30) shared by both directions, a
# QUEUE_KB (default 1024) drop-tail buffer, DELAY_MS (default 3) one way and
# LOSS_PCT (default 0) random loss. Every 6 s the rate dips to DIP_MBIT
# (default 15, 0 = never) for 2 s, as Wi-Fi does when the signal fades: a
# sender that keeps that buffer full makes everything behind it wait.
# Without it (NETSIM=0) loopback has no bottleneck, so nothing competes.
#
# Asserts: both files arrive byte-identical, the longest gap between two
# decoded video frames stays under MAX_GAP_MS, and input probes (pointer
# moves as datagrams, key presses on the reliable stream) arrive quickly.
# Prints file throughput in MB/s.
#
# Env: BIG_MB (phone->PC, default 500), OUT_MB (PC->phone, default 20),
#      VIDEO_KBPS (default 8000), MAX_GAP_MS (default 180; typically
#      110-150 ms here, video alone ~50 ms, the old core 0.7-1.5 s),
#      MAX_POINTER_MS / MAX_KEY_MS (p95 latency, default 50 / 100),
#      NETSIM=0|1, RATE_MBIT, QUEUE_KB, DELAY_MS, LOSS_PCT, DIP_MBIT,
#      PROFILE=release|debug, SKIP_BUILD=1, KEEP=1, NO_ASSERT=1 (only
#      report). Takes about 4 minutes. Temp files go to /dev/shm when it exists.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROFILE="${PROFILE:-release}"
BIG_MB="${BIG_MB:-500}"
OUT_MB="${OUT_MB:-20}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
EXE=""
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) EXE=".exe" ;; esac

if [[ "${SKIP_BUILD:-0}" != 1 ]]; then
  flag=(); [[ "$PROFILE" == release ]] && flag=(--release)
  (cd "$ROOT" && cargo build "${flag[@]}" -p mydesk-desktop -p mydesk-fakehost)
fi
BIN="$TARGET_DIR/$PROFILE"
MYDESK="$BIN/mydesk$EXE"
FAKEHOST="$BIN/mydesk-fakehost$EXE"
NETSIM_BIN="$BIN/mydesk-netsim$EXE"
[[ -x "$MYDESK" && -x "$FAKEHOST" && -x "$NETSIM_BIN" ]] || { echo "binaries not found in $BIN" >&2; exit 1; }

TMPBASE="${TMPDIR:-/tmp}"
[[ -d /dev/shm && -w /dev/shm ]] && TMPBASE=/dev/shm
WORK="$(mktemp -d "$TMPBASE/mydesk-bigfile.XXXXXX")"
cleanup() {
  [[ -n "${PC_PID:-}" ]] && kill "$PC_PID" 2>/dev/null || true
  [[ -n "${NS_PID:-}" ]] && kill "$NS_PID" 2>/dev/null || true
  if [[ "${KEEP:-0}" == 1 ]]; then echo "kept $WORK"; else rm -rf "$WORK"; fi
}
trap cleanup EXIT
cd "$WORK"
# NO_VIDEO=1: files only, no screen stream (checks full-speed transfers).
PC_FRAMES=30; NOVIDEO_FLAG=()
[[ "${NO_VIDEO:-0}" == 1 ]] && { PC_FRAMES=0; NOVIDEO_FLAG=(--no-video); }
fail() { echo "BIGFILE FAIL: $*" >&2; for f in "$WORK"/*.log; do echo "---- $f" >&2; tail -n 30 "$f" >&2; done; exit 1; }

echo "[bigfile] writing ${BIG_MB} MB + ${OUT_MB} MB of random data to $WORK"
head -c "$((BIG_MB * 1000 * 1000))" /dev/urandom > phone-video.mp4
head -c "$((OUT_MB * 1000 * 1000))" /dev/urandom > pc-archive.zip

"$MYDESK" --headless --bind 127.0.0.1:0 --config-dir pc-config --name "Bigfile PC" \
  --frames "$PC_FRAMES" --send-file pc-archive.zip --download-dir pc-dl --expect-files 1 \
  --probe-input-ms 20 --timeout 600 >pc.out 2>pc.log &
PC_PID=$!
uri=""
for _ in $(seq 1 150); do
  uri="$(grep -m1 '^URI ' pc.out 2>/dev/null | cut -c5- || true)"
  [[ -n "$uri" ]] && break
  kill -0 "$PC_PID" 2>/dev/null || fail "mydesk exited before printing a URI"
  sleep 0.1
done
[[ -n "$uri" ]] || fail "no URI from mydesk"

if [[ "${NETSIM:-1}" == 1 ]]; then
  pc_addr="$(sed -E 's/.*[?&]a=([^&,]*).*/\1/' <<<"$uri")"
  "$NETSIM_BIN" --target "$pc_addr" --rate-mbit "${RATE_MBIT:-30}" --queue-kb "${QUEUE_KB:-1024}" \
    --delay-ms "${DELAY_MS:-3}" --loss-pct "${LOSS_PCT:-0}" \
    --dip-mbit "${DIP_MBIT:-15}" --dip-secs 2 --period-secs 6 >netsim.out 2>netsim.log &
  NS_PID=$!
  relay=""
  for _ in $(seq 1 50); do
    relay="$(grep -m1 '^LISTEN ' netsim.out 2>/dev/null | cut -c8- || true)"
    [[ -n "$relay" ]] && break
    sleep 0.1
  done
  [[ -n "$relay" ]] || fail "netsim did not start"
  uri="$(sed -E "s/([?&]a=)[^&]*/\1$relay/" <<<"$uri")"
  echo "[bigfile] link: ${RATE_MBIT:-30} Mbit/s shared, ${QUEUE_KB:-1024} KB buffer, ${DELAY_MS:-3} ms one way, ${LOSS_PCT:-0}% loss, dips to ${DIP_MBIT:-15} Mbit/s 2 s in every 6 (relay $relay -> $pc_addr)"
else
  echo "[bigfile] link: plain loopback"
fi

"$FAKEHOST" --uri "$uri" --config-dir phone-config --name "Redmi 14C" --download-dir phone-dl \
  --send-file phone-video.mp4 --send-file-delay-ms 1500 --log-input-times --max-seconds 600 \
  --bitrate-kbps "${VIDEO_KBPS:-8000}" "${NOVIDEO_FLAG[@]}" \
  >phone.out 2>phone.log || fail "fakehost exited with $?"
rc=0; wait "$PC_PID" || rc=$?; PC_PID=""
[[ $rc == 0 ]] || fail "mydesk --headless exited with $rc"

summary="$(grep -m1 '^{' pc.out)" || fail "no JSON summary"
sha() { sha256sum "$1" | cut -d' ' -f1; }
got_pc="$(ls pc-dl/* 2>/dev/null | head -1)"; [[ -f "$got_pc" ]] || fail "PC got no file"
got_phone="$(ls phone-dl/* 2>/dev/null | head -1)"; [[ -f "$got_phone" ]] || fail "phone got no file"
[[ "$(sha "$got_pc")" == "$(sha phone-video.mp4)" ]] || fail "phone->PC SHA-256 mismatch"
[[ "$(sha "$got_phone")" == "$(sha pc-archive.zip)" ]] || fail "PC->phone SHA-256 mismatch"

python3 - pc.out phone.out <<'PY' || fail "assertions"
import json, os, re, sys
s = json.loads(next(l for l in open(sys.argv[1]) if l.startswith("{")))
sent = {k: t for k, t in s.get("input_probes", [])}
ptr, keys = [], []
key_ks = sorted(k for k in sent if k % 2 == 1)
key_i = 0
for line in open(sys.argv[2]):
    m = re.match(r"INPUT_AT (\d+) (.*)", line)
    if not m:
        continue
    at, ev = int(m.group(1)), m.group(2)
    p = re.match(r"Pointer \{ x: (\d+), y: 7, buttons: 0 \}", ev)
    if p:
        k = int(p.group(1)) * 2
        if k in sent:
            ptr.append((at - sent[k]) / 1000)
    elif ev.startswith("Key { usage: 104,") and key_i < len(key_ks):
        keys.append((at - sent[key_ks[key_i]]) / 1000)
        key_i += 1
def pct(v, q):
    v = sorted(v)
    return v[min(len(v) - 1, int(q * len(v)))] if v else float("nan")
inn = (s.get("files_received") or [{}])[0]
out = (s.get("files_sent") or [{}])[0]
print(f"[bigfile] phone->PC {inn.get('bytes', 0) / 1e6:.0f} MB in {inn.get('seconds', 0):.1f} s = {inn.get('mb_per_s', 0):.1f} MB/s")
print(f"[bigfile] PC->phone {out.get('bytes', 0) / 1e6:.0f} MB in {out.get('seconds', 0):.1f} s = {out.get('mb_per_s', 0):.1f} MB/s")
print(f"[bigfile] video: {s['frames_decoded']} frames, {s['fps']:.1f} fps, max frame gap {s['max_frame_gap_ms']:.0f} ms, "
      f"gaps >= 100 ms: {s.get('frame_gaps_over_100ms', '?')}, "
      f"lost {s['frames_lost']}, keyframe requests {s['keyframe_requests']}")
print(f"[bigfile] pointer latency (n={len(ptr)}/{len(sent) // 2}): p50 {pct(ptr, .5):.1f} ms, p95 {pct(ptr, .95):.1f} ms, max {max(ptr, default=float('nan')):.1f} ms")
print(f"[bigfile] key latency     (n={len(keys)}/{len(key_ks)}): p50 {pct(keys, .5):.1f} ms, p95 {pct(keys, .95):.1f} ms, max {max(keys, default=float('nan')):.1f} ms")
if os.environ.get("NO_ASSERT") == "1":
    sys.exit(0)
errs = []
if not s.get("ok"): errs.append(f"ok=false: {s.get('error')}")
gap = float(os.environ.get("MAX_GAP_MS", 180))
if s["max_frame_gap_ms"] > gap: errs.append(f"max frame gap {s['max_frame_gap_ms']:.0f} ms > {gap:.0f} ms")
if len(ptr) < len(sent) // 4: errs.append(f"only {len(ptr)} pointer probes arrived")
if len(keys) != len(key_ks): errs.append(f"{len(keys)} of {len(key_ks)} key probes arrived")
if pct(ptr, .95) > float(os.environ.get("MAX_POINTER_MS", 50)): errs.append(f"pointer p95 {pct(ptr, .95):.1f} ms")
if pct(keys, .95) > float(os.environ.get("MAX_KEY_MS", 100)): errs.append(f"key p95 {pct(keys, .95):.1f} ms")
if errs:
    print("\n".join(errs), file=sys.stderr); sys.exit(1)
PY
echo "BIGFILE PASS"
