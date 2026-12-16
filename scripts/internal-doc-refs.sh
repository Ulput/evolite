#!/usr/bin/env bash
# Code does not point at the team's working papers (the customer, 2026-12-03): they are not in
# the repository, so such a pointer leads a reader nowhere. Docs that are in git
# (docs/development.md, docs/verify.md, docs/installer.md …) may be named.
#
# Looked at: comment lines in every tracked file but docs/, vendor/, *.md and .gitignore
# (Rust `//`, `///`, `//!`, `/* ... */` and `#` in TOML, YAML, shell and data notes). Only a
# comment at the start of a line counts (leading spaces allowed): a code line, a string
# literal, a test fixture and a comment trailing code on the same line are not matched.
# Red:
#   - a file with such a pointer that is not in scripts/internal-doc-refs.allow;
#   - a listed file with more of them than its line allows.
# The list is what was there when the rule came. It only shrinks: a file with fewer pointers
# than its line is named, so the line is lowered or taken out in the same change (named, not
# red: that the line went down is looked at in review).
#
#   bash scripts/internal-doc-refs.sh               the check
#   bash scripts/internal-doc-refs.sh --list        the list as it would be now, to stdout
#   bash scripts/internal-doc-refs.sh --show        every pointer, file:line
#   bash scripts/internal-doc-refs.sh --self-test   the guard's checks in a temporary repository
set -uo pipefail
SELF=$0
case "$SELF" in /*|[A-Za-z]:*) ;; *) SELF=$(pwd)/$SELF ;; esac
cd "$(git rev-parse --show-toplevel)" || exit 2
PAT='^[[:space:]]*(//|/\*|\*|#).*(docs/(tasks|team|design|analysis|architecture)([^A-Za-z0-9_-]|$)|reviews/|HANDOFF|decisions\.md|QUEUE\.md|TEAM\.md)'
ALLOW=scripts/internal-doc-refs.allow
SCOPE=(-- . ':!docs' ':!vendor' ':!*.md' ':!.gitignore' ':!scripts/internal-doc-refs.sh' ":!$ALLOW")
# `git grep` ends with 1 when nothing matches: that is the clean tree, not a failure.
counted() {
    git grep -cE "$PAT" "${SCOPE[@]}"
    [ $? -le 1 ]
}

ST_TMP=
ST_OUT=
BASH_BIN=${BASH:-bash}
cleanup_self_test() {
    if [ -n "$ST_TMP" ]; then rm -rf "$ST_TMP" "$ST_OUT"; fi
}
self_fail() {
    echo "self-test: FAIL: $1" >&2
    if [ -f "$ST_OUT" ]; then sed 's/^/  | /' "$ST_OUT" >&2; fi
    exit 1
}
run_check() {
    ( cd "$ST_TMP" && "$BASH_BIN" "$SELF" "$@" ) > "$ST_OUT" 2>&1
}
expect_code() { # expect_code <exit> <label> [args...]
    local want=$1 label=$2 rc
    shift 2
    run_check "$@"
    rc=$?
    [ "$rc" = "$want" ] || self_fail "$label: expected exit $want, got $rc"
}
expect_output() { # expect_output <extended regex> <label>
    grep -qE -- "$1" "$ST_OUT" || self_fail "$2: output lacks '$1'"
}
self_test() {
    ST_TMP=$(mktemp -d "${TMPDIR:-/tmp}/internal-doc-refs.XXXXXX") || {
        echo "self-test: no temporary directory" >&2
        return 2
    }
    ST_OUT="${ST_TMP}.out"
    trap cleanup_self_test EXIT
    mkdir -p "$ST_TMP/src" "$ST_TMP/docs/tasks" "$ST_TMP/scripts" "$ST_TMP/vendor"
    git -C "$ST_TMP" init -q || return 2
    git -C "$ST_TMP" config core.autocrlf false || return 2
    cat > "$ST_TMP/scripts/internal-doc-refs.allow" <<'EOF'
# self-test list
1 src/listed.rs
2 src/two.rs
2 src/fewer.rs
EOF
    cat > "$ST_TMP/src/clean.rs" <<'EOF'
//! A clean comment about the feature.
// Public docs in git may be named: docs/development.md, docs/verify.md.
const LINK: &str = "docs/tasks/qa/report.md";
const OTHER: &str = "TEAM.md";
fn go() {} // docs/tasks/trailing.md after code is out of scope
EOF
    cat > "$ST_TMP/src/listed.rs" <<'EOF'
// docs/tasks/old.md
EOF
    cat > "$ST_TMP/src/two.rs" <<'EOF'
// HANDOFF
// TEAM.md
EOF
    cat > "$ST_TMP/src/fewer.rs" <<'EOF'
// reviews/first.md
// reviews/second.md
EOF
    printf '%s\n' 'docs/team/TEAM.md|tests: none|' > "$ST_TMP/fixture.txt"
    printf '%s\n' 'path: docs/tasks/qa/' > "$ST_TMP/data.yml"
    printf '%s\n' '// docs/tasks/excluded.txt' > "$ST_TMP/docs/tasks/excluded.txt"
    printf '%s\n' '// docs/tasks/excluded.md' > "$ST_TMP/notes.md"
    printf '%s\n' '// docs/tasks/excluded.rs' > "$ST_TMP/vendor/excluded.rs"
    git -C "$ST_TMP" add -A || return 2

    # Code lines, string literals, fixtures and excluded paths stay green.
    expect_code 0 "clean tree"
    [ ! -s "$ST_OUT" ] || self_fail "clean tree: unexpected output"
    expect_code 0 "--show" --show
    if grep -qE 'clean\.rs|fixture\.txt|data\.yml|excluded' "$ST_OUT"; then
        self_fail "--show: matched a code line, fixture or excluded file"
    fi

    # A new comment line in a file not in the list is red.
    printf '%s\n' '// docs/tasks/new.md' > "$ST_TMP/src/new.rs"
    git -C "$ST_TMP" add -A
    expect_code 1 "new comment"
    expect_output 'error: new: src/new\.rs' "new comment"
    rm -f "$ST_TMP/src/new.rs"
    git -C "$ST_TMP" add -A

    # More pointers than the line allows is red.
    printf '%s\n' '// docs/tasks/old.md' '// reviews/old.md' > "$ST_TMP/src/listed.rs"
    expect_code 1 "more than allowed"
    expect_output 'error: more: src/listed\.rs' "more than allowed"
    printf '%s\n' '// docs/tasks/old.md' > "$ST_TMP/src/listed.rs"

    # Every comment marker and Windows CRLF are read.
    cat > "$ST_TMP/src/markers.rs" <<'EOF'
/// HANDOFF
/* reviews/old.md */
 * TEAM.md
EOF
    printf '%s\n' '# docs/team/rule.md' > "$ST_TMP/tools.sh"
    printf '// docs/tasks/crlf.md\r\n' > "$ST_TMP/src/crlf.rs"
    git -C "$ST_TMP" add -A
    expect_code 1 "comment markers"
    expect_output 'error: new: src/markers\.rs' "comment markers"
    expect_output 'error: new: tools\.sh' "comment markers"
    expect_output 'error: new: src/crlf\.rs' "comment markers"
    rm -f "$ST_TMP/src/markers.rs" "$ST_TMP/tools.sh" "$ST_TMP/src/crlf.rs"
    git -C "$ST_TMP" add -A

    # Fewer and gone are named, not red.
    printf '%s\n' '// no pointer here' > "$ST_TMP/src/listed.rs"
    printf '%s\n' '// reviews/first.md' > "$ST_TMP/src/fewer.rs"
    rm -f "$ST_TMP/src/two.rs"
    git -C "$ST_TMP" add -A
    expect_code 0 "fewer and gone"
    expect_output 'fewer: src/fewer\.rs has 1, the list says 2' "fewer and gone"
    expect_output 'gone: src/listed\.rs has none now' "fewer and gone"
    expect_output 'gone: src/two\.rs has none now' "fewer and gone"

    # An unknown option is a usage error.
    expect_code 2 "unknown option" --bogus
    printf '%s\n' 'self-test: ok'
}

case "${1:-}" in
    --show) git grep -nE "$PAT" "${SCOPE[@]}"; exit 0 ;;
    --list) counted | tr -d '\r' | awk -F: '{print $2, $1}' | LC_ALL=C sort -k2; exit 0 ;;
    --self-test) self_test; exit $? ;;
    "") ;;
    *) echo "usage: internal-doc-refs.sh [--list|--show|--self-test]"; exit 2 ;;
esac
[ -f "$ALLOW" ] || { echo "no $ALLOW"; exit 2; }
counted | tr -d '\r' | awk -F: -v allow="$ALLOW" '
    BEGIN {
        while ((getline line < allow) > 0) {
            sub(/\r$/, "", line)
            if (line ~ /^#/ || line == "") continue
            n = line; sub(/ .*/, "", n); f = line; sub(/^[0-9]+ /, "", f)
            may[f] = n + 0
        }
    }
    {
        seen[$1] = 1
        if (!($1 in may)) { printf "error: new: %s has %d pointer(s) at working papers\n", $1, $2; red = 1 }
        else if ($2 > may[$1]) { printf "error: more: %s has %d, the list allows %d\n", $1, $2, may[$1]; red = 1 }
        else if ($2 < may[$1]) { printf "fewer: %s has %d, the list says %d: lower its line\n", $1, $2, may[$1] }
    }
    END {
        for (f in may) if (!(f in seen)) printf "gone: %s has none now: take its line out\n", f
        if (red) {
            print "Say what the code does and why in the comment itself; see them: bash scripts/internal-doc-refs.sh --show"
            exit 1
        }
    }'
