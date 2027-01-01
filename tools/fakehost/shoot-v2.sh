#!/usr/bin/env bash
# Screenshots of the v2 desktop UI in all three themes, driven by the fake
# phone under Xvfb: Home, Pairing (waiting for Allow) and Session (a throttled
# transfer in progress), then the phone browser (docs/BROWSE.md).
# Output: docs/screenshots/v2/<screen>-<theme>.png
#
#   tools/fakehost/shoot-v2.sh            # PROFILE=debug|release (default release)
#   ONLY=browse tools/fakehost/shoot-v2.sh   # just the browser shots
#
# Needs Xvfb, xdotool and ImageMagick's `import`.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
PROFILE="${PROFILE:-release}"
BIN="${CARGO_TARGET_DIR:-$ROOT/target}/$PROFILE"
OUT="$ROOT/docs/screenshots/v2"
W=1280 H=840
mkdir -p "$OUT"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/mydesk-shoot.XXXXXX")"
DISPLAY_NUM=":${SHOOT_DISPLAY:-77}"
PIDS=()
cleanup() {
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null || true; done
  [[ "${KEEP:-0}" == 1 ]] && echo "kept $WORK" || rm -rf "$WORK"
}
trap cleanup EXIT

Xvfb "$DISPLAY_NUM" -screen 0 ${W}x${H}x24 -nolisten tcp >/dev/null 2>&1 &
PIDS+=($!)
export DISPLAY="$DISPLAY_NUM"
sleep 1

shot() { xdotool mousemove 1279 839; sleep "${2:-0.4}"; import -window root "$OUT/$1.png"; echo "  -> $1.png"; }

# start_pc <config-dir>: run the app, echo nothing; URI lines land in $1.out
start_pc() {
  MYDESK_PREVIEW_DROP="$WORK/drop-flag" "$BIN/mydesk" --config-dir "$1" --bind 127.0.0.1:0 --print-uri --size ${W}x${H} >"$1.out" 2>"$1.log" &
  PC=$!
  PIDS+=($PC)
  for _ in $(seq 1 100); do grep -q '^URI ' "$1.out" 2>/dev/null && break; sleep 0.1; done
}
last_uri() { grep '^URI ' "$1.out" | tail -n1 | cut -c5-; }
stop_pc() { kill "$PC" 2>/dev/null || true; wait "$PC" 2>/dev/null || true; }

# phone <name> <color> <dir> [args...]: pair with the current QR, in the background.
phone() {
  local name="$1" color="$2" dir="$3"; shift 3
  "$BIN/mydesk-fakehost" --uri "$(last_uri "$PCDIR")" --name "$name" --color "$color" \
    --config-dir "$dir" --download-dir "$dir-dl" "$@" >"$dir.out" 2>"$dir.log" &
  PH=$!
  PIDS+=($PH)
}

if [[ "${ONLY:-}" != browse ]]; then
# ---- base identity: two paired devices and some history
BASE="$WORK/base"
PCDIR="$BASE"
mkdir -p "$BASE"
cat >"$BASE/settings.json" <<'JSON'
{ "device_name": "Office PC", "theme": "PrecisionLight", "color": 1 }
JSON
start_pc "$BASE"
phone "iPad Air" 2 "$WORK/ipad" --max-seconds 3; wait "$PH" || true
sleep 1
phone "Pixel 8" 3 "$WORK/pixel" --max-seconds 3; wait "$PH" || true
sleep 1
stop_pc
python3 - "$BASE/settings.json" <<'PY'
import json, sys, time
p = sys.argv[1]
s = json.load(open(p))
now = int(time.time())
s["recent"] = [
  {"name": "IMG_2041.jpg", "incoming": True, "peer": "Pixel 8", "bytes": 3355443, "unix": now - 120, "path": None, "peer_color": 3, "peer_platform": "Android"},
  {"name": "Quarterly report.pdf", "incoming": False, "peer": "Pixel 8", "bytes": 860160, "unix": now - 600, "path": None, "peer_color": 3, "peer_platform": "Android"},
  {"name": "Screen recording.mp4", "incoming": True, "peer": "iPad Air", "bytes": 50331648, "unix": now - 90000, "path": None, "peer_color": 2, "peer_platform": "Android"},
]
json.dump(s, open(p, "w"), indent=1)
PY

head -c 40000000 /dev/urandom >"$WORK/VID_0412.mp4"

for theme in PrecisionLight NightStudio WarmTactile; do
  slug=$(echo "$theme" | sed 's/PrecisionLight/precision-light/;s/NightStudio/night-studio/;s/WarmTactile/warm-tactile/')
  echo "[$theme]"
  PCDIR="$WORK/pc-$slug"
  cp -r "$BASE" "$PCDIR"
  python3 - "$PCDIR/settings.json" "$theme" <<'PY'
import json, sys
p, theme = sys.argv[1], sys.argv[2]
s = json.load(open(p)); s["theme"] = theme; json.dump(s, open(p, "w"), indent=1)
PY
  start_pc "$PCDIR"
  shot "home-$slug" 2.5
  case "$slug" in
    precision-light) nav_y=32; tr_x=638; set_x=724 ;;
    night-studio) nav_y=28; tr_x=639; set_x=729 ;;
    *) nav_y=36; tr_x=638; set_x=735 ;;
  esac
  xdotool mousemove $set_x $nav_y click 1
  shot "settings-$slug" 0.6
  xdotool mousemove $tr_x $nav_y click 1
  shot "transfers-$slug" 0.6
  xdotool mousemove 550 $nav_y click 1
  sleep 0.5

  # A new phone scans the code and waits 12 s before "tapping Allow".
  phone "Galaxy S24" 0 "$WORK/s24-$slug" --accept-delay-ms 12000 --send-file "$WORK/VID_0412.mp4" \
    --send-file-delay-ms 1500 --throttle-kbps 6000 --max-seconds 60
  shot "pairing-$slug" 3

  # After Allow: the session; the phone offers a file, accept it in the toast
  # (bottom right, left of the Files panel).
  # Allow lands ~12 s after the phone connected: catch the hand-over.
  sleep 8.9
  shot "pairing-allowed-$slug" 0.1
  sleep 2.5
  shot "session-offer-$slug" 1
  case "$slug" in warm-tactile) xy="606 760" ;; *) xy="614 765" ;; esac
  xdotool mousemove $xy click 1
  shot "session-$slug" 3
  touch "$WORK/drop-flag"
  shot "session-drop-$slug" 0.5
  rm -f "$WORK/drop-flag"
  kill "$PH" 2>/dev/null || true
  stop_pc
done
fi

# ---- the phone browser: a files-only session (photos with a selection,
# then music) and a screen session's Files panel.
for theme in PrecisionLight NightStudio WarmTactile; do
  slug=$(echo "$theme" | sed 's/PrecisionLight/precision-light/;s/NightStudio/night-studio/;s/WarmTactile/warm-tactile/')
  echo "[browse $theme]"
  PCDIR="$WORK/browse-$slug"
  mkdir -p "$PCDIR"
  printf '{ "device_name": "Office PC", "theme": "%s", "color": 2, "reduce_motion": true }\n' "$theme" >"$PCDIR/settings.json"
  start_pc "$PCDIR"
  # Header heights differ per theme: the tabs and the first tile row move with them.
  case "$slug" in
    precision-light) dy=0 ;;
    night-studio) dy=-8 ;;
    *) dy=12 ;;
  esac
  phone "Redmi 14C" 4 "$WORK/browse-phone-$slug" --files-only --max-seconds 60
  sleep 8
  # Keys go to the focused window (there is no window manager).
  xdotool windowfocus "$(xdotool search --pid "$PC" | tail -n1)" 2>/dev/null || true
  xdotool mousemove 124 $((307 + dy)) click 1; sleep 0.3
  xdotool keydown ctrl; xdotool mousemove 460 $((475 + dy)) click 1; xdotool mousemove 628 $((475 + dy)) click 1; xdotool keyup ctrl
  shot "browse-$slug" 0.6
  xdotool mousemove 330 $((162 + dy)) click 1; sleep 1.5
  shot "browse-music-$slug" 1
  kill "$PH" 2>/dev/null || true
  sleep 1.5
  # A screen session: the panel's Browse button, then two tiles selected.
  phone "Redmi 14C" 4 "$WORK/browse-phone-$slug" --reconnect --max-seconds 60
  sleep 8
  xdotool mousemove 1100 345 click 1; sleep 3
  xdotool mousemove 980 $((300 + dy)) click 1; xdotool keydown ctrl; xdotool mousemove 1140 $((300 + dy)) click 1; xdotool keyup ctrl
  shot "browse-panel-$slug" 0.6
  kill "$PH" 2>/dev/null || true
  stop_pc
done
echo "screenshots in $OUT"
