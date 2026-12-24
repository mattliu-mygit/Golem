#!/usr/bin/env bash
# Tests scripts/settings-json-to-toml on throwaway state folders, reading what it writes back with
# Golem's own get-settings. Run from the checkout after `cargo build`:
#
#   bash scripts/settings-json-to-toml.test.sh
#
# GOLEM names another golem binary than target/debug/golem.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
script="$root/scripts/settings-json-to-toml"
golem="${GOLEM:-$root/target/debug/golem}"
[[ -x "$golem" ]] || { echo "no $golem; run cargo build first" >&2; exit 1; }
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

fail() { echo "FAIL: $*" >&2; exit 1; }
# The settings Golem reads from the state folder $1, as one line of sorted JSON.
read_back() {
  HOME="$work/home" XDG_STATE_HOME="$1" "$golem" get-settings \
    | python3 -c 'import json, sys; print(json.dumps(json.load(sys.stdin), sort_keys=True))'
}

# 1. Every setting, a blank chat_level, and text that needs escaping in TOML.
xdg="$work/one"; state="$xdg/golem"; mkdir -p "$state"
touch "$work/runtime.json"
cat > "$state/settings.json" <<EOF
{
  "run_db": "$work/other \"runs\".db",
  "sandbox_runtime": "$work/runtime.json",
  "otel_export": "on",
  "otel_export_content": "off",
  "chat_harness": "custom",
  "chat_level": "",
  "chat_harness_model": "swe-2-high",
  "chat_harness_command": ["my-agent", "--acp", "tab\there"]
}
EOF
before="$(cat "$state/settings.json")"
dry="$("$script" --dry-run "$state")"
echo "$dry"
[[ "$dry" == *"would write $state/settings.toml"* ]] || fail "dry run says no settings.toml"
[[ "$dry" == *"would rename $state/settings.json to $state/settings.json.bak-"* ]] || fail "dry run says no rename"
[[ ! -e "$state/settings.toml" ]] || fail "dry run wrote settings.toml"
[[ "$(cat "$state/settings.json")" == "$before" ]] || fail "dry run changed settings.json"
[[ "$(ls "$state")" == "settings.json" ]] || fail "dry run left $(ls "$state")"

"$script" "$state"
[[ ! -e "$state/settings.json" ]] || fail "settings.json is still there"
backups=("$state"/settings.json.bak-*)
[[ ${#backups[@]} == 1 && "$(cat "${backups[0]}")" == "$before" ]] || fail "no backup holding settings.json"
mode="$(stat -c %a "$state/settings.toml" 2>/dev/null || stat -f %Lp "$state/settings.toml")"
[[ "$mode" == 600 ]] || fail "settings.toml has mode $mode"
[[ "$(head -1 "$state/settings.toml")" == "# Golem's settings. Prompting Time's Settings tab saves changes here and keeps your comments." ]] \
  || fail "settings.toml doesn't start with the header"
expected="$(python3 -c '
import json, sys
work = sys.argv[1]
print(json.dumps({
    "run_db": work + "/other \"runs\".db", "sandbox_runtime": work + "/runtime.json",
    "otel_export": "on", "otel_export_content": "off", "chat_harness": "custom",
    "chat_level": "full", "chat_harness_model": "swe-2-high",
    "chat_harness_command": ["my-agent", "--acp", "tab\there"],
}, sort_keys=True))' "$work")"
[[ "$(read_back "$xdg")" == "$expected" ]] || fail "Golem reads $(read_back "$xdg"), not $expected"

# 2. A settings.toml there already: refused, both files as they were.
echo '{"otel_export": "off"}' > "$state/settings.json"
toml="$(cat "$state/settings.toml")"
if "$script" "$state" 2> "$work/err"; then fail "converted over a settings.toml"; fi
grep -q "settings.toml exists already" "$work/err" || fail "refusal says $(cat "$work/err")"
[[ "$(cat "$state/settings.toml")" == "$toml" && -e "$state/settings.json" ]] || fail "the refusal changed a file"

# 3. A setting Golem refuses: refused, nothing written.
xdg="$work/three"; state="$xdg/golem"; mkdir -p "$state"
echo '{"otel_export": "yes", "port": 8787}' > "$state/settings.json"
if "$script" "$state" 2> "$work/err"; then fail "converted a setting Golem refuses"; fi
grep -q "port is not one of Golem's settings; otel_export must be one of off, on" "$work/err" \
  || fail "refusal says $(cat "$work/err")"
[[ "$(ls "$state")" == "settings.json" ]] || fail "the refusal left $(ls "$state")"

# 4. No settings.json: nothing to do. The state folder from $XDG_STATE_HOME.
xdg="$work/four"; mkdir -p "$xdg/golem"
out="$(XDG_STATE_HOME="$xdg" "$script")"
[[ "$out" == "$xdg/golem/settings.json isn't there; nothing to convert" ]] || fail "says $out"
[[ -z "$(ls "$xdg/golem")" ]] || fail "wrote $(ls "$xdg/golem")"

echo "settings-json-to-toml: all tests passed"
