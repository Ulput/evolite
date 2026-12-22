#!/bin/bash
# ui-tests-for.sh [BASE] | --files FILE... | --self-test
#
# Which UI tests the changes since BASE (default: dev) need, by crates/evolite-ui/ui-tests.map.
# Run from the root of a worktree. The changes are those of `git diff BASE...` and the working
# tree, untracked files included. Prints:
#   tests: none | all | <nextest filter expression>
#   sweep: none | screens=<Screen,…|*> langs=<lang,…|*>      (one or two lines)
#   also: <package>                                          (evolite-setup: its own UI tests)
#   note: <…>                                                (when something is worth knowing)
# A `sweep:` line runs the ignored word sweep (`no_preset_cuts_or_overlaps_words_<lang>`) with
# EVOLITE_SWEEP_SCREENS set to its screens (unset for `*`) and a filter on its languages; see
# --commands. The full check runs everything and does not use this script.
#
#   --files FILE...  the changed files given, instead of git (for the self-test and by hand); the
#                    files run up to the next option
#   --commands       print the cargo commands instead of the lines above; with JOBS set, they
#                    build and test with that many jobs (`JOBS=2` in a LIGHT window)
#   --explain        print, to stderr, the line of the map that each file matched
#   --self-test      check the selection on fixed cases; exit 1 on a wrong one
set -u
cd "$(git rev-parse --show-toplevel)" || exit 2
MAP=crates/evolite-ui/ui-tests.map
[ -f "$MAP" ] || { echo "no $MAP here" >&2; exit 2; }
# The languages that have a word sweep (smallest_window.rs); a catalog of another changes no sweep.
SWEPT="en ru de uk ar"

select_for() { # files on stdin -> the lines
  EXPLAIN=${EXPLAIN:-0} SWEPT="$SWEPT" perl -e '
    my ($map) = @ARGV; open my $m, "<", $map or die "$map: $!";
    my (@rules, %tests);
    while (<$m>) {
      s/\r?\n$//; next if /^\s*(#|$)/;
      my ($kind, $what, @screens) = split " ";
      # `+` parts the own screens of a line from those of the files that use its code: both count.
      @screens = grep { $_ ne "+" } @screens;
      if ($kind eq "path") {
        (my $re = quotemeta $what) =~ s/\\\*/.*/g;
        push @rules, [qr/^$re$/, \@screens, $_];
      } elsif ($kind eq "test") { $tests{$what} = \@screens }
      else { die "$map: what is «$kind»: $_\n" }
    }
    my (%screens, %langs, %changed_tests, $all, $catalog, @notes, %also);
    # These mapped modules also expose helpers to sibling tests. Unmapped helpers (kit, mod,
    # map) and unknown paths already take the broad app/* rule.
    my %shared_test = map { $_ => 1 } qw(coins dialog_scroll identity_picker paid_once smallest_window spoken_words);
    my %swept = map { $_ => 1 } split " ", $ENV{SWEPT};
    while (my $f = <STDIN>) {
      $f =~ s/\r?\n$//; next if $f eq "";
      if ($f =~ m{^crates/evolite-ui/src/(?:screens/send/(?:mod|confirm)\.rs|app/ui_tests/credit_retry\.rs)$}
          || $f =~ m{^crates/evolite-core/src/real/(?:ops/identity(?:\.rs|/credit_(?:intent|request)(?:\.rs|/))|(?:held|sent)\.rs)}
          || $f =~ m{^crates/evolite-chain/src/(?:platform/outcome\.rs|spv/chain/(?:mod|identity_transfer_status)\.rs)$}
          || $f eq "crates/evolite-local/src/history/journal.rs") {
        $also{"credit-retry"} = 1;
      }
      if ($f =~ m{^crates/evolite-ui/src/app/ui_tests/(\w+)\.rs$}
          && exists $tests{$1} && !$shared_test{$1}) {
        $changed_tests{$1} = 1;
        print STDERR "$f -> test $1\n" if $ENV{EXPLAIN};
        next;
      }
      if ($f =~ m{^crates/evolite-ui/locales/([A-Za-z-]+)\.json$} && $1 ne "_keys" && $1 ne "languages") {
        $catalog = 1;
        if ($swept{$1}) { $langs{$1} = 1 } else { push @notes, "$1.json: no word sweep in that language" }
        $langs{en} = 1 if $1 eq "en";
        print STDERR "$f -> locale $1\n" if $ENV{EXPLAIN};
        next;
      }
      # The installer draws its own screens and has its own tests; the map does not cover it.
      if ($f =~ m{^crates/evolite-setup/}) {
        $also{"evolite-setup"} = 1;
        print STDERR "$f -> also evolite-setup\n" if $ENV{EXPLAIN};
        next;
      }
      my ($rule) = grep { $f =~ $_->[0] } @rules;
      my @s = $rule ? @{$rule->[1]}
            : $f =~ m{^crates/evolite-ui(-kit)?/} ? ("*") : ();
      print STDERR "$f -> ", ($rule ? $rule->[2] : @s ? "(evolite-ui, no line: *)" : "(no screen)"), "\n" if $ENV{EXPLAIN};
      for (@s) { if ($_ eq "*") { $all = 1 } else { $screens{$_} = 1 } }
    }
    my $any = $all || %screens || %langs;
    if ($all || ($catalog && %changed_tests) || (%langs && !%screens)) { print "tests: all\n" }
    elsif (%screens || %changed_tests) {
      my @mods = sort grep { my $t = $tests{$_};
        $changed_tests{$_} || (%screens && grep { $_ eq "*" || $screens{$_} } @$t) } keys %tests;
      # On test edits check helper uniqueness, map coverage and the guards in ui_tests/mod.rs.
      push @mods, "kit" if %changed_tests;
      @mods = sort (@mods, qw(app_access map));
      my $subtree = %changed_tests ? "^app::ui_tests::[^:]+::" : "^app::ui_tests::";
      my $ui = "package(evolite-ui) and (not test(/$subtree/)"
        . (@mods ? " or test(/^app::ui_tests::(" . join("|", @mods) . ")::/)" : "") . ")";
      print "tests: $ui\n";
    } else { print "tests: none\n" }
    if ($all) { print "sweep: screens=* langs=*\n" }
    else {
      print "sweep: screens=", join(",", sort keys %screens), " langs=*\n" if %screens;
      print "sweep: screens=* langs=", join(",", sort keys %langs), "\n" if %langs;
      print "sweep: none\n" unless $any;
    }
    print "also: $_\n" for sort keys %also;
    print "note: $_\n" for @notes;
  ' "$MAP"
}

commands() { # the lines on stdin -> cargo commands
  local tests sweep screens langs filter nx=
  [ -n "${JOBS:-}" ] && nx=" --build-jobs $JOBS --test-threads $JOBS"
  while IFS= read -r line; do
    case "$line" in
      "tests: none") echo "# no UI tests";;
      "tests: all") echo "cargo nextest run$nx -p evolite-ui -p evolite-ui-kit --features evolite-ui/dev-tools";;
      "tests: "*) echo "cargo nextest run$nx -p evolite-ui --features evolite-ui/dev-tools -E '${line#tests: }'";;
      "sweep: none") echo "# no word sweep";;
      "also: credit-retry") echo "cargo nextest run$nx -p evolite-ui --features evolite-ui/dev-tools,evolite-ui/credit-test-transport -E 'test(/::credit_retry::/)'";;
      "also: "*) echo "cargo nextest run$nx -p ${line#also: }";;
      "sweep: "*)
        sweep=${line#sweep: }; screens=${sweep%% *}; screens=${screens#screens=}; langs=${sweep##*langs=}
        if [ "$langs" = "*" ]; then filter='test(/^app::ui_tests::smallest_window::no_preset_cuts_or_overlaps_words_/)'
        else filter="test(/^app::ui_tests::smallest_window::no_preset_cuts_or_overlaps_words_(${langs//,/|})\$/)"; fi
        if [ "$screens" = "*" ]; then echo "cargo nextest run$nx -p evolite-ui --features evolite-ui/dev-tools --run-ignored only -E '$filter'"
        else echo "EVOLITE_SWEEP_SCREENS=$screens cargo nextest run$nx -p evolite-ui --features evolite-ui/dev-tools --run-ignored only -E '$filter'"; fi;;
      *) echo "# $line";;
    esac
  done
}

self_test() {
  local bad=0
  # case: files (space-separated) | a line that must be printed | a word that must not be in the output
  while IFS='|' read -r files want deny; do
    out=$(printf '%s\n' $files | select_for)
    if ! grep -qxF -- "$want" <<< "$out"; then echo "WRONG: $files: no «$want» in:"; echo "$out" | sed 's/^/  /'; bad=1; fi
    if [ -n "$deny" ] && grep -qF -- "$deny" <<< "$out"; then echo "WRONG: $files: «$deny» in:"; echo "$out" | sed 's/^/  /'; bad=1; fi
  done <<'EOF'
crates/evolite-ui/src/screens/send/fee.rs|sweep: screens=Activity,Masternodes,Overview,Send langs=*|token_actions
crates/evolite-ui/src/screens/send/fee.rs|sweep: screens=Activity,Masternodes,Overview,Send langs=*|tests: all
crates/evolite-ui/src/screens/tokens/actions.rs|sweep: screens=TokenPage,Tokens,Workshop langs=*|
crates/evolite-core/src/real/ops/identity/credit_request.rs|also: credit-retry|also: evolite-setup
crates/evolite-setup/src/main.rs|also: evolite-setup|
crates/evolite-setup/src/main.rs|tests: none|
crates/evolite-ui-kit/src/components/button.rs|tests: all|
crates/evolite-ui-kit/src/components/button.rs|sweep: screens=* langs=*|
crates/evolite-ui/src/components/mod.rs|tests: all|
crates/evolite-ui/src/app/frame.rs|sweep: screens=* langs=*|
crates/evolite-ui/src/cli.rs|tests: all|
crates/evolite-core/src/real/ops/proposals.rs|tests: none|
crates/evolite-core/src/real/ops/proposals.rs|sweep: none|
crates/evolite-chain/src/spv/chain/mod.rs|tests: none|
crates/evolite-api/src/fee_choice.rs|sweep: screens=Send,Settings langs=*|tests: all
crates/evolite-ui/locales/ar.json|sweep: screens=* langs=ar|langs=*
crates/evolite-ui/locales/ar.json|tests: all|
crates/evolite-ui/locales/es.json|note: es.json: no word sweep in that language|langs=*
docs/team/TEAM.md|tests: none|
crates/evolite-ui/src/app/ui_tests/workshop.rs|sweep: none|tests: all
crates/evolite-ui/src/app/ui_tests/mod.rs|sweep: screens=* langs=*|
crates/evolite-ui/src/app/ui_tests/kit.rs|tests: all|
crates/evolite-ui/src/app/ui_tests/map.rs|tests: all|
crates/evolite-ui/src/app/ui_tests/identity_picker.rs|tests: all|
crates/evolite-ui/src/app/ui_tests/smallest_window.rs|tests: all|
crates/evolite-ui/src/app/ui_tests/new_module.rs|tests: all|
crates/evolite-ui/src/app/ui_tests/workshop.rs crates/evolite-ui/locales/ar.json|tests: all|
crates/evolite-ui/src/app/ui_tests/workshop.rs crates/evolite-ui/locales/ar.json|sweep: screens=* langs=ar|
crates/evolite-ui/src/app/ui_tests/workshop.rs crates/evolite-ui/locales/es.json|tests: all|
EOF
  # Production files select screens. A test file adds its module even if it checks other screens.
  local src=crates/evolite-ui/src shared
  for shared in coins dialog_scroll identity_picker paid_once smallest_window spoken_words; do
    out=$(echo "$src/app/ui_tests/$shared.rs" | select_for)
    grep -qxF 'tests: all' <<< "$out" && grep -qxF 'sweep: screens=* langs=*' <<< "$out" || {
      echo "WRONG: consumers of $shared are missing"; bad=1;
    }
  done
  local workshop_files=("$src"/screens/workshop/{mod.rs,model_page/series_parts.rs,new_collection.rs,new_model.rs})
  out=$(printf '%s\n' "${workshop_files[@]}" "$src/app/ui_tests/workshop.rs" | select_for)
  grep -qxF 'sweep: screens=Collection,Masternodes,Send,Workshop langs=*' <<< "$out" || { echo "WRONG: Workshop sweep"; bad=1; }
  local expected
  expected=$(awk '$1 == "test" {
    for (i = 3; i <= NF; i++) {
      if ($i ~ /^(Workshop|Collection|Masternodes|Send|\*)$/) { print $2; break }
    }
  } END {print "app_access"; print "kit"; print "map"}' "$MAP" | LC_ALL=C sort | paste -sd '|')
  grep -qxF "tests: package(evolite-ui) and (not test(/^app::ui_tests::[^:]+::/) or test(/^app::ui_tests::($expected)::/))" <<< "$out" || {
    echo "WRONG: Workshop test modules differ from the map"; bad=1;
  }
  out=$(printf '%s\n' "${workshop_files[@]}" "$src/app/ui_tests/token_actions.rs" | select_for)
  grep -q '[(|]token_actions[|)]' <<< "$out" || { echo "WRONG: changed test module omitted"; bad=1; }
  out=$(printf '%s\n' "$src/app/ui_tests/workshop.rs" | select_for)
  grep -qF '(app_access|kit|map|workshop)' <<< "$out" || { echo "WRONG: test-only change omits guards"; bad=1; }
  # The send fix runs the send tests and the tests that walk every preset, not the tokens'.
  out=$(echo crates/evolite-ui/src/screens/send/fee.rs | select_for)
  for m in send coins smallest_window tab_sweep app_access map; do
    grep -q "[(|]$m[|)]" <<< "$out" || { echo "WRONG: send/fee.rs: no test module $m"; bad=1; }
  done
  # The tokens fix does not run the send tests, wherever `send` stands in the list.
  out=$(echo crates/evolite-ui/src/screens/tokens/actions.rs | select_for)
  if grep -qE "[(|]send[|)]" <<< "$out"; then echo "WRONG: tokens/actions.rs runs the send tests"; bad=1; fi
  # `--files` takes the files up to the next option.
  out=$(bash "$0" --files crates/evolite-ui/src/screens/send/fee.rs --commands)
  grep -q "^cargo nextest" <<< "$out" || { echo "WRONG: --files … --commands printed no commands"; bad=1; }
  [ "$bad" = 0 ] && echo "ui-tests-for: self-test ok"
  return $bad
}

FILES=; MODE=lines; BASE=dev; EXPLAIN=0
while [ $# -gt 0 ]; do case "$1" in
  --files) shift
    while [ $# -gt 0 ] && [ "${1#--}" = "$1" ]; do FILES="$FILES$1"$'\n'; shift; done;;
  --commands) MODE=commands; shift;;
  --explain) EXPLAIN=1; shift;;
  --self-test) self_test; exit $?;;
  -*) echo "usage: ui-tests-for.sh [BASE] [--commands] [--explain] | --files FILE... | --self-test" >&2; exit 2;;
  *) BASE=$1; shift;;
esac; done
export EXPLAIN
if [ -z "$FILES" ]; then
  git rev-parse -q --verify "$BASE" > /dev/null || { echo "no such base: $BASE" >&2; exit 2; }
  FILES=$( { git diff --name-only "$BASE"...HEAD; git diff --name-only HEAD; git ls-files --others --exclude-standard; } | sort -u)
fi
if [ "$MODE" = commands ]; then printf '%s\n' "$FILES" | select_for | commands
else printf '%s\n' "$FILES" | select_for; fi
