#!/usr/bin/env bash
# End-to-end release-binary smoke journey for `mxv`.
#
# Usage: scripts/release-smoke.sh <path-to-mxv> <expected-version>
#
# Runs a continuous developer workflow against the built release binary in an
# isolated temporary directory with no network access, no Keychain usage, and
# no external daemons:
#   version / discovery -> new + add + list + show + cd -> up + status + logs
#   + exec + run + down -> edit/commit -> archive + restore -> clean disposable
#   + clean orphans + clean all (merged + disposable + derived orphans) ->
#   remove + remove --archived.
set -euo pipefail

if [ "$#" -ne 2 ]; then
  echo "usage: $0 <path-to-mxv> <expected-version>" >&2
  exit 2
fi

MXV_BIN="$1"
EXPECTED_VERSION="$2"

if [ ! -x "$MXV_BIN" ]; then
  echo "error: mxv binary is not executable: $MXV_BIN" >&2
  exit 1
fi
MXV_BIN="$(cd "$(dirname "$MXV_BIN")" && pwd -P)/$(basename "$MXV_BIN")"

TMP_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/mxv-release-smoke.XXXXXX")"
TMP_ROOT="$(cd "$TMP_ROOT" && pwd -P)"

export HOME="$TMP_ROOT/home"
export MXV_ROOT="$TMP_ROOT/workspaces"
export XDG_CONFIG_HOME="$TMP_ROOT/config"
export XDG_STATE_HOME="$TMP_ROOT/state"
export XDG_DATA_HOME="$TMP_ROOT/data"
export XDG_CACHE_HOME="$TMP_ROOT/cache"
export MXV_USAGE_LOG="off"
export DEADBAND_SOCKET="/nonexistent/deadband.sock"
export GIT_CONFIG_GLOBAL="/dev/null"
export GIT_CONFIG_NOSYSTEM="1"
export GIT_AUTHOR_NAME="Release Smoke"
export GIT_AUTHOR_EMAIL="smoke@example.invalid"
export GIT_COMMITTER_NAME="Release Smoke"
export GIT_COMMITTER_EMAIL="smoke@example.invalid"

mkdir -p "$HOME" "$TMP_ROOT/bin"
# Fake `gh` returning no PRs so `mxv clean all` / `merged` uses git-based merge
# checks without touching GitHub or requiring authentication.
cat >"$TMP_ROOT/bin/gh" <<'EOF'
#!/bin/sh
echo '[]'
EOF
chmod +x "$TMP_ROOT/bin/gh"
export PATH="$TMP_ROOT/bin:$PATH"

cleanup() {
  "$MXV_BIN" down -w journey >/dev/null 2>&1 || true
  "$MXV_BIN" down -w second >/dev/null 2>&1 || true
  rm -rf "$TMP_ROOT"
}
trap cleanup EXIT

run_json() {
  "$MXV_BIN" "$@" --json --full
}

assert_py() {
  python3 -c "$1" "${@:2}"
}

echo "==> 1. Version and CLI discovery"
printed="$("$MXV_BIN" --version)"
if [ "$printed" != "mxv $EXPECTED_VERSION" ]; then
  echo "expected 'mxv $EXPECTED_VERSION', got '$printed'" >&2
  exit 1
fi

schemas_json="$(run_json schemas list --all)"
assert_py '
import json, sys
doc = json.loads(sys.argv[1])
ids = {row["id"] for row in doc["data"]}
for needed in [
    "mxv/clean-all/v1",
    "mxv/clean-disposable/v1",
    "mxv/clean-merged/v1",
    "mxv/clean-orphans/v1",
    "mxv/list/v3",
]:
    assert needed in ids, f"missing schema {needed} in {sorted(ids)}"
' "$schemas_json"

clean_help="$("$MXV_BIN" clean 2>&1)"
for sub in all disposable merged orphans; do
  case "$clean_help" in
    *"$sub"*) ;;
    *) echo "bare 'mxv clean' help missing subcommand '$sub': $clean_help" >&2; exit 1 ;;
  esac
done

echo "==> 2. Create two local git repositories (app + web)"
make_repo() {
  local name="$1"
  local seed="$TMP_ROOT/seed-$name"
  mkdir -p "$seed"
  git -C "$seed" init --quiet --initial-branch=main
  if [ "$name" = "app" ]; then
    cat >"$seed/mxv.toml" <<'EOF'
ports = ["http"]

[processes.api]
argv = ["sh", "-c", "echo ready; exec sleep 600"]
ready = { log = "^ready$" }
env = { GREETING = "hello" }
ports = { PORT = "http" }

[tasks.hello]
argv = ["sh", "-c", "printf 'task-ok:%s\n' \"$1\"", "task", "journey"]
EOF
    printf 'target/\n' >"$seed/.gitignore"
    printf 'initial\n' >"$seed/tracked.txt"
    git -C "$seed" add mxv.toml .gitignore tracked.txt
    git -C "$seed" commit --quiet -m "Initial app commit"
  else
    printf 'web\n' >"$seed/index.txt"
    git -C "$seed" add index.txt
    git -C "$seed" commit --quiet -m "Initial web commit"
  fi
  git -C "$TMP_ROOT" clone --quiet --bare "$seed" "$name-origin.git"
  rm -rf "$seed"
  git -C "$TMP_ROOT" clone --quiet "$name-origin.git" "$name"
  git -C "$TMP_ROOT/$name" remote set-url origin "../$name-origin.git"
  git -C "$TMP_ROOT/$name" config maintenance.auto false
}

make_repo app
make_repo web

echo "==> 3. Multi-repo workspace creation & inspection (new, add, list, show, cd)"
(
  cd "$TMP_ROOT"
  run_json new journey --repo app --no-sweep >/dev/null
  run_json add -w journey --repo web >/dev/null
)

list_json="$(run_json list)"
assert_py '
import json, sys
doc = json.loads(sys.argv[1])
names = [row["name"] for row in doc["data"]]
assert names == ["journey"], f"unexpected list: {names}"
' "$list_json"

show_json="$(run_json show journey)"
assert_py '
import json, sys
doc = json.loads(sys.argv[1])
checkouts = sorted(entry["name"] for entry in doc["data"][0]["checkouts"])
assert checkouts == ["app", "web"], f"unexpected checkouts: {doc}"
' "$show_json"

cd_out="$("$MXV_BIN" cd journey)"
if [ "$cd_out" != "$MXV_ROOT/journey" ]; then
  echo "expected mxv cd journey -> $MXV_ROOT/journey, got $cd_out" >&2
  exit 1
fi

echo "==> 4. Process lifecycle & tasks (up, status, logs, exec, run, down)"
run_json up -w journey >/dev/null

status_json="$(run_json status -w journey)"
api_port="$(assert_py '
import json, sys
doc = json.loads(sys.argv[1])
rows = {row["name"]: row for row in doc["data"]}
api = rows["app-api"]
assert api["state"] == "running", f"app-api not running: {api}"
assert api["ready"] is True, f"app-api not ready: {api}"
ports = dict(item.split("=", 1) for item in api["ports"])
assert "PORT" in ports and ports["PORT"].isdigit(), f"unexpected ports: {api}"
print(ports["PORT"])
' "$status_json")"

logs_out="$("$MXV_BIN" logs -w journey app-api)"
case "$logs_out" in
  *ready*) ;;
  *) echo "expected 'ready' in app-api logs, got: $logs_out" >&2; exit 1 ;;
esac

exec_out="$("$MXV_BIN" exec -w journey app-api -- sh -c 'printf "%s:%s" "$GREETING" "$PORT"')"
if [ "$exec_out" != "hello:$api_port" ]; then
  echo "expected exec output 'hello:$api_port', got '$exec_out'" >&2
  exit 1
fi

task_out="$("$MXV_BIN" run -w journey --repo app hello)"
if [ "$task_out" != "task-ok:journey" ]; then
  echo "expected task output 'task-ok:journey', got '$task_out'" >&2
  exit 1
fi

run_json down -w journey >/dev/null

status_after_down="$(run_json status -w journey)"
assert_py '
import json, sys
doc = json.loads(sys.argv[1])
rows = {row["name"]: row for row in doc["data"]}
assert rows["app-api"]["state"] != "running", f"app-api still running: {rows}"
' "$status_after_down"

echo "==> 5. Archive & restore preserving commit, uncommitted edit, and untracked file"
checkout="$MXV_ROOT/journey/app"
printf 'committed change\n' >"$checkout/feature.txt"
git -C "$checkout" add feature.txt
git -C "$checkout" commit --quiet -m "Feature commit"
printf 'uncommitted edit\n' >>"$checkout/tracked.txt"
printf 'scratch note\n' >"$checkout/untracked.txt"
mkdir -p "$checkout/target/debug"
printf 'disposable build output\n' >"$checkout/target/debug/bin"

run_json archive journey --yes >/dev/null
if [ -e "$MXV_ROOT/journey" ]; then
  echo "expected workspace directory to be removed after archive" >&2
  exit 1
fi

archived_json="$(run_json list --archived)"
assert_py '
import json, sys
doc = json.loads(sys.argv[1])
names = [row["name"] for row in doc["data"]]
assert names == ["journey"], f"unexpected archives: {names}"
' "$archived_json"

run_json restore journey --yes >/dev/null
if [ ! -f "$checkout/feature.txt" ] || [ ! -f "$checkout/untracked.txt" ]; then
  echo "restored workspace missing feature.txt or untracked.txt" >&2
  exit 1
fi
if ! grep -q "uncommitted edit" "$checkout/tracked.txt"; then
  echo "restored workspace missing uncommitted edit in tracked.txt" >&2
  exit 1
fi
if [ -e "$checkout/target/debug/bin" ]; then
  echo "gitignored target/ artifact should not have been restored" >&2
  exit 1
fi

echo "==> 6. Cleanup subcommands (disposable, orphans, all)"
mkdir -p "$checkout/target/debug" "$XDG_STATE_HOME/mxv/runs/ghost"
printf 'build output\n' >"$checkout/target/debug/bin"
printf 'leftover\n' >"$XDG_STATE_HOME/mxv/runs/ghost/notes"

disp_json="$(run_json clean disposable journey --idle 0s --yes)"
assert_py '
import json, sys
doc = json.loads(sys.argv[1])
rows = {row["name"]: row for row in doc["data"]}
assert rows["journey"]["state"] == "cleaned", f"unexpected disposable result: {doc}"
' "$disp_json"
if [ -e "$checkout/target" ]; then
  echo "expected target/ deleted by mxv clean disposable" >&2
  exit 1
fi
if [ ! -e "$XDG_STATE_HOME/mxv/runs/ghost/notes" ]; then
  echo "mxv clean disposable must not delete orphan run files" >&2
  exit 1
fi

orphans_json="$(run_json clean orphans --yes)"
assert_py '
import json, sys
doc = json.loads(sys.argv[1])
assert any(row["state"] == "deleted" for row in doc["data"]), f"expected deleted orphan: {doc}"
' "$orphans_json"
if [ -e "$XDG_STATE_HOME/mxv/runs/ghost" ]; then
  echo "expected orphan run dir deleted by mxv clean orphans" >&2
  exit 1
fi

# Commit the remaining edits and merge journey/app into origin/main, create a
# second workspace with disposable output + a fresh orphan run dir, then verify
# `mxv clean all` handles all three passes at once.
git -C "$checkout" add tracked.txt untracked.txt
git -C "$checkout" commit --quiet -m "Finish journey work"
git -C "$checkout" push --quiet origin HEAD HEAD:main

(
  cd "$TMP_ROOT"
  run_json new second --repo app --no-sweep >/dev/null
)
mkdir -p "$MXV_ROOT/second/app/target/debug" "$XDG_STATE_HOME/mxv/runs/ghost2"
printf 'second build\n' >"$MXV_ROOT/second/app/target/debug/bin"
printf 'leftover2\n' >"$XDG_STATE_HOME/mxv/runs/ghost2/notes"

all_json="$(run_json clean all --idle 0s --yes)"
assert_py '
import json, sys
doc = json.loads(sys.argv[1])
rows = {row["name"]: row for row in doc["data"]}
assert rows["journey"]["state"] == "archived", f"expected journey archived: {doc}"
assert rows["second"]["state"] == "cleaned", f"expected second cleaned: {doc}"
' "$all_json"
if [ -e "$XDG_STATE_HOME/mxv/runs/ghost2" ]; then
  echo "expected derived orphan swept by mxv clean all" >&2
  exit 1
fi
if [ -e "$MXV_ROOT/second/app/target" ]; then
  echo "expected second/app/target deleted by mxv clean all" >&2
  exit 1
fi

echo "==> 7. Removal (remove + remove --archived)"
run_json remove second --yes >/dev/null
run_json remove --archived journey --yes >/dev/null

live_final="$(run_json list)"
arch_final="$(run_json list --archived)"
assert_py '
import json, sys
live = json.loads(sys.argv[1])["data"]
arch = json.loads(sys.argv[2])["data"]
assert live == [], f"expected no live workspaces: {live}"
assert arch == [], f"expected no archives: {arch}"
' "$live_final" "$arch_final"

echo "==> Release smoke journey passed for mxv $EXPECTED_VERSION"
