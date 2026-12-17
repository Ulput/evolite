#!/usr/bin/perl
# dup-keys.pl <file.json>...: lists top-level keys that appear twice in a JSON catalog.
# Plural forms ("one", "other", ...) live in objects nested under a key and are not top level.
# A duplicate parses and passes every test, but one of the two values is silently lost.
# Exit 1 if any is found.
use strict; use warnings;
my $bad = 0;
for my $f (@ARGV) {
    open my $h, '<:raw', $f or die "$f: $!";
    my %seen; my $depth = 0;
    while (my $line = <$h>) {
        if ($depth == 1 && $line =~ /^\s*("(?:[^"\\]|\\.)*")\s*:/) {
            if ($seen{$1}++) { print "$f: duplicate key $1\n"; $bad = 1; }
        }
        (my $bare = $line) =~ s/"(?:[^"\\]|\\.)*"//g;
        $depth += () = $bare =~ /[{\[]/g;
        $depth -= () = $bare =~ /[}\]]/g;
    }
    close $h;
}
exit $bad;
