#!/usr/bin/env bash
# Lossy-network video test: desktop viewer (`mydesk --headless`) against the
# fake phone host dropping a share of its frames before sending them
# (`--loss-pct`, keyframes included), like a congested Wi-Fi hotspot.
#
# Asserts, for each loss level, that the view never freezes: the longest
# interval between two decoded pictures (`max_frame_gap_ms` in the headless
# JSON summary, including the wait at the end) stays under MAX_GAP_MS.
#
# Env: PROFILE=release|debug (default release), FRAMES (default 450, 15 s at
#      30 fps), LOSSES (default "5 10"), SEEDS (default "1 2"),
#      MAX_GAP_MS (default 1000), SKIP_BUILD=1, KEEP=1.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROFILE="${PROFILE:-release}"
FRAMES="${FRAMES:-450}"
LOSSES="${LOSSES:-5 10}"
SEEDS="${SEEDS:-1 2}"
MAX_GAP_MS="${MAX_GAP_MS:-1000}"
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
[[ -x "$MYDESK" && -x "$FAKEHOST" ]] || { echo "binaries not found in $BIN" >&2; exit 1; }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/mydesk-lossy.XXXXXX")"
cleanup() {
  [[ -n "${PC_PID:-}" ]] && kill "$PC_PID" 2>/dev/null || true
  if [[ "${KEEP:-0}" == 1 ]]; then echo "kept $WORK"; else rm -rf "$WORK"; fi
}
trap cleanup EXIT
cd "$WORK"

FAILED=0
# Generous: a frozen run must still end and print its summary.
TIMEOUT=$(( FRAMES / 30 * 2 + 20 ))

for loss in $LOSSES; do
  for seed in $SEEDS; do
    name="loss$loss-seed$seed"
    pc_out="$name-pc.out"
    "$MYDESK" --headless --bind 127.0.0.1:0 --config-dir pc-config --name "Lossy PC" \
      --frames "$FRAMES" --timeout "$TIMEOUT" >"$pc_out" 2>"$name-pc.log" &
    PC_PID=$!
    uri=""
    for _ in $(seq 1 150); do
      uri="$(grep -m1 '^URI ' "$pc_out" 2>/dev/null | cut -c5- || true)"
      [[ -n "$uri" ]] && break
      sleep 0.1
    done
    [[ -n "$uri" ]] || { echo "$name: no URI from mydesk" >&2; exit 1; }
    "$FAKEHOST" --uri "$uri" --config-dir phone-config --download-dir phone-dl \
      --loss-pct "$loss" --loss-seed "$seed" --max-seconds $(( TIMEOUT + 10 )) \
      >"$name-phone.out" 2>"$name-phone.log" || true
    wait "$PC_PID" || true
    PC_PID=""
    summary="$(grep -m1 '^{' "$pc_out" || echo '{}')"
    phone="$(grep '^{' "$name-phone.out" | tail -1 || echo '{}')"
    if ! SUMMARY="$summary" PHONE="$phone" NAME="$name" MAX_GAP="$MAX_GAP_MS" FRAMES_MIN="$FRAMES" python3 - <<'PY'
import json, os, sys
s = json.loads(os.environ["SUMMARY"]); p = json.loads(os.environ["PHONE"] or "{}")
gap = s.get("max_frame_gap_ms", float("inf"))
print(f'[{os.environ["NAME"]}] decoded {s.get("frames_decoded")} fps {s.get("fps", 0):.1f} '
      f'max_frame_gap_ms {gap:.0f} frames_lost {s.get("frames_lost")} '
      f'keyframe_requests {s.get("keyframe_requests")} decode_errors {s.get("decode_errors")} | '
      f'phone sent {p.get("frames_sent")} dropped {p.get("frames_lost")} keyframes {p.get("keyframes_sent")}')
errs = []
if not s.get("ok"): errs.append(f"ok=false: {s.get('error')}")
if s.get("frames_decoded", 0) < int(os.environ["FRAMES_MIN"]): errs.append("too few frames decoded")
if gap > float(os.environ["MAX_GAP"]): errs.append(f"view froze for {gap:.0f} ms")
if errs:
    print("  FAIL: " + "; ".join(errs), file=sys.stderr); sys.exit(1)
PY
    then
      FAILED=1
    fi
  done
done

[[ $FAILED == 0 ]] || { echo "LOSSY FAIL" >&2; exit 1; }
echo "LOSSY PASS"
