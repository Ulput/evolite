#!/usr/bin/env bash
# One step of the nightly check: runs the command, keeps its output in $NIGHTLY_REPORTS/<n>.log
# and a line «name<TAB>exit code<TAB>seconds<TAB>log» in $NIGHTLY_REPORTS/steps.tsv. It never
# fails itself: every step runs, and the verdict job reads the lines and decides.
#   bash ci/nightly-step.sh "<step name>" <command> [args…]
set -u
name=$1
shift
dir=${NIGHTLY_REPORTS:?NIGHTLY_REPORTS is the folder of the reports}
mkdir -p "$dir"
touch "$dir/steps.tsv"
n=$(($(wc -l < "$dir/steps.tsv") + 1))
log="$dir/$n.log"
start=$SECONDS
"$@" > "$log" 2>&1
rc=$?
printf '%s\t%s\t%s\t%s\n' "$name" "$rc" "$((SECONDS - start))" "$n.log" >> "$dir/steps.tsv"
echo "== $name: exit $rc, $((SECONDS - start)) s"
tail -n 40 "$log"
exit 0
