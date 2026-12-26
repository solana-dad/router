#!/usr/bin/env bash
# The checks a change must pass, in one command:
#
#   checks/gate.sh
#
# It is the long check: run it once on a change as it will be merged, not after
# every edit (while you work, `cargo test -p <crate>` and `cargo clippy -p <crate>`
# of the crates you touch). A shared machine runs one gate at a time.
#
# Every lane runs, even after one has failed, and the verdict at the bottom
# names each lane that failed: a gate that stops at its first failure hides
# the ones below it. The exit status is non-zero if any lane failed.
#
# With GATE_PART set to one of its parts (`parts`, below) the gate runs that
# part's lanes alone: the pull request's checks run every part at once,
# each on a machine of its own (.github/workflows/checks.yml).
#
# `checks/gate-test.sh` reads this file for the lanes' own functions, to
# make each fail on a workspace made for it: with GATE_LANES_ONLY set the
# file defines them and runs nothing.
set -uo pipefail
if [[ -z ${GATE_LANES_ONLY:-} ]]; then
    cd "$(dirname "$0")/.."
fi

# Each crate of the workspace and the feature sets it is linted and tested
# with, separated by `|`. `-` is no feature at all. A crate missing from this
# table fails the gate.
crates=(
    "dad-api|-"
    "dad-assembler|-"
    "dad-budget|-"
    "dad-cells|-"
    "dad-cold|-"
    "dad-decode|-"
    "dad-frame|-"
    "dad-index|-"
    "dad-ingest|-"
    "dad-metrics|-"
    "dad-modules|-"
    "dad-num|-"
    "dad-program-watch|-"
    "dad-router|-"
    "dad-router-bin|-"
    "dad-search|-|cache"
    "dad-selfcheck|-"
    "dad-service|-"
    "dad-source|-"
    "dad-source-jsonrpc|-"
    "dad-source-replay|-"
    "dad-source-yellowstone|-"
    "dad-store|-"
    "dad-swap-admin|-|cli"
    "dad-testkit|-"
    "dad-token|-|count"
    "dad-tx|-"
    "dad-venue|-"
    "dad-venue-add-decimals|-"
    "dad-venue-aldrin|-"
    "dad-venue-archer|-"
    "dad-venue-bankineco|-"
    "dad-venue-bonkswap|-"
    "dad-venue-boop-fun|-"
    "dad-venue-byreal|-"
    "dad-venue-crema|-"
    "dad-venue-deriverse|-"
    "dad-venue-dexlab|-"
    "dad-venue-dlmm-pro|-"
    "dad-venue-fluxbeam|-"
    "dad-venue-gavel|-"
    "dad-venue-guacswap|-"
    "dad-venue-heaven|-"
    "dad-venue-helium|-"
    "dad-venue-huma|-"
    "dad-venue-hylo-exchange|-"
    "dad-venue-jup-earn|-"
    "dad-venue-juplend|-"
    "dad-venue-m-swap|-"
    "dad-venue-manifest|-"
    "dad-venue-memefun|-"
    "dad-venue-metadao|-"
    "dad-venue-meteora-damm-v1|-"
    "dad-venue-meteora-damm-v2|-"
    "dad-venue-meteora-dbc|-"
    "dad-venue-meteora-dlmm|-"
    "dad-venue-moonit|-"
    "dad-venue-omnipair|-"
    "dad-venue-openbook-v2|-"
    "dad-venue-orca-v1|-"
    "dad-venue-orca-v2|-"
    "dad-venue-orca-whirlpool|-|count"
    "dad-venue-pancakeswap|-"
    "dad-venue-penguin|-"
    "dad-venue-perena|-"
    "dad-venue-pumpfun|-"
    "dad-venue-pumpswap|-"
    "dad-venue-raydium-clmm|-|count"
    "dad-venue-raydium-cpmm|-"
    "dad-venue-raydium-launchlab|-"
    "dad-venue-raydium-v4|-"
    "dad-venue-rise|-"
    "dad-venue-saber|-"
    "dad-venue-sanctum-infinity|-"
    "dad-venue-sanctum-multi|-"
    "dad-venue-sanctum-single|-"
    "dad-venue-sanctum-sols|-"
    "dad-venue-saros|-"
    "dad-venue-saros-dlmm|-"
    "dad-venue-scale-amm|-"
    "dad-venue-sendfun-amm|-"
    "dad-venue-sendfun-launchpad|-"
    "dad-venue-solayer|-"
    "dad-venue-stabble-clmm|-"
    "dad-venue-stabble-stable|-"
    "dad-venue-stabble-weighted|-"
    "dad-venue-stableswap|-"
    "dad-venue-stake-pool|-"
    "dad-venue-stepn|-"
    "dad-venue-template|-"
    "dad-venue-token-swap|-"
    "dad-venue-trends|-"
    "dad-venue-vault-liquid|-"
    "dad-venue-virtuals|-"
    "dad-venue-voltr|-"
    "dad-venue-xorca|-"
    "dad-verify|-"
    "dad-wire|-|alloc|std"
)

# The workspaces beside the main one, the bench and the perf workspace:
# each a folder at the top of the repository, with the list of its
# dependencies in `checks/<folder>-dependencies.txt`. The gate runs the
# lanes of extra_workspaces on each, and holds its crates as it holds the
# others. A workspace missing from this list fails the gate
# (workspaces_are_listed). The change that writes one adds its line.
extras=(
    benchmark
    replay
    seam
)

# The parts of the gate. `part` names the one the lanes after it are of,
# or each of them, for a lane that another part's lanes need; every lane is
# of one at least, and the workflow runs each of them (parts_are_run).
# `quick` is what needs no long build: its verdict comes first.
proofs=3
parts=(quick crates router venues tree perf extras programs)
for ((group = 1; group <= proofs; group++)); do
    parts+=("proofs-$group")
done
part=quick
if [[ -n ${GATE_PART:-} && " ${parts[*]} " != *" $GATE_PART "* ]]; then
    echo "the gate has no part $GATE_PART: ${parts[*]}"
    exit 2
fi

failed=()
lanes=0

# lane <name> <command...>: runs the command, records a failure, goes on. A
# lane of another part than GATE_PART is left to it; one of a part the gate
# does not have would run nowhere, and fails.
lane() {
    local name=$1 of mine=
    shift
    for of in ${part:-none}; do
        if [[ " ${parts[*]} " != *" $of "* ]]; then
            failed+=("$name")
            printf '\n!!! RED: %s: the gate has no part %s\n' "$name" "$of"
            return
        fi
        [[ -n ${GATE_PART:-} && $of != "$GATE_PART" ]] || mine=1
    done
    [[ -n $mine ]] || return 0
    lanes=$((lanes + 1))
    printf '\n=== %s\n' "$name"
    if "$@"; then
        return 0
    fi
    failed+=("$name")
    printf '!!! RED: %s\n' "$name"
}

# The proof of the modules is a workspace of its own: it links a validator's
# runtime, which nothing that ships does. The checks below that take a
# workspace are run on both: with no argument on the repository's own, with
# these on the bench.
bench=(--manifest-path conformance/Cargo.toml)

# What one call costs is a workspace of its own too: it installs an
# allocator that counts, the one crate of the repository with `unsafe`, and
# nothing that ships links it. Its tests hold what each call allocates,
# reads and derives, which is exact. Its times are a machine's and are not
# in the gate: no lane needs a file of budgets.
perf=(--manifest-path perf/Cargo.toml)

# The lints the crates of a workspace are held to, `unsafe` code among
# them: with `-F`, forbidden whatever a crate says, which no attribute of
# its can lift; with `-D`, denied, which an attribute can, for the perf
# workspace, whose allocator allows it. Every other crate there forbids
# it at its roots, and its own lane holds that.
#
#   lints <-F|-D> <what cargo clippy is given...>
lints() {
    local unsafe_code=$1
    shift
    cargo clippy --locked "$@" --all-targets -- -D warnings -D dead_code -D unused \
        "$unsafe_code" unsafe_code
}

# Cargo.lock says what the manifests say: `--locked` fails instead of
# rewriting it.
lock_is_in_sync() {
    cargo metadata --locked --format-version 1 "$@" >/dev/null && echo "Cargo.lock is in sync"
}

# The crates of a workspace, one per line: `name version (path)`.
members() {
    cargo tree --locked --workspace --depth 0 --prefix none "$@" | awk 'NF'
}

# The table above names every crate of the workspace, and nothing else.
table_names_every_crate() {
    local want have
    want=$(members | awk '{print $1}' | sort) || return 1
    have=$(printf '%s\n' "${crates[@]}" | cut -d'|' -f1 | sort)
    if [[ $want != "$have" ]]; then
        echo "the workspace has:  $(echo $want)"
        echo "the gate tests:     $(echo $have)"
        return 1
    fi
    echo "crates: $(echo $have)"
}

# Runs a `cargo test` command and fails if it fails or if it ran no test: a
# command that selects nothing is green and proves nothing.
runs_tests() {
    local out status passed
    out=$(mktemp)
    "$@" 2>&1 | tee "$out"
    status=${PIPESTATUS[0]}
    passed=$(awk '/^test result:/ {n += $4} END {print n + 0}' "$out")
    rm -f "$out"
    echo "tests passed: $passed"
    [[ $status -eq 0 && $passed -gt 0 ]]
}

# The documentation builds with no warning: a link to an item that was
# renamed or removed is a broken promise to whoever reads the page.
docs_build_clean() {
    RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps --all-features "$@"
}

# No crate is linked in two versions. Build scripts and proc macros do not
# count: they are not in what a binary links. With no argument the
# repository's own workspace, with arguments another one.
one_version_of_each_crate() {
    local tree twice
    tree=$(cargo tree --locked --workspace --duplicates --edges normal,no-proc-macro "$@") || return 1
    twice=$(grep -E '^[a-z0-9_-]+ v' <<<"$tree" | awk '{print $1, $2}' | sort -u |
        awk '{print $1}' | uniq -d)
    if [[ -n $twice ]]; then
        echo "linked in two versions: $(echo $twice)"
        echo "Align the versions; do not add an exception for a duplicate of ours."
        return 1
    fi
    echo "no crate is linked in two versions"
}

# The direct dependencies of a workspace are exactly the ones listed in its
# file under checks/: a new one is a decision, and a line that nothing uses
# any more goes away. Every one of them: `--all-features` for a dependency
# that is optional, `--target all` for one of another platform than this
# machine's, and the three kinds of edges for one only a build script or a
# test uses. `--no-dedupe`: a crate of the workspace that another one
# depends on is printed in full only once, under the other, where its own
# dependencies are a level too deep to show.
#
#   dependencies_are_listed <the list> [the workspace]
dependencies_are_listed() {
    local list=$1 own used listed
    shift
    own=$(members "$@" | awk '{print $1}' | sort) || return 1
    used=$(cargo tree --locked --workspace --depth 1 --prefix none --no-dedupe \
        --edges normal,build,dev --all-features --target all "$@" |
        awk 'NF && $1 !~ /^\[/ {print $1}' | sort -u | comm -23 - <(echo "$own")) || return 1
    listed=$(sed -e 's/#.*//' "$list" | awk 'NF {print $1}' | sort -u)
    if [[ $used != "$listed" ]]; then
        echo "used but not listed:  $(comm -23 <(echo "$used") <(echo "$listed") | xargs)"
        echo "listed but not used:  $(comm -13 <(echo "$used") <(echo "$listed") | xargs)"
        return 1
    fi
    echo "direct dependencies: $(echo $used)"
}

# The targets of each crate of a workspace, one per line: the first of its
# kinds, its name, and the file cargo builds it from (`src_path`), as
# `cargo metadata` names them. Each is read from an object of the metadata
# with no object inside it. A target this cannot read, or reads without a
# kind or a name, fails it: every `src_path` cargo names is one of a line
# printed.
#
#   targets [the workspace]
targets() {
    local meta named read=0 target kind name root
    meta=$(cargo metadata --locked --no-deps --format-version 1 "$@") || return 1
    named=$(grep -oE '"src_path":' <<<"$meta" | grep -c .)
    while read -r target; do
        [[ -n $target ]] || continue
        kind=$(grep -oE '"kind":\["[^"]+"' <<<"$target" | cut -d'"' -f4)
        name=$(grep -oE '"name":"[^"]*"' <<<"$target" | head -n 1 | cut -d'"' -f4)
        root=$(grep -oE '"src_path":"[^"]*"' <<<"$target" | cut -d'"' -f4)
        [[ -n $kind && -n $name && -n $root ]] || continue
        read=$((read + 1))
        printf '%s %s %s\n' "$kind" "$name" "$root"
    done <<<"$(grep -oE '\{[^{}]*"src_path":[^{}]*\}' <<<"$meta")"
    if ((read != named)); then
        echo "cargo names $named targets, and this lane read $read of them" >&2
        return 1
    fi
}

# Whether the file $1 says `#![$2(unsafe_code)]`, $2 a level (`forbid`,
# `deny`, `allow`), where a crate's own attributes are: at its top, before
# the first item; or, $2 `doctests`, the line
# `#![doc(test(attr(forbid(unsafe_code))))]` there, which puts the forbid
# on every doctest of the crate. The top is read as the compiler reads it,
# token by token: white space, comments of each kind (block comments
# nested), and the crate's inner attributes, each to its closing bracket,
# with the strings and comments inside it skipped. The first thing that is none of these is the
# first item, and nothing after it is the crate's. The attribute of a
# level may list other lints beside `unsafe_code`; the one of doctests is
# that attribute alone, as other attributes of doctests have lines of
# their own, which add up. One under `cfg_attr` is a condition, and is
# not it. A character literal or a raw string inside an attribute,
# which no root of the repository has, is not read: the reading stops
# there, and the line counts only where it came before.
#
# This is the second line: the clippy lanes forbid `unsafe` code in the
# compiler (`lints`), on what the gate builds. The line in the root holds
# it on every build, with the features and the platforms the gate does not
# build too.
says_at_its_top() {
    awk -v level="$2" '
        { text = text $0 "\n" }
        # From the "/*" at i, past its nested end: the index after it, or
        # 0 where it does not end.
        function past_comment(i,   depth) {
            depth = 0
            while (i <= n) {
                if (substr(text, i, 2) == "/*") { depth++; i += 2 }
                else if (substr(text, i, 2) == "*/") {
                    depth--; i += 2
                    if (depth == 0) return i
                } else i++
            }
            return 0
        }
        # From the quote at i, past the string: the index after it, or 0.
        function past_string(i,   c) {
            for (i++; i <= n; i++) {
                c = substr(text, i, 1)
                if (c == "\\") i++
                else if (c == "\"") return i + 1
            }
            return 0
        }
        # From a "//" at i, past its line: the index after it, or 0.
        function past_line(i,   j) {
            j = index(substr(text, i), "\n")
            return j ? i + j : 0
        }
        # The attribute, its spaces, comments and strings left out, says
        # the level of `unsafe_code`.
        function is_it(a,   inner, k, lints) {
            if (level == "doctests") return a == "doc(test(attr(forbid(unsafe_code))))"
            if (substr(a, 1, length(level) + 1) != level "(" || substr(a, length(a)) != ")")
                return 0
            inner = substr(a, length(level) + 2, length(a) - length(level) - 2)
            for (k = split(inner, lints, ","); k > 0; k--)
                if (lints[k] == "unsafe_code") return 1
            return 0
        }
        END {
            n = length(text); i = 1
            while (i <= n) {
                c = substr(text, i, 1); two = substr(text, i, 2)
                if (c ~ /[ \t\r\n]/) { i++; continue }
                if (two == "//") { if (!(i = past_line(i))) break; continue }
                if (two == "/*") { if (!(i = past_comment(i))) break; continue }
                if (substr(text, i, 3) != "#![") break
                # An inner attribute, to its closing bracket.
                i += 3; depth = 1; attribute = ""
                while (i <= n && depth > 0) {
                    c = substr(text, i, 1); two = substr(text, i, 2)
                    if (two == "//") { if (!(i = past_line(i))) i = n + 1; continue }
                    if (two == "/*") { if (!(i = past_comment(i))) i = n + 1; continue }
                    # A character literal or a raw string: not read.
                    if (c == "\047" || (c == "r" && substr(text, i + 1, 1) ~ /["#]/)) {
                        unread = 1
                        break
                    }
                    if (c == "\"") {
                        if (!(i = past_string(i))) i = n + 1
                        attribute = attribute "\"\""
                        continue
                    }
                    if (c == "[") depth++
                    if (c == "]" && --depth == 0) { i++; break }
                    if (c !~ /[ \t\r\n]/) attribute = attribute c
                    i++
                }
                if (unread || depth > 0) break
                if (is_it(attribute)) found = 1
            }
            exit !found
        }
    ' "$1"
}

# root_says <who> <root> <level>: what the root says, and a failure where
# it does not say `#![<level>(unsafe_code)]` at its top, or the line of
# doctests for the level `doctests` (`says_at_its_top`), or is no file to
# read.
root_says() {
    local who=$1 root=$2 level=$3 line="#![$3(unsafe_code)]"
    [[ $level != doctests ]] || line="#![doc(test(attr(forbid(unsafe_code))))]"
    if [[ ! -f $root ]]; then
        echo "$who: its root is no file this lane can read: ${root:-none}"
        return 1
    fi
    if says_at_its_top "$root" "$level"; then
        echo "$who: ${root#"$PWD"/} says $line"
        return 0
    fi
    echo "$who: $root does not say $line at its top"
    return 1
}

# Every crate of a workspace forbids `unsafe` at each of its roots: its
# library, and every binary it builds. A root is the file cargo builds the
# target from (`targets`): where cargo finds it by itself or where a
# manifest puts it, and not a file in a place cargo looks that a manifest
# leaves out of the build. The line is the crate's own attribute, at the
# top of the root (`says_at_its_top`).
#
# A library's doctests too: a doctest is a crate of its own, which the
# library's forbid does not reach, and `cargo test` builds and runs it.
# So a library's root also says `#![doc(test(attr(forbid(unsafe_code))))]`
# at its top, which puts the forbid on each of its doctests, and nothing in
# a doctest or a module lifts it. But one: `dad-wire`, whose root
# `checks/wire.sha256` pins, may not change a byte for that line. The pin
# holds the doctests of the files it pins, which change on purpose or not
# at all; it pins only the files the program is compiled from, and the
# crate has others (`describe`, `encode`, `pda`). So a library whose root
# the pin lists has no doctest at all: rustdoc, asked to list the crate's
# doctests under every feature, lists none, and a crate it cannot list
# them of fails. One behind a platform the gate does not build for is not
# listed; the line, with a new pin, would hold it too. The pin list is
# `checks/wire.sha256`, or the file after `--pins`; its paths are of the
# folder above its own (`checks/`), as `sha256sum --check` reads them
# there.
#
#   every_crate_forbids_unsafe [--pins <the pin list>] [the workspace]
every_crate_forbids_unsafe() {
    local bad=0 seen=0 list kind name root pins=checks/wire.sha256 top pinned manifest listed
    if [[ ${1:-} == --pins ]]; then
        pins=$2
        shift 2
    fi
    list=$(targets "$@") || return 1
    top=$(cd "$(dirname "$pins")/.." && pwd -P) && pinned=$(awk '{print $2}' "$pins") || {
        echo "this lane cannot read the pin list $pins"
        return 1
    }
    while read -r kind name root; do
        [[ -n $kind ]] || continue
        # A library of any kind or a binary is a root; a test, an example,
        # a bench and a build script are not what ships.
        case $kind in
        lib | rlib | dylib | cdylib | staticlib | proc-macro | bin) ;;
        *) continue ;;
        esac
        seen=$((seen + 1))
        root_says "$name ($kind)" "$root" forbid || bad=1
        [[ $kind != bin ]] || continue
        if ! grep -qxF -- "${root#"$top"/}" <<<"$pinned"; then
            root_says "$name ($kind)" "$root" doctests || bad=1
            continue
        fi
        # The manifest of the pinned library: the first one above its root.
        manifest=${root%/*}
        while [[ $manifest == */* && ! -f $manifest/Cargo.toml ]]; do manifest=${manifest%/*}; done
        if ! listed=$(cargo test --locked --quiet --manifest-path "$manifest/Cargo.toml" --all-features \
            --doc -- --list 2>&1); then
            echo "$name ($kind): pinned, and rustdoc cannot list its doctests"
            echo "$listed" | sed 's/^/    /'
            bad=1
        elif grep -q ': test$' <<<"$listed"; then
            echo "$name ($kind): pinned, and it has doctests, which nothing forbids unsafe code in:"
            grep ': test$' <<<"$listed" | sed 's/^/    /'
            bad=1
        else
            echo "$name ($kind): ${root#"$top"/} is pinned, and the crate has no doctest"
        fi
    done <<<"$list"
    if ((seen == 0)); then
        echo "no crate was looked at"
        return 1
    fi
    return $bad
}

# The files of `dad-wire` that the `swap` program is compiled from. The
# program's identity (`program/build.txt`) holds only while every line of
# code in them stays on its line, so they change on purpose or not at all:
# a change here goes with a new pin in the same commit, and with a rebuild
# of the program and its new identity.
wire_lines_are_pinned() {
    if command -v sha256sum >/dev/null; then
        sha256sum --check --quiet checks/wire.sha256
    else
        shasum -a 256 --check --quiet checks/wire.sha256
    fi && echo "$(grep -c . checks/wire.sha256) files as pinned"
}

# A workspace beside the main one measures the modules as they ship: every
# crate the main workspace links is, under the modules in the other, at the
# same version. The other's tree turns on more features of some of them,
# and so links crates under the modules that the main workspace does not:
# that much of it is not what ships, and the lane says how many.
#
#   locks_agree <the other workspace>
locks_agree() {
    local ours own theirs other more
    ours=$(cargo tree --locked --workspace --edges normal,no-proc-macro --prefix none --no-dedupe |
        awk 'NF {print $1, $2}' | LC_ALL=C sort -u -k1,1 -k2,2) || return 1
    # The crates under each of the repository's own in the other tree: the
    # other workspace's own crates, the perf allocator among them, are not,
    # and neither is anything under them. The perf workspace may have its
    # library and the allocator alone, and the allocator depends on nothing
    # (perf_unsafe_is_the_allocators); the bench has one crate.
    own=$(members "$@" | awk '{print $1}' | paste -sd ' ' -) || return 1
    theirs=$(cargo tree --locked "$@" --edges normal,no-proc-macro --prefix depth --no-dedupe |
        awk -v own=" $own " '{
            depth = $1; sub(/[^0-9].*/, "", depth)
            name = $1; sub(/^[0-9]+/, "", name)
            if (depth == 1) inside = (name ~ /^dad-/ && !index(own, " " name " "))
            if (depth >= 1 && inside) print name, $2
        }' | LC_ALL=C sort -u -k1,1 -k2,2) || return 1
    [[ -n $ours ]] || return 1
    # A workspace that links no crate of the router (the benchmark, which
    # measures a released binary over HTTP) has nothing to agree on.
    if [[ -z $theirs ]]; then
        echo "no crate of the router under the other workspace: nothing to agree on"
        return 0
    fi
    # A crate both link, at another version in the other workspace.
    other=$(LC_ALL=C join <(echo "$ours") <(echo "$theirs") | awk '$2 != $3')
    if [[ -n $other ]]; then
        echo "a crate, the version the main workspace links, the version under a module in the other workspace:"
        echo "$other"
        return 1
    fi
    more=$(LC_ALL=C comm -13 <(echo "$ours" | cut -d' ' -f1 | LC_ALL=C sort -u) \
        <(echo "$theirs" | cut -d' ' -f1 | LC_ALL=C sort -u) | grep -c .)
    echo "$(LC_ALL=C join <(echo "$ours") <(echo "$theirs") | grep -c .) crates at the same version;" \
        "$more more under the modules there, by the features its tree turns on"
}

# The packages `cargo metadata` names, given what it is given: the
# members of a workspace with `--no-deps`, every package of its graph
# without. One line a package, `package <the dependencies its manifest
# declares, of every kind, platform and feature> <the targets it builds>
# <those of them that say they run no doctest> <its procedural macros>
# <its build scripts> <its source: `path` for a package of a path, or
# where cargo says it comes from> <its manifest>`, then a line `root <the
# workspace's folder>`. The JSON is read
# token by token, each string to its closing quote past every escape, and
# a package is the object at the top of the list `packages`, whatever the
# objects inside it hold. Where this cannot read the JSON it fails, and a
# package without its dependencies, its targets, its source or its
# manifest says `?` for it.
#
#   packages <what cargo metadata is given...>
packages() {
    local meta
    meta=$(cargo metadata --locked --format-version 1 "$@") || return 1
    awk '
        { text = text $0 "\n" }
        END {
            n = length(text); d = 0
            for (i = 1; i <= n; i++) {
                c = substr(text, i, 1)
                if (c ~ /[ \t\r\n:]/) continue
                if (c == ",") { keyed[d] = (kind[d] == "{"); continue }
                if (c == "{" || c == "[") {
                    if (kind[d] == "[") items[d]++
                    d++; kind[d] = c; items[d] = 0; keyed[d] = (c == "{")
                    under[d] = (kind[d - 1] == "{") ? key[d - 1] : ""
                    if (d == 3 && under[2] == "packages") {
                        deps = targets = source = manifest = "?"
                        undoc = macros = scripts = 0
                    }
                    continue
                }
                if (c == "}" || c == "]") {
                    if (d < 1 || (c == "}") != (kind[d] == "{")) exit 1
                    if (d == 4 && under[2] == "packages" && under[4] == "dependencies") deps = items[4]
                    if (d == 4 && under[2] == "packages" && under[4] == "targets") targets = items[4]
                    if (d == 3 && under[2] == "packages")
                        print "package", deps, targets, undoc, macros, scripts, source, manifest
                    d--
                    continue
                }
                if (c == "\"") {
                    s = ""
                    for (i++; i <= n; i++) {
                        c = substr(text, i, 1)
                        if (c == "\"") break
                        if (c == "\\") { s = s c; i++; c = substr(text, i, 1) }
                        s = s c
                    }
                    if (i > n) exit 1
                    if (keyed[d]) { key[d] = s; keyed[d] = 0; continue }
                    if (d == 1 && key[1] == "workspace_root") root = s
                    if (d == 3 && under[2] == "packages" && key[3] == "manifest_path") manifest = s
                    if (d == 3 && under[2] == "packages" && key[3] == "source") source = s
                    # A kind of a target.
                    if (d == 6 && under[2] == "packages" && under[4] == "targets" && under[6] == "kind") {
                        if (s == "proc-macro") macros++
                        if (s == "custom-build") scripts++
                    }
                    continue
                }
                # A number, `true`, `false` or `null`, to its end.
                for (j = i; j < n && substr(text, j + 1, 1) !~ /[ \t\r\n,:\]\}]/; j++);
                if (d == 5 && under[2] == "packages" && under[4] == "targets" &&
                    key[5] == "doctest" && substr(text, i, j - i + 1) == "false") undoc++
                if (d == 3 && under[2] == "packages" && key[3] == "source" &&
                    substr(text, i, j - i + 1) == "null") source = "path"
                i = j
            }
            if (d != 0 || root == "") exit 1
            print "root", root
        }
    ' <<<"$meta"
}

# Whether the file $1 brings in no code from elsewhere: every byte of it is
# read as text, its comments and strings with the rest, and it fails on
# - a NUL byte, where a reader of text may stop reading;
# - `include`: `include!`, `include_str!` and `include_bytes!`, and the
#   assembler's `.include`;
# - `asm`: `asm!` and `global_asm!`, whose assembly can bring in the bytes
#   of another file (`.incbin`);
# - `macro`: `macro_rules!`, or a macro of another kind, which could write
#   into a crate that calls it code that crate's lints do not see;
# - `path`: the attribute that reads a module from a file it names;
# - `debugger_visualizer`: the attribute that puts a file it names, of
#   anywhere, into what the crate builds;
# - the word `mod` where it is not `mod`, a name and `{`, with only white
#   space between: a module read from a file of its own (`mod name;`)
#   among them.
# Each is looked for as letters, anywhere: in a comment or a string too,
# with any white space or comment around it. That is stricter than the
# compiler, and is meant to be. A file it cannot read fails it, at each
# reading.
brings_in_nothing() {
    local file=$1 bad=0 word size kept
    if [[ ! -f $file ]] || ! size=$(wc -c <"$file") ||
        ! kept=$(LC_ALL=C tr -d '\000' <"$file" | wc -c); then
        echo "$file is no file this lane can read"
        return 1
    fi
    if ((size != kept)); then
        echo "$file has a NUL byte"
        bad=1
    fi
    for word in include asm macro path debugger_visualizer; do
        LC_ALL=C grep -aqF -- "$word" "$file"
        case $? in
        0)
            echo "$file says $word: $(LC_ALL=C grep -anF -- "$word" "$file" | cut -d: -f1 | head -n 5 | xargs)"
            bad=1
            ;;
        1) ;;
        *)
            echo "$file is no file this lane can read"
            return 1
            ;;
        esac
    done
    LC_ALL=C awk -v file="$file" '
        { text = text $0 "\n" }
        END {
            n = length(text)
            for (i = 1; i <= n - 2; i++) {
                if (substr(text, i, 3) != "mod") continue
                if (i > 1 && substr(text, i - 1, 1) ~ /[A-Za-z0-9_]/) continue
                if (substr(text, i + 3, 1) ~ /[A-Za-z0-9_]/) continue
                if (match(substr(text, i + 3), /^[ \t\r\n\f\v]+[A-Za-z_][A-Za-z0-9_]*[ \t\r\n\f\v]*\{/)) continue
                print file " says mod, and not as mod, a name and {, at line " split(substr(text, 1, i), lines, "\n")
                bad = 1
            }
            exit bad
        }
    ' "$file" || bad=1
    return $bad
}

# `unsafe` code is the counting allocator's and nobody else's, in the perf
# workspace (`perf/`, or the folder $1). The allocator is a crate of its
# own, in `count/`, and every other target of the workspace forbids
# `unsafe` code at its top: a forbid is the lint level that no attribute
# of a crate can lift, written by hand or by one of its macros, in a file
# it brings in, under a condition or by a build. This lane holds the rest:
# - the crates: the workspace has two, its own at its root and the
#   allocator's, and neither is a procedural macro (`packages`);
# - the build: the workspace builds as its crates' attributes say, which
#   refuses an `allow` under a forbid that `--force-warn` lets through;
# - the compiler: on every target of every crate of the workspace, each
#   use of `unsafe` it finds, whatever the attributes over it say
#   (`--force-warn`, which no attribute lifts), is in the allocator's file:
#   each file a diagnostic of the lint names, the macro expansions it came
#   through among them, is `count/src/lib.rs`, compared as a fixed string.
#   And there is one: a cap on every lint (`--cap-lints allow`) silences
#   even `--force-warn`, and fails the lane;
# - the roots: every target of every crate forbids `unsafe` code at its
#   top (`targets`, `root_says`), but the allocator's library, which is
#   its crate's only target and allows it at its top;
# - no doctest but the allocator's: a doctest is a crate of its own, which
#   its library's forbid does not reach and clippy does not build, so
#   every other target says it runs none (`doctest = false`, `packages`);
# - no build script anywhere in the workspace: the code one writes is in
#   no file of the repository;
# - the allocator compiles one file, on every machine: its folder holds
#   its manifest and `src/lib.rs`, regular files, and nothing else; its
#   manifest declares no dependency (`packages`); and its file brings in
#   no code from elsewhere (`brings_in_nothing`).
# The compiler sees only what the gate builds; code behind a condition or
# a feature it does not turn on is held by the forbid wherever it is
# built. The lint does not look into a macro of another crate, under a
# forbid or not, `--force-warn` included: no crate of ours has one, which
# own_crates_are_held holds for the whole repository, with the crates of
# a path the workspace links. A cargo config that could cap the lints of
# someone who builds from `perf/` is no_cargo_config's.
perf_unsafe_is_the_allocators() {
    local dir=${1:-perf} file=count/src/lib.rs bad=0 json found names nameless
    local list pkgs root folder listing what deps built undoc macros scripts source manifest
    local read=0 total=0 crates=0 library=0 allocator=0
    local libraries=0 kind name path
    # As its crates' attributes say: an `allow` under a forbid is refused
    # here, and not under `--force-warn`.
    cargo check --locked --manifest-path "$dir/Cargo.toml" --workspace --all-targets || {
        echo "the perf workspace does not build"
        bad=1
    }
    if ! json=$(cargo clippy --locked --manifest-path "$dir/Cargo.toml" --workspace --all-targets \
        --message-format=json -- --force-warn unsafe_code); then
        echo "the perf workspace does not build with every use of unsafe code a warning"
        bad=1
    elif ! found=$(grep -F '"reason":"compiler-message"' <<<"$json" |
        grep -F '"code":{"code":"unsafe_code"'); then
        echo "the compiler finds no unsafe code in $file, where the allocator's is:" \
            "something silences it, as a cap on every lint would"
        bad=1
    else
        names=$(grep -oE '"file_name":"[^"]*"' <<<"$found" | cut -d'"' -f4 | LC_ALL=C sort -u)
        nameless=$(grep -cvF '"file_name":' <<<"$found")
        if grep -qvxF -- "$file" <<<"$names"; then
            echo "the compiler finds unsafe code outside $file, in:" \
                "$(grep -vxF -- "$file" <<<"$names" | paste -sd ' ' -)"
            bad=1
        fi
        # The lint names a file for each use it finds: a report that names
        # none, which no case can make, fails all the same.
        if ((nameless)); then
            echo "the compiler finds unsafe code in $nameless places it names no file of"
            bad=1
        fi
        if ! grep -qvxF -- "$file" <<<"$names" && ((nameless == 0)); then
            echo "the compiler finds unsafe code in $file alone: $(grep -c . <<<"$found") reports"
        fi
    fi
    list=$(targets --manifest-path "$dir/Cargo.toml") || return 1
    pkgs=$(packages --no-deps --manifest-path "$dir/Cargo.toml") || {
        echo "this lane cannot read the packages of the perf workspace"
        return 1
    }
    root=$(sed -n 's/^root //p' <<<"$pkgs")
    if ! [[ -n $root && $root -ef $dir ]]; then
        echo "the root of the perf workspace is ${root:-nowhere}, and not $dir"
        return 1
    fi
    # The allocator's crate, by its manifest.
    while read -r what deps built undoc macros scripts source manifest; do
        [[ $what == package ]] || continue
        if ! [[ $deps =~ ^[0-9]+$ && $built =~ ^[0-9]+$ && $undoc =~ ^[0-9]+$ &&
            $macros =~ ^[0-9]+$ ]]; then
            echo "this lane cannot read the package of $manifest"
            bad=1
            continue
        fi
        total=$((total + built))
        crates=$((crates + 1))
        # A procedural macro writes code into the crates that call it, and
        # the lint does not look into a macro of another crate.
        if ((macros != 0)); then
            echo "the crate of $manifest is a procedural macro; the perf workspace may have none"
            bad=1
        fi
        if [[ $manifest == "$root/Cargo.toml" ]]; then
            library=$((library + 1))
        fi
        if [[ $manifest != "$root/count/Cargo.toml" ]]; then
            # A doctest is a crate of its own: its library's forbid does
            # not reach it, and clippy does not build it.
            if ((undoc != built)); then
                echo "the crate of $manifest runs the code of its documentation as tests;" \
                    "it may not (\`doctest = false\`)"
                bad=1
            fi
            continue
        fi
        allocator=$((allocator + 1))
        if ((deps != 0)); then
            echo "the allocator's crate declares dependencies ($deps), and may declare none"
            bad=1
        fi
        if ((built != 1)); then
            echo "the allocator's crate builds $built targets, and may build its library alone"
            bad=1
        fi
    done <<<"$pkgs"
    if ((allocator != 1)); then
        echo "no crate of the perf workspace is the allocator's, in $root/count"
        bad=1
    fi
    # Two crates and no other: whatever a third one is, it is not held here.
    if ((crates != 2 || library != 1 || allocator != 1)); then
        echo "the perf workspace has $crates crates, and may have two: its own, at its root," \
            "and the allocator's"
        bad=1
    fi
    while read -r kind name path; do
        [[ -n $kind ]] || continue
        read=$((read + 1))
        if [[ $kind == custom-build ]]; then
            echo "$name: a build script, $path; the perf workspace may have none"
            bad=1
        elif [[ $path == "$root/count/src/lib.rs" ]]; then
            libraries=$((libraries + 1))
            if [[ $kind != lib ]]; then
                echo "$name: the allocator's file is the root of a target of the kind $kind"
                bad=1
            fi
            root_says "the allocator, $name ($kind)" "$path" allow || bad=1
        else
            root_says "$name ($kind)" "$path" forbid || bad=1
        fi
    done <<<"$list"
    if ((libraries != 1)); then
        echo "$libraries targets are built from the allocator's file; its library alone may be"
        bad=1
    fi
    # Two readers of the metadata agree, or one of them misread it: no case
    # can make them disagree, and a disagreement fails all the same.
    if ((read != total)); then
        echo "the packages build $total targets, and this lane read $read of them"
        bad=1
    fi
    folder=$root/count
    listing=$(cd "$folder" 2>/dev/null && find . -mindepth 1 | LC_ALL=C sort)
    if [[ -L $folder || $listing != $'./Cargo.toml\n./src\n./src/lib.rs' ||
        -L $folder/Cargo.toml || ! -f $folder/Cargo.toml || -L $folder/src || ! -d $folder/src ||
        -L $folder/src/lib.rs || ! -f $folder/src/lib.rs ]]; then
        echo "the allocator's folder holds other than its manifest and src/lib.rs, regular files:"
        echo "${listing:-nothing}" | sed 's/^/    /'
        bad=1
    fi
    brings_in_nothing "$folder/src/lib.rs" || bad=1
    return $bad
}

# No cargo config anywhere in the tree (the repository, or the folder $1),
# and no toolchain file but the one at its top. Cargo reads
# `.cargo/config.toml` in the folder it runs in and in each folder above
# it, and rustup reads a toolchain file the same way: one in `perf/`
# applies to whoever builds from there and not to the gate, which runs
# from the top. A config can cap every lint (`--cap-lints allow`, which
# lifts even a forbid) and turn on a condition that builds code the gate
# never sees; a toolchain file can name a compiler of its own. So no
# folder or file named `.cargo`, its letters in any case, at the top
# either, where it would apply to the gate itself. The build output of
# the three workspaces and git's own folder are not looked in: the gate's
# own tests write such folders there.
no_cargo_config() {
    local tree=${1:-.} found
    found=$(cd "$tree" && find . \( -path ./.git -o -path ./target -o -path ./perf/target \
        -o -path ./conformance/target \) -prune -o \( -iname .cargo -o \
        \( -iname rust-toolchain -o -iname rust-toolchain.toml \) ! -path ./rust-toolchain.toml \) \
        -print) || return 1
    if [[ -n $found ]]; then
        echo "cargo config or a toolchain file of its own, in:"
        echo "$found" | sed 's/^/    /'
        return 1
    fi
    echo "no cargo config in the tree; one toolchain file, at its top"
}

# The files git tracks in the tree $1, which is the top of a git checkout,
# each followed by a NUL. It fails where the tree is not the top of a
# checkout, or where git fails.
tracked_files() {
    local top
    if ! top=$(git -C "$1" rev-parse --show-toplevel 2>/dev/null) || ! [[ $top -ef $1 ]]; then
        echo "$1 is not the top of a git checkout" >&2
        return 1
    fi
    git -C "$1" ls-files -z
}

# The repository's own crates are what its lanes hold, and none of them
# writes code into another (the tree is the repository, the top of its
# git checkout, or the folder $1; its workspaces are the manifests after
# it). The lint `unsafe_code` never looks into a macro of another crate,
# at any level, `--force-warn` included: unsafe code that a macro of one
# of our crates writes, into a crate that forbids it or into the crate's
# own tests and binaries, builds and runs, and the compiler says nothing.
# So:
# - no crate of a workspace is a procedural macro or has a build script,
#   which writes code that no file of the tree holds (`packages`);
# - every crate a workspace links, of every feature, kind and platform,
#   is a member of one of the workspaces, whose roots the forbid lanes
#   hold, or comes from the crates.io registry: no crate of a path, in the
#   tree or out of it, escapes them by being left out of every workspace
#   or behind a name a dependency list knows, and none comes from git or
#   from another registry;
# - git tracks no file under a folder named `target`, its letters in any
#   case: build output. A checkout writes it after the sources, so cargo
#   takes a tracked binary as fresh and runs it, in place of what the
#   sources say, while every lane that reads the sources reads the clean
#   ones. Cargo builds in the `target` folder at a workspace's root, and
#   nothing in the tree can move it: the setting that would is a cargo
#   config's, which no_cargo_config refuses; the environment's
#   `CARGO_TARGET_DIR` is the builder's. The rule is the path's, which a
#   change cannot rewrite for itself;
# - and, weaker, git tracks no file the repository's ignore rules (its
#   `.gitignore` files) ignore: a change can write its own rules, and
#   unignore what it adds. A machine's own rules (git's global file,
#   `.git/info/exclude`) are not the repository's, and are not read;
# - no file git tracks says `macro_rules`, `macro_export` or `decl_macro`,
#   none is a link and none is a submodule, another repository's commit
#   whose files no lane reads: none of our crates has a macro. Every
#   tracked file is read as bytes, wherever it is, Rust or not, as
#   `include!` reads any; the gate's own two scripts, which name the
#   words, are not, nor is the dashboard's lock file, where a crate of
#   crates.io is named after one. A file this cannot read fails it. That
#   the compiler reads no other file to build our crates is
#   compiler_reads_tracked_files'.
# `crates/wire/fuzz` is a fourth workspace, for fuzzing on a nightly
# toolchain alone, which the gate never builds: it is given to no lane
# here, and linking it into one of the three is red, as it is a member of
# none of them. Its tracked files are read for the words of a macro like
# every other.
#
#   own_crates_are_held <the tree> <the manifest of each workspace...>
own_crates_are_held() {
    local tree=$1 bad=0 manifest pkgs members="" list entries links modules output ignored found status
    local what deps built undoc macros scripts source file
    local registry=registry+https://github.com/rust-lang/crates.io-index
    shift
    for manifest in "$@"; do
        pkgs=$(packages --no-deps --manifest-path "$manifest") || {
            echo "this lane cannot read the workspace of $manifest"
            return 1
        }
        while read -r what deps built undoc macros scripts source file; do
            [[ $what == package ]] || continue
            members+=$file$'\n'
            if [[ $macros != 0 ]]; then
                echo "$file: a procedural macro"
                bad=1
            fi
            if [[ $scripts != 0 ]]; then
                echo "$file: a build script"
                bad=1
            fi
        done <<<"$pkgs"
    done
    for manifest in "$@"; do
        pkgs=$(packages --all-features --manifest-path "$manifest") || {
            echo "this lane cannot read what $manifest links"
            return 1
        }
        while read -r what deps built undoc macros scripts source file; do
            [[ $what == package && $source != "$registry" ]] || continue
            if [[ $source != path ]]; then
                echo "$manifest links $file, from $source; it may link crates.io's alone"
                bad=1
            elif ! grep -qxF -- "$file" <<<"$members"; then
                echo "$manifest links $file, a crate of a path that is a member of no workspace"
                bad=1
            fi
        done <<<"$pkgs"
    done
    list=$(mktemp) || return 1
    if ! tracked_files "$tree" >"$list" || ! entries=$(git -C "$tree" ls-files -s); then
        rm -f "$list"
        echo "this lane reads the files git tracks, and cannot list them"
        return 1
    fi
    links=$(awk '$1 == "120000"' <<<"$entries")
    modules=$(awk '$1 == "160000"' <<<"$entries")
    output=$(tr '\0' '\n' <"$list" | grep -iE '(^|/)target/')
    if [[ -n $output ]]; then
        echo "git tracks a file under a folder named target, which a build may run in place of the sources:"
        echo "$output" | sed 's/^/    /'
        bad=1
    fi
    if ! ignored=$(git -C "$tree" ls-files -z --cached --ignored --exclude-per-directory=.gitignore |
        tr '\0' '\n'); then
        rm -f "$list"
        echo "this lane reads the files git tracks, and cannot list them"
        return 1
    fi
    if [[ -n $ignored ]]; then
        echo "git tracks a file its ignore rules ignore, which a build may run in place of the sources:"
        echo "$ignored" | sed 's/^/    /'
        bad=1
    fi
    if [[ -n $links ]]; then
        echo "git tracks a link:"
        echo "$links" | sed 's/^/    /'
        bad=1
    fi
    if [[ -n $modules ]]; then
        echo "git tracks a submodule:"
        echo "$modules" | sed 's/^/    /'
        bad=1
    fi
    found=$(cd "$tree" && tr '\0' '\n' <"$list" | grep -vxF -e checks/gate.sh -e checks/gate-test.sh \
        -e dashboard/Cargo.lock |
        tr '\n' '\0' | xargs -0 sh -c 'grep -laE "macro_rules|macro_export|decl_macro" "$@"; [ $? -le 1 ]' sh)
    status=$?
    rm -f "$list"
    if ((status)); then
        echo "this lane cannot read every file git tracks"
        return 1
    fi
    if [[ -n $found ]]; then
        echo "a macro of ours, in:"
        echo "$found" | sed 's/^/    /'
        bad=1
    fi
    if ((bad == 0)); then
        echo "$(grep -c . <<<"$members") crates, each a member of a workspace, and crates.io's;" \
            "no procedural macro, no build script, no macro, no link, no submodule, no build output," \
            "no ignored file"
    fi
    return $bad
}

# Every file the compiler reads to build a crate of ours is a file git
# tracks, in the tree $1 (the repository, the top of its git checkout). A
# `#[path]`, an `include!` or an attribute that names a file can make the
# compiler read one that no lane reads: in build output, in the gate's own
# scratch, untracked, ignored, written by a build or outside the
# repository, and holding a macro or code nobody reviewed. The files are
# the ones the compiler says it read, in the dep-info it writes for each
# target of each crate (`<crate>-<hash>.d`, beside the metadata cargo
# names in its messages), for every crate of a path, ours
# (own_crates_are_held), in each build after $1: what `cargo check` is
# given, its manifest first, as words. A file named there relative to
# nothing is the workspace root's, where the compiler runs. A build that
# fails, a crate of ours without its dep-info, or a reading that fails,
# fails it.
#
#   compiler_reads_tracked_files <the tree> "<manifest> <what cargo check is given...>"...
compiler_reads_tracked_files() {
    local tree=$1 top tracked build json root files rmeta info line path untracked
    local units=0 bad=0
    local -a words
    shift
    top=$(cd "$tree" && pwd -P) || return 1
    tracked=$(tracked_files "$tree" | tr '\0' '\n') || {
        echo "this lane reads the files git tracks, and cannot list them"
        return 1
    }
    files=$(mktemp) || return 1
    for build in "$@"; do
        read -r -a words <<<"$build"
        if ! json=$(cargo check --locked --quiet --manifest-path "${words[0]}" --all-targets \
            --message-format=json "${words[@]:1}") ||
            ! root=$(cargo locate-project --workspace --manifest-path "${words[0]}" \
                --message-format plain); then
            echo "it does not build: $build"
            bad=1
            continue
        fi
        root=${root%/Cargo.toml}
        while IFS= read -r rmeta; do
            units=$((units + 1))
            path=${rmeta##*/}
            path=${path#lib}
            info=${rmeta%/*}/${path%.rmeta}.d
            if [[ $rmeta != *.rmeta || ! -f $info ]]; then
                echo "a crate of ours without its dep-info: ${rmeta:-no metadata}"
                bad=1
                continue
            fi
            while IFS= read -r line; do
                [[ $line == *: && $line != '#'* ]] || continue
                path=${line%:}
                path=${path//\\ / }
                [[ $path == /* ]] || path=$root/$path
                printf '%s\n' "$path" >>"$files"
            done <"$info" || bad=1
        done < <(grep -F '"reason":"compiler-artifact"' <<<"$json" |
            grep -F '"package_id":"path+file://' |
            sed -e 's/.*"filenames":\["\([^"]*\)".*/\1/' -e t -e 's/.*//')
    done
    untracked=$(sort -u "$files" | TOP=$top awk '
        {
            n = split($0, part, "/"); k = 0
            for (i = 1; i <= n; i++) {
                if (part[i] == "" || part[i] == ".") continue
                if (part[i] == "..") { if (k) k--; continue }
                kept[++k] = part[i]
            }
            path = ""
            for (i = 1; i <= k; i++) path = path "/" kept[i]
            top = ENVIRON["TOP"] "/"
            if (substr(path, 1, length(top)) == top) print substr(path, length(top) + 1)
            else print $0
        }' | grep -vxF -f <(printf '%s\n' "$tracked"))
    rm -f "$files"
    if ((units == 0)); then
        echo "the builds name no crate of ours"
        bad=1
    fi
    if [[ -n $untracked ]]; then
        echo "the compiler reads, to build a crate of ours, files git does not track:"
        echo "$untracked" | sed 's/^/    /'
        bad=1
    fi
    if ((bad == 0)); then
        echo "$units targets of our crates built in $# builds: every file the compiler read is tracked"
    fi
    return $bad
}

# Every executable the recorded cases name is held, by its hash. With
# DAD_CONFORMANCE_RPC set to a node's URL they are read from the chain: one
# that is missing is fetched, and a venue that deployed another build
# fails the lane. Without it nothing is read from the network, and a
# missing one fails the lane, as the proofs would. The tool reads the URL
# from the environment itself.
programs_are_held() {
    cargo run --locked --quiet "${bench[@]}" --bin fetch
}

# The `swap` program and the test-only venue its corpus calls, built from
# the source and held to the identity `program/build.txt` gives, then put
# by their hashes among the executables the proofs load: the bench runs
# the source's build of `swap`, not the recorded deploy's.
swap_is_built() {
    local image elf sha dir=${DAD_CONFORMANCE_PROGRAMS:-conformance/programs}
    image=$(program/build.sh) || return 1
    mkdir -p "$dir" || return 1
    for elf in "$image" program/target/swap_stub_venue.so; do
        read -r sha _ < <(sha256sum "$elf") || return 1
        cp -- "$elf" "$dir/$sha.so" || return 1
    done
}

# --- The router's crates: arrows, names, numbers, licence, workspaces ------

# The edges between crates of ours in a workspace, of every feature and
# platform: a line `crate <name> <folder>` for each crate of the
# workspace, and a line `<kind> <name> <folder> <its dependency>
# <its folder>` for each of its direct dependencies that is a crate of a
# path, which is one of ours (own_crates_are_held). The kind is `normal`
# for a dependency or a build dependency, `dev` for a dev-dependency. A
# folder is from the top of the tree $1.
#
#   edges_of_ours <the tree> [the workspace]
edges_of_ours() {
    local top kinds
    top=$(cd "$1" && pwd -P) || return 1
    shift
    for kinds in normal,build dev; do
        cargo tree --locked --workspace --depth 1 --prefix depth --no-dedupe --edges "$kinds" \
            --all-features --target all --format '{p}' "$@" |
            awk -v kind="${kinds%%,*}" -v top="$top/" '
                NF == 0 { next }
                {
                    depth = $0; sub(/[^0-9].*/, "", depth)
                    line = substr($0, length(depth) + 1)
                    name = line; sub(/ .*/, "", name)
                    folder = ""
                    if (match(line, / \(\/.*\)$/)) {
                        folder = substr(line, RSTART + 2, RLENGTH - 3)
                        if (substr(folder, 1, length(top)) == top) folder = substr(folder, length(top) + 1)
                        # A folder this cannot write as one word.
                        if (folder ~ /[ \t]/) folder = "?"
                    }
                    if (depth == 0) {
                        crate = name " " (folder == "" ? "?" : folder)
                        if (kind == "normal") print "crate", crate
                    } else if (depth == 1 && folder != "") print kind, crate, name, folder
                }' || return 1
    done
}

# The direction of dependencies between the crates of ours: every crate of
# a workspace has a line in the arrows file, and each of its dependencies
# that is a crate of ours is one its lines let (`checks/arrows.txt` says
# how it is read). A dependency is let by a line `<crate> -> ...`, and a
# dev-dependency by that or by a line `<crate> dev -> ...`. Each crate
# has a line of its own, without `dev`: a `dev` line alone names none. A
# line names crates by their names or, a word with a slash, by their
# folders from the top of the tree $1, `*` standing for any characters.
# A line that cannot be read fails it. A line of a crate the workspace
# does not have holds nothing yet, and is not one too many: the file
# lists the crates to come.
#
# The bench and the perf workspace are not held here: they are linked by
# nothing, and link what they prove and measure; their lists of
# dependencies hold them.
#
#   arrows_are_listed <the tree> <the arrows> [the workspace]
arrows_are_listed() {
    local tree=$1 arrows=$2 edges
    shift 2
    if [[ ! -f $arrows ]]; then
        echo "no file of arrows: $arrows"
        return 1
    fi
    edges=$(edges_of_ours "$tree" "$@") || {
        echo "this lane cannot read the crates of the workspace"
        return 1
    }
    awk -v arrows="$arrows" '
        function rx(glob,   out, i, c) {
            out = "^"
            for (i = 1; i <= length(glob); i++) {
                c = substr(glob, i, 1)
                if (c == "*") out = out ".*"
                else if (c ~ /[A-Za-z0-9_\/-]/) out = out c
                else out = out "\\" c
            }
            return out "$"
        }
        # The word w names the crate of the name n in the folder f.
        function names(w, n, f) {
            return (index(w, "/") ? f ~ rx(w) : n ~ rx(w))
        }
        function lets(kind, n, f, dn, df,   r, k, words) {
            for (r = 1; r <= rules; r++) {
                if (!names(subject[r], n, f) || (dev[r] && kind != "dev")) continue
                for (k = split(deps[r], words, " "); k > 0; k--)
                    if (names(words[k], dn, df)) return 1
            }
            return 0
        }
        FNR == NR {
            line = $0
            sub(/#.*/, "", line)
            if (line !~ /[^ \t]/) next
            if (split(line, side, "->") != 2) {
                print arrows ", line " FNR ": no arrow, or more than one: " $0
                bad = 1
                next
            }
            n = split(side[1], left, " ")
            if (n < 1 || n > 2 || (n == 2 && left[2] != "dev")) {
                print arrows ", line " FNR ": not `<crate> ->` or `<crate> dev ->`: " $0
                bad = 1
                next
            }
            right = side[2]
            gsub(/,/, " ", right)
            rules++
            subject[rules] = left[1]; dev[rules] = (n == 2); deps[rules] = right
            next
        }
        $1 == "crate" {
            crates++
            for (r = 1; r <= rules; r++) if (!dev[r] && names(subject[r], $2, $3)) break
            if (r > rules) {
                print $2 " (" $3 "): no line of " arrows " names it"
                bad = 1
            }
            next
        }
        {
            edges++
            if (!lets($1, $2, $3, $4, $5)) {
                print $2 ($1 == "dev" ? " dev" : "") " -> " $4 ": no line of " arrows " lets it"
                bad = 1
            }
        }
        END {
            if (!crates) {
                print "no crate was looked at"
                bad = 1
            }
            if (!bad) print crates " crates and " edges + 0 " edges between crates of ours, each one listed"
            exit bad
        }
    ' "$arrows" - <<<"$edges"
}

# A module's names are its own: the words of each module's `Info` (its
# identifier, its name for people, its program's address, and the other
# spellings it accepts but one lower-case word) are in no file git
# tracks outside the module's folder, but those the exemptions let.
# The names are lines of tab-separated fields, a module's folder and its
# words, as `perf`'s tool `names` prints them; the exemptions are lines of
# a path from the top of the tree $1, a file, or a folder ending in `/`,
# then `#` and why. Each word is looked for as it is written, case and
# all, in every file git tracks, text or not. An exemption that lets no
# file that names a module fails it, as a line that nothing uses any more
# goes away; and so do no names at all.
#
#   names_stay_in_their_modules <the tree> <the names> <the exemptions>
names_stay_in_their_modules() {
    local tree=$1 names=$2 exempt=$3 bad=0 modules=0 words=0 found list entries used="" status
    local folder word file entry kept
    local -a fields
    tracked_files "$tree" >/dev/null || return 1
    if ! entries=$(sed -e 's/#.*//' "$exempt" | awk 'NF {print $1}'); then
        echo "this lane cannot read the exemptions, $exempt"
        return 1
    fi
    list=$(mktemp) || return 1
    while IFS=$'\t' read -r -a fields; do
        ((${#fields[@]})) || continue
        folder=${fields[0]}
        modules=$((modules + 1))
        if ((${#fields[@]} < 2)) || [[ $folder != */* ]]; then
            echo "a line of the names that is not a module's folder and its words: ${fields[*]}"
            bad=1
            continue
        fi
        for word in "${fields[@]:1}"; do
            words=$((words + 1))
            git -C "$tree" grep -l -z -F -e "$word" >"$list"
            status=$?
            if ((status > 1)); then
                echo "this lane cannot search the files git tracks for $word"
                bad=1
                continue
            fi
            while IFS= read -r -d '' file; do
                [[ $file != "$folder"/* ]] || continue
                kept=""
                while IFS= read -r entry; do
                    if [[ $file == "$entry" || ($entry == */ && $file == "$entry"*) ]]; then
                        kept=$entry
                        break
                    fi
                done <<<"$entries"
                if [[ -n $kept ]]; then
                    used+=$kept$'\n'
                    continue
                fi
                found=$(LC_ALL=C grep -anF -- "$word" "$tree/$file" | cut -d: -f1 | head -n 5 | xargs)
                echo "$file names $word, of $folder, at lines: $found"
                bad=1
            done <"$list"
        done
    done <"$names"
    rm -f "$list"
    if ((modules == 0)); then
        echo "no module's names to hold"
        bad=1
    fi
    while IFS= read -r entry; do
        [[ -n $entry ]] || continue
        if ! grep -qxF -- "$entry" <<<"$used"; then
            echo "$exempt lets $entry, where no module is named: the line goes"
            bad=1
        fi
    done <<<"$entries"
    if ((bad == 0)); then
        echo "$words names of $modules modules, each in its folder and the $(grep -c . <<<"$entries") places let"
    fi
    return $bad
}

# The names of the modules, from the tool of the perf workspace, held by
# names_stay_in_their_modules in the repository.
module_names_are_their_own() {
    local names status
    names=$(mktemp) || return 1
    cargo run --locked --quiet "${perf[@]}" --bin names >"$names"
    status=$?
    if ((status == 0)); then
        names_stay_in_their_modules . "$names" checks/names-exempt.txt
        status=$?
    else
        echo "the tool names fails"
    fi
    rm -f "$names"
    return $status
}

# The numbers kept for modules outside the repository (`VenueId::PRIVATE`,
# 13 to 127) are written in the folders after the tree $1 alone: the
# contract's, which defines them, and the made-up build that registers a
# module at one. Elsewhere `VenueId` with one of them, as a literal of any
# base, with its separators, its suffix and white space, in parentheses
# or as the field `0` in braces, in any file git tracks but the gate's two
# scripts, which write such lines as cases, fails it. A number computed is
# not read.
#
#   numbers_stay_private <the tree> <the folders, each ending in `/`...>
numbers_stay_private() {
    local tree=$1 list status file folder hits bad=0 read=0
    shift
    tracked_files "$tree" >/dev/null || return 1
    list=$(mktemp) || return 1
    git -C "$tree" grep -l -z -F -e VenueId -- . ':!checks/gate.sh' ':!checks/gate-test.sh' >"$list"
    status=$?
    if ((status > 1)); then
        rm -f "$list"
        echo "this lane cannot search the files git tracks"
        return 1
    fi
    while IFS= read -r -d '' file; do
        for folder in "$@"; do
            [[ $file != "$folder"* ]] || continue 2
        done
        read=$((read + 1))
        hits=$(LC_ALL=C awk -v file="$file" '
            { text = text $0 "\n" }
            function value(lit,   base, v, i, c, d) {
                gsub(/_/, "", lit)
                sub(/u16$/, "", lit)
                base = 10
                if (lit ~ /^0x/) { base = 16; lit = substr(lit, 3) }
                else if (lit ~ /^0o/) { base = 8; lit = substr(lit, 3) }
                else if (lit ~ /^0b/) { base = 2; lit = substr(lit, 3) }
                if (lit == "") return -1
                v = 0
                for (i = 1; i <= length(lit); i++) {
                    c = tolower(substr(lit, i, 1))
                    d = index("0123456789abcdef", c) - 1
                    if (d < 0 || d >= base) return -1
                    v = v * base + d
                }
                return v
            }
            END {
                s = "[ \t\r\n]*"
                lit = "(0[xob])?[0-9A-Fa-f_]+(u16)?"
                call = "VenueId" s "\\(" s lit s ",?" s "\\)"
                field = "VenueId" s "\\{" s "0" s ":" s lit s ",?" s "\\}"
                rest = text; at = 0
                while (match(rest, call "|" field)) {
                    seen = substr(rest, RSTART, RLENGTH)
                    before = substr(text, 1, at + RSTART)
                    at += RSTART + RLENGTH - 1
                    rest = substr(rest, RSTART + RLENGTH)
                    number = seen
                    sub(/^VenueId[ \t\r\n]*[({][ \t\r\n]*(0[ \t\r\n]*:[ \t\r\n]*)?/, "", number)
                    sub(/[ \t\r\n]*,?[ \t\r\n]*[)}]$/, "", number)
                    v = value(number)
                    if (v >= 13 && v <= 127) {
                        gsub(/[ \t\r\n]+/, " ", seen)
                        print file ", line " split(before, lines, "\n") ": " seen
                    }
                }
            }' "$tree/$file") || {
            echo "this lane cannot read $file"
            bad=1
        }
        if [[ -n $hits ]]; then
            echo "$hits"
            bad=1
        fi
    done <"$list"
    rm -f "$list"
    if ((bad == 0)); then
        echo "$read files say VenueId outside $*, and none a number kept for a module outside the repository"
    fi
    return $bad
}

# The SHA-256 of the Apache License 2.0, as
# https://www.apache.org/licenses/LICENSE-2.0.txt gives it.
apache_licence=cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30

# One licence, Apache-2.0, for all the code of the tree $1, the top of a
# git checkout: its file `LICENSE` is the licence's text, to the byte;
# every crate of each workspace after it says `license = "Apache-2.0"`,
# and nothing else; git tracks no other file of a licence, a path one of
# whose parts, or a part of it after `_` or `-`, starts with a licence's
# word (`LICENSE-MIT`, `LICENSES/MIT.txt`, `THIRD-PARTY-LICENSES.txt`,
# `COPYING`, `COPYRIGHT`, `NOTICE`), its letters in any case, but a
# source the gate reads as code (`.rs`, `.toml`, `.sh`, `.py`: a module
# `gap_notice.rs` is not a licence's file); and no file it tracks says a
# licence by its identifier (`SPDX-License-Identifier`, in any case, a
# space before the colon or not) other than Apache-2.0 alone, which only
# white space or a comment's close may follow on its line. The gate's two
# scripts write such lines as cases, and are not read. Code brought from
# another project comes with its own: this is where it shows.
#
#   one_licence <the tree> <the manifest of each workspace...>
one_licence() {
    local tree=$1 bad=0 have manifest list licence crate crates=0 others said
    shift
    if [[ ! -f $tree/LICENSE ]]; then
        echo "no file LICENSE at the top of the tree"
        bad=1
    else
        if command -v sha256sum >/dev/null; then
            have=$(sha256sum <"$tree/LICENSE")
        else
            have=$(shasum -a 256 <"$tree/LICENSE")
        fi
        if [[ ${have%% *} != "$apache_licence" ]]; then
            echo "LICENSE is not the text of the Apache License 2.0: its SHA-256 is ${have%% *}"
            bad=1
        fi
    fi
    for manifest in "$@"; do
        if ! list=$(cargo tree --locked --workspace --depth 0 --prefix none --format '{l}|{p}' \
            --manifest-path "$manifest"); then
            echo "this lane cannot read the crates of $manifest"
            bad=1
            continue
        fi
        while IFS='|' read -r licence crate; do
            [[ -n $crate ]] || continue
            crates=$((crates + 1))
            if [[ $licence != Apache-2.0 ]]; then
                echo "${crate%% *}: its licence is ${licence:-none}, and not Apache-2.0"
                bad=1
            fi
        done <<<"$list"
    done
    if ! others=$(tracked_files "$tree" | tr '\0' '\n'); then
        echo "this lane reads the files git tracks, and cannot list them"
        return 1
    fi
    others=$(grep -iE '(^|[/_-])(licen[cs]es?|copying|copyright|notices?|unlicense)' <<<"$others" |
        grep -viE '\.(rs|toml|sh|py)$' | grep -vxF LICENSE)
    if [[ -n $others ]]; then
        echo "another licence file:"
        echo "$others" | sed 's/^/    /'
        bad=1
    fi
    said=$(git -C "$tree" grep -n -I -i -E 'spdx-license-identifier[[:space:]]*:' -- . ':!checks/gate.sh' \
        ':!checks/gate-test.sh' |
        grep -viE 'spdx-license-identifier[[:space:]]*:[[:space:]]*apache-2\.0[[:space:]]*(\*/|-->)?[[:space:]]*$')
    if [[ -n $said ]]; then
        echo "another licence, by its identifier:"
        echo "$said" | sed 's/^/    /'
        bad=1
    fi
    if ((crates == 0)); then
        echo "no crate was looked at"
        bad=1
    fi
    if ((bad == 0)); then
        echo "LICENSE is the Apache License 2.0, and so are the $crates crates of $# workspaces; no other licence"
    fi
    return $bad
}

# The workspaces of the tree $1 are the ones the gate knows, the manifests
# after it: the workspace cargo finds for every manifest git tracks, as
# `cargo locate-project --workspace` names it (a table `[workspace]`, or
# one written another way), is one of them, and each of them is such a
# workspace. A workspace the gate does not know is built and tested by no
# lane. A manifest whose workspace cargo cannot find fails it.
#
#   workspaces_are_listed <the tree> <the manifest of each workspace...>
workspaces_are_listed() {
    local tree=$1 top files manifest root have="" want missing more bad=0
    shift
    top=$(cd "$tree" && pwd -P) || return 1
    files=$(tracked_files "$tree" | tr '\0' '\n') || {
        echo "this lane reads the files git tracks, and cannot list them"
        return 1
    }
    while IFS= read -r manifest; do
        [[ $manifest == Cargo.toml || $manifest == */Cargo.toml ]] || continue
        if ! root=$(cargo locate-project --workspace --message-format plain \
            --manifest-path "$top/$manifest" 2>&1); then
            echo "cargo finds no workspace for $manifest: $root"
            bad=1
            continue
        fi
        have+=${root#"$top"/}$'\n'
    done <<<"$files"
    have=$(LC_ALL=C sort -u <<<"$have" | awk 'NF')
    want=$(printf '%s\n' "$@" | LC_ALL=C sort -u)
    missing=$(LC_ALL=C comm -13 <(echo "$have") <(echo "$want") | xargs)
    more=$(LC_ALL=C comm -23 <(echo "$have") <(echo "$want") | xargs)
    [[ -z $more ]] || echo "a workspace the gate does not know: $more"
    [[ -z $missing ]] || echo "a workspace the gate knows, and git tracks no manifest of it: $missing"
    if [[ -n $missing || -n $more ]] || ((bad)); then
        return 1
    fi
    echo "workspaces: $(echo $have)"
}

# The workflow $1 runs every part of the gate, and no other: its matrix
# lists them on one line, `part: [quick, ...]`.
#
#   parts_are_run <the workflow>
parts_are_run() {
    local have want
    have=$(sed -nE 's/^ *part: \[(.*)\]$/\1/p' "$1" | tr ',' '\n' | awk 'NF {print $1}' | LC_ALL=C sort)
    want=$(printf '%s\n' "${parts[@]}" | LC_ALL=C sort)
    if [[ $have != "$want" ]]; then
        echo "the gate's parts:   $(echo $want)"
        echo "the workflow runs:  $(echo $have)"
        return 1
    fi
    echo "parts: $(echo $have)"
}

# The bench's tests, in as many groups as the parts that run them: the
# files of `tests/`, as cargo names them, dealt out in turn from the longest
# ones on, which are named here; and with the first group whatever else
# `cargo test` runs, the library's tests, the tools' and the doctests. With
# the proofs that call the test-only venue, which a lane before built: a
# plain `cargo test` leaves them out, as it is not on chain to fetch.
#
#   proofs_of_group <the group, from 1>
long_proofs=(hostile_bytes compute token spot pumpfun pumpswap upgrade)
proofs_of_group() {
    local listed tests name at=0 bad=0
    local -a mine=()
    listed=$(targets "${bench[@]}") || return 1
    tests=$(awk '$1 == "test" {print $2}' <<<"$listed" | LC_ALL=C sort)
    for name in "${long_proofs[@]}"; do
        if ! grep -qxF -- "$name" <<<"$tests"; then
            echo "long_proofs names $name, and the bench has no such test"
            bad=1
        fi
    done
    while read -r name; do
        ((at++ % proofs == $1 - 1)) && mine+=(--test "$name")
    done < <(printf '%s\n' "${long_proofs[@]}" && grep -vxF -f <(printf '%s\n' "${long_proofs[@]}") <<<"$tests")
    if (($1 == 1)); then
        runs_tests cargo test --locked "${bench[@]}" --lib --bins --examples --no-fail-fast \
            -- --include-ignored || bad=1
        cargo test --locked "${bench[@]}" --doc --no-fail-fast -- --include-ignored || bad=1
    fi
    runs_tests cargo test --locked "${bench[@]}" "${mine[@]}" --no-fail-fast \
        -- --include-ignored || bad=1
    return $bad
}

# The lanes of each workspace beside the three, in the folder $2... of the
# tree $1 (`extras`), as the bench's and the perf workspace's: its lock
# file in sync, and agreeing with the main one; format; lint, `unsafe`
# code forbidden; its tests, which fail if they fail or if there is none;
# docs; its dependencies the ones `checks/<folder>-dependencies.txt`
# lists; `unsafe` code forbidden at every root. Each is a lane of its own,
# named after the folder. With no folder it runs none. It fails if one of
# them failed.
#
#   extra_workspaces <the tree> [the folder of each workspace...]
extra_workspaces() {
    local tree=$1 folder part before=${#failed[@]}
    local -a at
    shift
    for folder in "$@"; do
        at=(--manifest-path "$tree/$folder/Cargo.toml")
        part=quick
        lane "$folder: the lock file is in sync" lock_is_in_sync "${at[@]}"
        lane "$folder: the lock file agrees with the main one" locks_agree "${at[@]}"
        lane "$folder: format" cargo fmt "${at[@]}" --all --check
        part=extras
        lane "$folder: lint" lints -F "${at[@]}" --workspace
        lane "$folder: the tests" runs_tests cargo test --locked "${at[@]}" --workspace --no-fail-fast
        lane "$folder: docs" docs_build_clean "${at[@]}"
        part=quick
        lane "$folder: dependencies are the listed ones" \
            dependencies_are_listed "$tree/checks/$folder-dependencies.txt" "${at[@]}"
        lane "$folder: no unsafe code" every_crate_forbids_unsafe "${at[@]}"
    done
    ((${#failed[@]} == before))
}

# Read for its functions: nothing runs.
if [[ -n ${GATE_LANES_ONLY:-} ]]; then
    return 0 2>/dev/null || exit 0
fi

lane "the lock file is in sync" lock_is_in_sync
lane "the gate tests every crate" table_names_every_crate
lane "format" cargo fmt --all --check

for row in "${crates[@]}"; do
    IFS='|' read -r -a cell <<<"$row"
    crate=${cell[0]}
    case $crate in
    dad-router | dad-router-bin | dad-search) part=router ;;
    dad-venue-*) part=venues ;;
    *) part=crates ;;
    esac
    for set in "${cell[@]:1}"; do
        flags=(--no-default-features)
        [[ $set == - ]] || flags+=(--features "$set")
        lane "lint: $crate [$set]" lints -F -p "$crate" "${flags[@]}"
        lane "test: $crate [$set]" runs_tests cargo test --locked -p "$crate" "${flags[@]}" --no-fail-fast
    done
done

part=tree
lane "docs" docs_build_clean
part=quick
lane "one version of each crate" one_version_of_each_crate
lane "dependencies are the listed ones" dependencies_are_listed checks/dependencies.txt
lane "no unsafe code" every_crate_forbids_unsafe
lane "no cargo config in the tree" no_cargo_config
# The manifests of the workspaces the gate builds. The on-chain program
# has its own SBF build and byte-for-byte check instead of host lints.
workspaces=(Cargo.toml conformance/Cargo.toml perf/Cargo.toml program/Cargo.toml)
for extra in ${extras[@]+"${extras[@]}"}; do
    workspaces+=("$extra/Cargo.toml")
done
lane "our crates: members of a workspace, and no macro" own_crates_are_held . "${workspaces[@]}"
# What the compiler reads to build our crates, in each build the gate
# makes of them: each crate under each of its feature sets, the bench and
# the perf workspace.
builds=()
for row in "${crates[@]}"; do
    IFS='|' read -r -a cell <<<"$row"
    for set in "${cell[@]:1}"; do
        build="Cargo.toml -p ${cell[0]} --no-default-features"
        [[ $set == - ]] || build+=" --features $set"
        builds+=("$build")
    done
done
builds+=("conformance/Cargo.toml" "perf/Cargo.toml --workspace")
for extra in ${extras[@]+"${extras[@]}"}; do
    builds+=("$extra/Cargo.toml --workspace")
done
part=tree
lane "what the compiler reads of ours is tracked" compiler_reads_tracked_files . "${builds[@]}"
part=quick
lane "dad-wire: the lines the program is built from" wire_lines_are_pinned
# Every group of the proofs loads the executables this builds.
part="programs ${parts[*]:${#parts[@]}-proofs}"
lane "swap: the source builds its executable" swap_is_built
part=programs
lane "swap: host proofs" runs_tests cargo test --locked --manifest-path program/Cargo.toml
part=quick
lane "swap: format" cargo fmt --manifest-path program/Cargo.toml --all --check
part=programs
lane "swap: lint" lints -A --manifest-path program/Cargo.toml --workspace
# The router's crates, before and after they exist: how they may depend
# on one another, where a module's names and the numbers of private
# modules may be written, their licence, and which workspaces there are.
# The nightly fuzz workspace is built and its dependencies checked by CI,
# separately from the stable workspaces built here. The dashboard is an
# optional program with a check of its own (`dashboard/check.sh`): this gate
# knows it is there, and builds none of it.
part=quick
lane "the arrows between our crates are the listed ones" arrows_are_listed . checks/arrows.txt
lane "a module's names are in its folder" module_names_are_their_own
lane "the numbers of private modules are the contract's" numbers_stay_private . crates/venue/ seam/
lane "one licence" one_licence . "${workspaces[@]}"
lane "the workspaces are the listed ones" \
    workspaces_are_listed . "${workspaces[@]}" crates/wire/fuzz/Cargo.toml dashboard/Cargo.toml
lane "the pull request's checks run every part" parts_are_run .github/workflows/checks.yml
part=tree
lane "the gate's lanes fail when they should" checks/gate-test.sh

# The proofs. No lane holds the bench to one version of each crate: it links
# the runtime's own tree, which is not ours to align.
part=quick
lane "conformance: the lock file is in sync" lock_is_in_sync "${bench[@]}"
lane "conformance: the lock file agrees with the main one" locks_agree "${bench[@]}"
lane "conformance: format" cargo fmt "${bench[@]}" --check
part=programs
lane "conformance: lint" lints -F "${bench[@]}"
lane "conformance: the programs are held" programs_are_held
for ((group = 1; group <= proofs; group++)); do
    part=proofs-$group
    lane "conformance: the proofs, $group of $proofs" proofs_of_group "$group"
done
part=programs
lane "conformance: docs" docs_build_clean "${bench[@]}"
part=quick
lane "conformance: dependencies are the listed ones" \
    dependencies_are_listed checks/conformance-dependencies.txt "${bench[@]}"
lane "conformance: no unsafe code" every_crate_forbids_unsafe "${bench[@]}"

# What one call costs. The counts are the same under both profiles, and
# are held under both: an allocation the optimizer removes, or adds, is a
# count that is one build's only.
lane "perf: the lock file is in sync" lock_is_in_sync "${perf[@]}"
lane "perf: the lock file agrees with the main one" locks_agree "${perf[@]}"
# `--all`: the allocator's crate too, and the crates it measures with it.
lane "perf: format" cargo fmt "${perf[@]}" --all --check
part=perf
lane "perf: lint" lints -D "${perf[@]}"
lane "perf: the counts" runs_tests cargo test --locked "${perf[@]}" --no-fail-fast
lane "perf: the counts, optimized" runs_tests cargo test --locked --release "${perf[@]}" \
    --test counts --test first --no-fail-fast
lane "perf: docs" docs_build_clean "${perf[@]}"
part=quick
lane "perf: one version of each crate" one_version_of_each_crate "${perf[@]}"
lane "perf: dependencies are the listed ones" \
    dependencies_are_listed checks/perf-dependencies.txt "${perf[@]}"
lane "perf: unsafe code is the allocator's alone" perf_unsafe_is_the_allocators

# The workspaces beside the three, each lane named after its folder.
extra_workspaces . ${extras[@]+"${extras[@]}"}

printf '\n'
if ((${#failed[@]})); then
    printf 'RED: %d of %d lanes failed\n' "${#failed[@]}" "$lanes"
    printf '  - %s\n' "${failed[@]}"
    exit 1
fi
printf 'GREEN: %d lanes\n' "$lanes"
