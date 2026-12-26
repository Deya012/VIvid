#!/bin/bash
# The VICTORY_* variables of a run reach its tester report, without a game or Cargo.
# Run: /bin/bash tools/macos/tests/run-settings.sh
set -euo pipefail
scripts=$(cd "$(dirname "$0")/.." && pwd)
root=$(mktemp -d "${TMPDIR:-/tmp}/run settings.XXXXXX")
root=$(cd "$root" && pwd -P)
trap 'rm -rf "$root"' EXIT
fail() { echo "FAIL: $*" >&2; cat "$root/output" >&2; exit 1; }

for name in $(compgen -e VICTORY_ || true); do unset "$name"; done
export HOME="$root/home"
repo="$root/repo"
mkdir -p "$HOME" "$repo/tools/macos"
cp "$scripts/"*.sh "$repo/tools/macos/"
printf '#!/bin/bash\necho "2026-01-01T00:00:00.000000Z  INFO victory: started"\n' > "$root/victory"
chmod +x "$root/victory"
printf 'default_console() { echo series-s; }\nnative_binary() { echo "%s"; }\n' "$root/victory" > "$repo/tools/macos/native-binary.sh"
printf 'not a game\n' > "$root/input.txt"

run() {
  rm -rf "$repo/runs"
  env "$@" /bin/bash "$repo/tools/macos/run-native.sh" "$root/input.txt" > "$root/output" 2>&1 || fail "the run exited $?"
}
report() { /bin/bash "$repo/tools/macos/tester-report.sh" > "$root/output" 2>&1 || fail "the report exited $?"; }
has() { grep -Fx -- "$1" "$root/output" >/dev/null || fail "missing: $1"; }
lacks() { if grep -F -- "$1" "$root/output" >/dev/null; then fail "unexpected: $1"; fi; }

# Set for the run only, as in `VICTORY_X=1 run-native.sh ...`; the report is made from another shell.
run VICTORY_AMBIENT=0 VICTORY_DUMP_REFUSED="$HOME/refused dxil" VICTORY_PEEK=$'rdi+0,\nrdi+8'
VICTORY_LATER=1 report
has 'VICTORY_* variables of the run: VICTORY_AMBIENT=0'
has 'VICTORY_DUMP_REFUSED=<home>/refused dxil'
has 'VICTORY_PEEK=rdi+0, rdi+8'
lacks VICTORY_LATER
# run-native.sh's own defaults are not the tester's settings.
lacks VICTORY_GUESS_GRAPHICS
# A setting is not a finding: "refused" in a value is not dropped work.
/bin/bash "$repo/tools/macos/run-summary.sh" > "$root/output" 2>&1 || fail "the summary exited $?"
lacks 'refused dxil'

run VICTORY_AMBIENT=
report
has 'VICTORY_* variables of the run: VICTORY_AMBIENT='

run -u VICTORY_AMBIENT
VICTORY_LATER=1 report
has 'VICTORY_* variables of the run: none'
echo "run settings: ok"
