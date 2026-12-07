#!/usr/bin/env bash
# End-to-end test: desktop viewer (`mydesk --headless`) against the fake phone
# host (`mydesk-fakehost`) on 127.0.0.1.
#
#   1. Pair: fakehost scans the URI (Dial::Pair), streams 720x1280 H.264,
#      receives scripted input, files go both ways.
#   2. Reconnect: same identities, fakehost dials Dial::Known (no QR secret).
#
#   3. Lossy: tools/lossy.sh with 8% of frames dropped (LOSSY=0 skips it).
#
# Asserts: >= FRAMES frames decoded, input logged by the host, both files
# arrive with matching SHA-256, and no freeze over 1 s under loss.
#
# Env: PROFILE=release|debug (default release), FRAMES (default 120),
#      SKIP_BUILD=1 to reuse existing binaries, KEEP=1 to keep the temp dir.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROFILE="${PROFILE:-release}"
FRAMES="${FRAMES:-120}"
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

WORK="$(mktemp -d "${TMPDIR:-/tmp}/mydesk-e2e.XXXXXX")"
cleanup() {
  [[ -n "${PC_PID:-}" ]] && kill "$PC_PID" 2>/dev/null || true
  if [[ "${KEEP:-0}" == 1 ]]; then echo "kept $WORK"; else rm -rf "$WORK"; fi
}
trap cleanup EXIT
cd "$WORK"

sha() { if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }
fail() { echo "E2E FAIL: $*" >&2; for f in "$WORK"/*.log "$WORK"/*.out; do echo "---- $f" >&2; tail -n 30 "$f" >&2; done; exit 1; }

# Random payloads (incompressible, non-trivial size).
head -c 1500000 /dev/urandom > pc-to-phone.bin
head -c 700000 /dev/urandom > phone-to-pc.bin

# run_phase <name> <frames> [fakehost args...]
run_phase() {
  local name="$1" frames="$2"; shift 2
  local pc_out="$name-pc.out" fh_out="$name-phone.out"
  rm -rf "pc-dl-$name" "phone-dl-$name"
  "$MYDESK" --headless --bind 127.0.0.1:0 --config-dir pc-config --name "E2E PC" \
    --frames "$frames" --send-file pc-to-phone.bin --download-dir "pc-dl-$name" \
    --expect-files 1 --timeout 90 >"$pc_out" 2>"$name-pc.log" &
  PC_PID=$!
  local uri=""
  for _ in $(seq 1 150); do
    uri="$(grep -m1 '^URI ' "$pc_out" 2>/dev/null | cut -c5- || true)"
    [[ -n "$uri" ]] && break
    kill -0 "$PC_PID" 2>/dev/null || fail "$name: mydesk exited before printing a URI"
    sleep 0.1
  done
  [[ -n "$uri" ]] || fail "$name: no URI from mydesk"
  echo "[$name] pairing URI: $uri"

  "$FAKEHOST" --uri "$uri" --config-dir phone-config --download-dir "phone-dl-$name" \
    --send-file phone-to-pc.bin --max-seconds 100 "$@" >"$fh_out" 2>"$name-phone.log" \
    || fail "$name: fakehost exited with $?"
  local rc=0
  wait "$PC_PID" || rc=$?
  PC_PID=""
  [[ $rc == 0 ]] || fail "$name: mydesk --headless exited with $rc"

  local summary
  summary="$(grep -m1 '^{' "$pc_out")" || fail "$name: no JSON summary"
  echo "[$name] summary: $summary"
  SUMMARY="$summary" FRAMES_MIN="$frames" python3 - <<'PY' || fail "$name: summary assertions"
import json, os, sys
s = json.loads(os.environ["SUMMARY"])
need = int(os.environ["FRAMES_MIN"])
errs = []
if not s.get("ok"): errs.append(f"ok=false: {s.get('error')}")
if s.get("frames_decoded", 0) < need: errs.append(f"frames_decoded {s.get('frames_decoded')} < {need}")
if s.get("inputs_sent", 0) < 1: errs.append("no input sent")
if len(s.get("files_sent", [])) != 1: errs.append("files_sent != 1")
if len(s.get("files_received", [])) != 1: errs.append("files_received != 1")
if errs:
    print("\n".join(errs), file=sys.stderr); sys.exit(1)
PY

  local inputs
  inputs="$(grep -c '^INPUT ' "$fh_out" || true)"
  [[ "$inputs" -ge 1 ]] || fail "$name: fakehost logged no input"
  grep -q '^INPUT Text("hello from mydesk")' "$fh_out" || fail "$name: text input missing"
  grep -q '^INPUT System(Back)' "$fh_out" || fail "$name: system button missing"
  echo "[$name] host logged $inputs input events"

  # Files both ways, byte-identical.
  local got_phone got_pc
  got_phone="$(ls "phone-dl-$name"/* 2>/dev/null | head -1)"; [[ -f "$got_phone" ]] || fail "$name: phone got no file"
  got_pc="$(ls "pc-dl-$name"/* 2>/dev/null | head -1)"; [[ -f "$got_pc" ]] || fail "$name: PC got no file"
  [[ "$(sha "$got_phone")" == "$(sha pc-to-phone.bin)" ]] || fail "$name: PC->phone SHA-256 mismatch"
  [[ "$(sha "$got_pc")" == "$(sha phone-to-pc.bin)" ]] || fail "$name: phone->PC SHA-256 mismatch"
  echo "[$name] files OK: PC->phone $(sha pc-to-phone.bin | cut -c1-16)…, phone->PC $(sha phone-to-pc.bin | cut -c1-16)…"
  LAST_SUMMARY="$summary"
}

run_phase pair "$FRAMES"
run_phase reconnect 30 --reconnect
grep -q '"newly_paired":false' reconnect-pc.out || fail "reconnect: session was not a known-device reconnect"

# Lossy network: 8% of frames dropped by the phone, the view must not freeze.
if [[ "${LOSSY:-1}" == 1 ]]; then
  echo "[lossy] 8% frame loss"
  SKIP_BUILD=1 FRAMES=240 LOSSES=8 SEEDS=3 bash "$ROOT/tools/lossy.sh" || fail "lossy: the view froze"
fi

echo
echo "E2E PASS"
echo "$LAST_SUMMARY" >/dev/null
grep -m1 '^{' pair-pc.out
