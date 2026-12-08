#!/usr/bin/env nu
# gravity's gate: the workspace, then the venue it talks to.
#
# Why this file exists: `cargo test --workspace` is green on a repo that has
# never once put a frame on a wire. The venue leg — a provider, k10r, prism, a
# real effector node, a code row run on that node, and a page that answers a run
# that stopped on a person — lives in `scripts/smoke-venue.sh`, and until it is
# called from here nothing runs it, so a regression in any hand-off (a tool's
# answer shape, a frame's address, a bundle's id) lands green.
#
# Usage:  nu scripts/gate.nu        (stops at the first failing gate, exit 1)
#
# The smoke builds nothing itself: it wants the four binaries, and says which one
# is missing. Build them where the gate can see them (`cargo build` in each repo)
# before the venue leg can mean anything.

$env.NO_PROXY = "*"

print $"(ansi green_bold)-- gate 1: the workspace(ansi reset)"
^cargo test --workspace
if $env.LAST_EXIT_CODE != 0 {
    error make {msg: "the workspace gate failed"}
}

print $"(ansi green_bold)-- gate 2: clippy, warnings are errors(ansi reset)"
^cargo clippy --workspace --all-targets -- -D warnings
if $env.LAST_EXIT_CODE != 0 {
    error make {msg: "the clippy gate failed"}
}

print $"(ansi green_bold)-- gate 3: the venue, end to end(ansi reset)"
# SMOKE_PAGE=1 is not decoration: without it the renderer leg never runs, and the
# renderer leg is the only witness that a parked run reaches a page and comes
# back. A gate that skips it would pass on a broken page half.
#
# GATE_VENUE=0 skips this gate BY NAME, for a machine that has the workspace but
# not the venue: the smoke wants three binaries (gravity, prism, krystallizer)
# and python3, and CI has neither. Skipping is loud and says what it skipped, so
# a green run never implies the venue ran.
if ($env.GATE_VENUE? | default "1") == "1" {
    $env.SMOKE_PAGE = "1"
    ^bash scripts/smoke-venue.sh
    if $env.LAST_EXIT_CODE != 0 {
        error make {msg: "the venue gate failed"}
    }
} else {
    print "   skipped by GATE_VENUE=0: the venue needs gravity, prism and krystallizer built, and python3"
}

print $"(ansi green_bold)-- all gates passed(ansi reset)"
