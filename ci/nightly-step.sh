#!/usr/bin/env bash
# One step of the nightly check: runs the command, keeps its output in $NIGHTLY_REPORTS/<n>.log
# and a line «name<TAB>exit code<TAB>seconds<TAB>log» in $NIGHTLY_REPORTS/steps.tsv.
# Command failures belong to the verdict. Recording failures must fail the job.
#   bash ci/nightly-step.sh "<step name>" <command> [args…]
set -euo pipefail
name=$1
shift
dir=${NIGHTLY_REPORTS:?NIGHTLY_REPORTS is the folder of the reports}
mkdir -p "$dir"
table="$dir/steps.tsv"
rows=0
if [[ -f "$table" ]]; then
    rows=$(wc -l < "$table")
fi
n=$((rows + 1))
log="$dir/$n.log"
start=$SECONDS
if "$@" 2>&1 | cat > "$log"; then
    rc=0
else
    status=("${PIPESTATUS[@]}")
    if (( status[1] != 0 )); then
        echo "Cannot record nightly log" >&2
        exit 1
    fi
    rc=${status[0]}
fi
printf '%s\t%s\t%s\t%s\n' "$name" "$rc" "$((SECONDS - start))" "$n.log" >> "$table"
echo "== $name: exit $rc, $((SECONDS - start)) s"
tail -n 40 "$log"
exit 0
