#!/usr/bin/env bash
# Code does not point at the team's working papers (the customer, 2026-12-03): they are not in
# the repository, so such a pointer leads a reader nowhere. Docs that are in git
# (docs/development.md, docs/verify.md, docs/installer.md …) may be named.
#
# Looked at: comment lines in every tracked file but docs/, vendor/, *.md and .gitignore
# (Rust `//`, `///`, `//!`, `/* ... */` and `#` in TOML, YAML, shell and data notes). Red:
#   - a file with such a pointer that is not in scripts/internal-doc-refs.allow;
#   - a listed file with more of them than its line allows.
# The list is what was there when the rule came. It only shrinks: a file with fewer pointers
# than its line is named, so the line is lowered or taken out in the same change (named, not
# red: that the line went down is looked at in review).
#
#   bash scripts/internal-doc-refs.sh          the check
#   bash scripts/internal-doc-refs.sh --list   the list as it would be now, to stdout
#   bash scripts/internal-doc-refs.sh --show   every pointer, file:line
set -uo pipefail
cd "$(git rev-parse --show-toplevel)" || exit 2
PAT='^[[:space:]]*(//|/\*|\*|#).*(docs/(tasks|team|design|analysis|architecture)([^A-Za-z0-9_-]|$)|reviews/|HANDOFF|decisions\.md|QUEUE\.md|TEAM\.md)'
ALLOW=scripts/internal-doc-refs.allow
SCOPE=(-- . ':!docs' ':!vendor' ':!*.md' ':!.gitignore' ':!scripts/internal-doc-refs.sh' ":!$ALLOW")
# `git grep` ends with 1 when nothing matches: that is the clean tree, not a failure.
counted() {
    git grep -cE "$PAT" "${SCOPE[@]}"
    [ $? -le 1 ]
}
case "${1:-}" in
    --show) git grep -nE "$PAT" "${SCOPE[@]}"; exit 0 ;;
    --list) counted | tr -d '\r' | awk -F: '{print $2, $1}' | LC_ALL=C sort -k2; exit 0 ;;
    "") ;;
    *) echo "usage: internal-doc-refs.sh [--list|--show]"; exit 2 ;;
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
