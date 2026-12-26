#!/usr/bin/env bash
# The gate's own lanes, made to fail: a lane that cannot fail holds nothing.
#
#   checks/gate-test.sh
#
# Each case is a small workspace written in a folder of its own outside
# the repository, which is removed at the end: no file a case writes is
# in the tree the gate reads, where a `#[path]` could reach it. A case
# has no dependency outside itself, so nothing is read from the network.
# The lanes are the gate's own functions, read from checks/gate.sh.
set -uo pipefail
cd "$(dirname "$0")/.."
# Every lane, whichever part of the gate runs this script.
unset GATE_PART
GATE_LANES_ONLY=1 source checks/gate.sh

scratch=$(mktemp -d) && scratch=$(cd "$scratch" && pwd -P) || exit 1
trap 'rm -rf "$scratch"' EXIT
# A case's build output is in its own target/, where a case takes some of it
# away: a build directory set for the machine's builds (CARGO_BUILD_BUILD_DIR)
# would keep the dep-info elsewhere, and the lane would still read it.
unset CARGO_BUILD_BUILD_DIR
# The repository's toolchain, for the cases built from their own folders.
cp rust-toolchain.toml "$scratch/" || exit 1
wrong=0

# A crate named $2 in the folder $1, with the manifest lines $3 after its
# [package] table and a library that forbids unsafe code, in itself and
# in its doctests.
crate() {
    mkdir -p "$1/src"
    printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2021"\n%s\n' "$2" "$3" >"$1/Cargo.toml"
    printf '#![forbid(unsafe_code)]\n%s\n' "$doctests" >"$1/src/lib.rs"
}
# The line of a library's root that forbids unsafe code in its doctests.
doctests='#![doc(test(attr(forbid(unsafe_code))))]'

# A workspace in a new folder: one member, `ours`, whose manifest has the
# lines $2, and beside the workspace a crate `extra` that a manifest can
# depend on by its path without making it a member. Prints the workspace.
workspace() {
    local dir=$scratch/$1/workspace
    mkdir -p "$dir"
    printf '[workspace]\nresolver = "2"\nmembers = ["ours"]\n' >"$dir/Cargo.toml"
    crate "$dir/ours" ours "$2"
    crate "$scratch/$1/extra" extra ""
    echo "$dir"
}

# expect pass <what> <command...>: the command succeeds.
# expect <words> <what> <command...>: the command fails, and says the
# words: a lane that fails for another reason has not answered.
expect() {
    local want=$1 what=$2 out status
    shift 2
    out=$("$@" 2>&1)
    status=$?
    if [[ $want == pass ]] && ((status == 0)); then
        echo "as it should: $what passes"
        return 0
    fi
    if [[ $want != pass ]] && ((status != 0)) && grep -qF -- "$want" <<<"$out"; then
        echo "as it should: $what fails ($want)"
        return 0
    fi
    echo "!!! $what: expected ${want/#pass/to pass}"
    echo "$out" | sed 's/^/    /'
    wrong=$((wrong + 1))
}

# The lane as the gate calls it, on the workspace in $1: its lock file is
# written first, as a checkout has it.
listed() {
    local dir=$1
    (cd "$dir" && cargo generate-lockfile --offline) || return 2
    dependencies_are_listed "$dir/listed.txt" --manifest-path "$dir/Cargo.toml"
}
forbids() {
    local dir=$1
    (cd "$dir" && cargo generate-lockfile --offline) || return 2
    every_crate_forbids_unsafe --manifest-path "$dir/Cargo.toml"
}
# The clippy lane, at the level $1 (`-F`, `-D`) of `unsafe_code`.
linted() {
    local level=$1 dir=$2
    (cd "$dir" && cargo generate-lockfile --offline) || return 2
    lints "$level" --manifest-path "$dir/Cargo.toml"
}

# --- the dependencies are the listed ones ---------------------------------

dir=$(workspace no-dependency "")
: >"$dir/listed.txt"
expect pass "no dependency, none listed" listed "$dir"
echo "extra  # a line nothing uses" >"$dir/listed.txt"
expect "listed but not used:  extra" "a line that nothing uses any more" listed "$dir"

# One dependency that is not listed, each way a manifest can have one.
while IFS='|' read -r name lines; do
    dir=$(workspace "$name" "$(printf '%b' "$lines")")
    : >"$dir/listed.txt"
    expect "used but not listed:  extra" "not listed: $name" listed "$dir"
    echo "extra  # why it is here" >"$dir/listed.txt"
    expect pass "listed: $name" listed "$dir"
done <<'CASES'
a-dependency|[dependencies]\nextra = { path = "../../extra" }
a-dev-dependency|[dev-dependencies]\nextra = { path = "../../extra" }
a-build-dependency|[build-dependencies]\nextra = { path = "../../extra" }
an-optional-dependency|[dependencies]\nextra = { path = "../../extra", optional = true }
a-dependency-of-another-platform|[target.'cfg(windows)'.dependencies]\nextra = { path = "../../extra" }
an-optional-dependency-of-another-platform|[target.'cfg(target_os = "none")'.dependencies]\nextra = { path = "../../extra", optional = true }
CASES

# --- no unsafe code ---------------------------------------------------------

dir=$(workspace only-a-library "")
expect pass "a library that forbids unsafe code" forbids "$dir"
printf '//! No such line.\n' >"$dir/ours/src/lib.rs"
expect "does not say #![forbid(unsafe_code)]" "a library that does not" forbids "$dir"

# A binary, each place cargo builds one from; with the line and without.
while IFS='|' read -r name file lines; do
    for says in yes no; do
        dir=$(workspace "$name-$says" "$(printf '%b' "$lines")")
        mkdir -p "$(dirname "$dir/ours/$file")"
        if [[ $says == yes ]]; then
            printf '#![forbid(unsafe_code)]\nfn main() {}\n' >"$dir/ours/$file"
            expect pass "$name, which forbids unsafe code" forbids "$dir"
        else
            printf 'fn main() {}\n' >"$dir/ours/$file"
            expect "does not say #![forbid(unsafe_code)]" "$name, which does not" forbids "$dir"
        fi
    done
done <<'CASES'
a-binary-beside-the-library|src/main.rs|
a-binary-in-src-bin|src/bin/tool.rs|
a-binary-in-a-folder-of-src-bin|src/bin/tool/main.rs|
CASES

# A binary in a place of its own, which a manifest names: the lane reads
# the file cargo builds it from.
for says in yes no; do
    dir=$(workspace "a-binary-elsewhere-$says" "$(printf '[[bin]]\nname = "tool"\npath = "tools/tool.rs"')")
    mkdir -p "$dir/ours/tools"
    if [[ $says == yes ]]; then
        printf '#![forbid(unsafe_code)]\nfn main() {}\n' >"$dir/ours/tools/tool.rs"
        expect pass "a binary in a place of its own, which forbids unsafe code" forbids "$dir"
    else
        printf 'fn main() {}\n' >"$dir/ours/tools/tool.rs"
        expect "does not say #![forbid(unsafe_code)]" \
            "a binary in a place of its own, which does not" forbids "$dir"
    fi
done

# The binary cargo builds is in a place of its own and uses `unsafe`; a
# file in `src/bin/` forbids it, and is built from nothing: the manifest
# turns cargo's own search off. As many roots that forbid it as targets
# built, and the one built is not one of them.
dir=$(workspace a-binary-elsewhere-and-a-stray-one \
    "$(printf 'autobins = false\n\n[[bin]]\nname = "tool"\npath = "tools/tool.rs"')")
mkdir -p "$dir/ours/tools" "$dir/ours/src/bin"
printf 'fn main() {\n    let x = 1u8;\n    let _ = unsafe { *(&x as *const u8) };\n}\n' \
    >"$dir/ours/tools/tool.rs"
printf '#![forbid(unsafe_code)]\nfn main() {}\n' >"$dir/ours/src/bin/old.rs"
expect "does not say #![forbid(unsafe_code)]" \
    "a binary built from a place of its own, beside a stray one that forbids unsafe code" \
    forbids "$dir"

# The same of a library: the one cargo builds is named by the manifest,
# and `src/lib.rs` forbids unsafe code and is built from nothing.
dir=$(workspace a-library-elsewhere "$(printf '[lib]\npath = "lib/ours.rs"')")
mkdir -p "$dir/ours/lib"
printf '//! No such line.\n' >"$dir/ours/lib/ours.rs"
expect "does not say #![forbid(unsafe_code)]" \
    "a library built from a place of its own, beside a stray src/lib.rs that forbids unsafe code" \
    forbids "$dir"

# A file in a place cargo looks, which the manifest leaves out of the
# build, is not a root.
dir=$(workspace a-stray-binary "autobins = false")
mkdir -p "$dir/ours/src/bin"
printf 'fn main() {}\n' >"$dir/ours/src/bin/old.rs"
expect pass "a file in src/bin that is not built, which does not forbid unsafe code" \
    forbids "$dir"

# A binary whose target the lane cannot read from the metadata, a brace in
# the path of its root, and which uses `unsafe`: the lane does not pass
# over it.
dir=$(workspace a-binary-it-cannot-read "$(printf '[[bin]]\nname = "tool"\npath = "tools/{t}.rs"')")
mkdir -p "$dir/ours/tools"
printf 'fn main() {\n    let x = 1u8;\n    let _ = unsafe { *(&x as *const u8) };\n}\n' \
    >"$dir/ours/tools/{t}.rs"
expect "cargo names 2 targets, and this lane read 1 of them" \
    "a binary whose target the lane cannot read" forbids "$dir"

# The line is the crate's own attribute, at the top of its root. Each of
# these roots uses `unsafe` and builds: the words are there, and are not
# the crate's.
while IFS='|' read -r name text; do
    dir=$(workspace "the-line-$name" "")
    printf '%b' "$text" >"$dir/ours/src/lib.rs"
    expect "does not say #![forbid(unsafe_code)]" "the line $name" forbids "$dir"
done <<'CASES'
in-a-block-comment|/*\n#![forbid(unsafe_code)]\n*/\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n
in-a-nested-block-comment|/*\n/* */\n#![forbid(unsafe_code)]\n*/\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n
in-a-doc-comment|//! #![forbid(unsafe_code)]\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n
in-a-module|mod inner {\n#![forbid(unsafe_code)]\n}\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n
in-a-module-after-a-comment|/* */ mod inner {\n#![forbid(unsafe_code)]\n}\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n
in-a-module-after-a-comment-of-two-lines|/*\n*/ mod inner {\n#![forbid(unsafe_code)]\n}\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n
in-a-string|pub const S: &str = "\n#![forbid(unsafe_code)]\n";\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n
in-a-module-between-two-comments|/* */ mod inner { /* */\n#![forbid(unsafe_code)]\n}\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n
in-a-module-after-a-comment-of-two-lines-and-before-one|/*\n*/ mod inner { /* */\n#![forbid(unsafe_code)]\n}\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n
in-a-module-after-an-attribute|#![allow(dead_code)] mod inner {\n#![forbid(unsafe_code)]\n}\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n
in-a-module-after-an-attribute-of-lines|#![cfg_attr(\n    all(),\n    allow(dead_code)\n)] mod inner {\n#![forbid(unsafe_code)]\n}\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n
in-a-module-after-a-bracket-in-a-string|#![doc = "["]\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\nmod inner {\n// ]\n#![forbid(unsafe_code)]\n}\n
in-a-module-after-code-on-the-line-of-an-attribute|#![allow(dead_code)] pub fn g() -> u8 { let x = 1u8; unsafe { *(&x as *const u8) } }\nmod inner {\n#![forbid(unsafe_code)]\n}\n
in-a-module-in-a-macro-after-a-bracket-in-a-string|#![doc = "["]\n\nmacro_rules! items {\n    ($($t:tt)*) => { $($t)* };\n}\n\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n\nitems! {\nmod inner {\n// ]\n#![forbid(unsafe_code)]\n}\n}\n
under-a-condition|#![cfg_attr(all(), forbid(unsafe_code))]\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n
CASES

# The line at the top, after what may come before a crate's attributes:
# comments of each kind, and other attributes, one over several lines.
# The line of doctests comes first, and is read past.
while IFS='|' read -r name text; do
    dir=$(workspace "the-line-$name" "")
    printf '%s\n%b' "$doctests" "$text" >"$dir/ours/src/lib.rs"
    expect pass "the line $name" forbids "$dir"
done <<'CASES'
after-doc-comments-and-attributes|//! A crate.\n//!\n//! Its page.\n\n#![cfg_attr(\n    not(test),\n    no_std\n)]\n#![forbid(unsafe_code)] // why\n\npub fn f() {}\n
after-a-block-comment|/* A notice,\n * /* nested */\n * over lines.\n */\n#![forbid(unsafe_code)]\npub fn f() {}\n
with-a-block-comment-after-it|#![forbid(unsafe_code)] /* why */\npub fn f() {}\n
with-a-block-comment-of-two-lines-after-it|#![forbid(unsafe_code)] /* a\n b */\npub fn f() {}\n
after-a-notice-and-a-line-comment|/* Licence */ // SPDX\n#![forbid(unsafe_code)]\npub fn f() {}\n
after-a-bracket-in-a-string|#![doc = "See [1"]\n#![forbid(unsafe_code)]\npub fn f() {}\n
after-a-bracket-in-a-comment-inside-an-attribute|#![cfg_attr(\n    all(), // see [1\n    allow(dead_code)\n)]\n#![forbid(unsafe_code)]\npub fn f() {}\n
after-an-attribute-that-includes-a-file|#![doc = include_str!("../Cargo.toml")]\n#![forbid(unsafe_code)]\npub fn f() {}\n
after-a-block-doc-comment|/*!\n * A crate.\n */\n#![forbid(unsafe_code)]\npub fn f() {}\n
indented|    #![forbid(unsafe_code)]\npub fn f() {}\n
with-another-lint|#![forbid(unsafe_code, missing_docs)]\n//! x\npub fn f() {}\n
in-lines-that-end-in-a-carriage-return|//! A crate.\r\n#![forbid(unsafe_code)]\r\npub fn f() {}\r\n
CASES

# A library's doctests: each is a crate of its own, which the library's
# forbid does not reach. The line of doctests puts the forbid on every one.
# The tests of a workspace's library documentation, run as the gate's test
# lanes run them.
doc_tests() {
    (cd "$1" && cargo generate-lockfile --offline) || return 2
    runs_tests cargo test --locked --manifest-path "$1/Cargo.toml" --doc
}
unsafe_doc='/// ```\n/// let x = 1u8;\n/// assert_eq!(unsafe { *(&x as *const u8) }, 1);\n/// ```\npub fn f() {}\n'
dir=$(workspace an-unsafe-doctest-and-no-line "")
printf '#![forbid(unsafe_code)]\n\n%b' "$unsafe_doc" >"$dir/ours/src/lib.rs"
expect pass "a doctest with unsafe code, and no line of doctests: it runs" doc_tests "$dir"
expect "does not say #![doc(test(attr(forbid(unsafe_code))))] at its top" \
    "a root without the line of doctests" forbids "$dir"
dir=$(workspace an-unsafe-doctest "")
printf '#![forbid(unsafe_code)]\n%s\n\n%b' "$doctests" "$unsafe_doc" >"$dir/ours/src/lib.rs"
expect pass "a doctest with unsafe code, in the root" forbids "$dir"
expect 'usage of an `unsafe` block' "a doctest with unsafe code, in its test" doc_tests "$dir"
# Nothing in a doctest or a module lifts it.
dir=$(workspace an-unsafe-doctest-that-allows-it "")
printf '#![forbid(unsafe_code)]\n%s\n\n/// ```\n/// #![allow(unsafe_code)]\n/// let x = 1u8;\n/// assert_eq!(unsafe { *(&x as *const u8) }, 1);\n/// ```\npub fn f() {}\n' \
    "$doctests" >"$dir/ours/src/lib.rs"
expect "incompatible with previous forbid" "a doctest that allows unsafe code" doc_tests "$dir"
dir=$(workspace an-unsafe-doctest-of-a-module-that-allows-it "")
printf '#![forbid(unsafe_code)]\n%s\n\npub mod inner {\n    #![doc(test(attr(allow(unsafe_code))))]\n\n%b}\n' \
    "$doctests" "$unsafe_doc" >"$dir/ours/src/lib.rs"
expect "incompatible with previous forbid" "a doctest of a module that allows unsafe code" \
    doc_tests "$dir"
# A doctest without unsafe code runs.
dir=$(workspace a-safe-doctest "")
printf '#![forbid(unsafe_code)]\n%s\n\n/// ```\n/// assert_eq!(ours::f(), 1);\n/// ```\npub fn f() -> u8 {\n    1\n}\n' \
    "$doctests" >"$dir/ours/src/lib.rs"
expect pass "a doctest without unsafe code" doc_tests "$dir"
# A library whose root a pin list names, as `checks/wire.sha256` names
# `dad-wire`'s, which may not change a byte for the line: it has no
# doctest at all, under any of its features, and a crate whose doctests
# cannot be listed fails. The tree's pin list names the root of `ours`.
pinned() {
    local dir=$1 tree=${1%/workspace}
    mkdir -p "$tree/checks"
    printf '%064d  workspace/ours/src/lib.rs\n' 0 >"$tree/checks/wire.sha256"
    (cd "$dir" && cargo generate-lockfile --offline) || return 2
    every_crate_forbids_unsafe --pins "$tree/checks/wire.sha256" --manifest-path "$dir/Cargo.toml"
}
while IFS='|' read -r want name text; do
    dir=$(workspace "a-pinned-root-$name" "$(printf '[features]\nx = []')")
    printf '%b' "$text" >"$dir/ours/src/lib.rs"
    expect "$want" "a pinned root $name" pinned "$dir"
done <<'CASES'
pass|with-no-doctest-and-no-line|#![forbid(unsafe_code)]\n\n/// A block of text is no doctest:\n///\n/// ```text\n/// unsafe\n/// ```\npub fn f() {}\n
pass|with-no-doctest-and-the-line|#![forbid(unsafe_code)]\n#![doc(test(attr(forbid(unsafe_code))))]\npub fn f() {}\n
pinned, and it has doctests|with-a-doctest|#![forbid(unsafe_code)]\n\n/// ```\n/// assert_eq!(1 + 1, 2);\n/// ```\npub fn f() {}\n
pinned, and it has doctests|with-a-doctest-behind-a-feature|#![forbid(unsafe_code)]\n\n#[cfg(feature = "x")]\n/// ```\n/// let x = 1u8;\n/// assert_eq!(unsafe { *(&x as *const u8) }, 1);\n/// ```\npub fn f() {}\n
cannot list its doctests|of-a-crate-that-does-not-build|#![forbid(unsafe_code)]\n\npub fn f() -> u8 {\n
CASES

# The line is that attribute alone, at the top, as the crate's own: not
# under a condition, not beside another attribute of doctests, not in a
# module. Spaces and comments in it are the compiler's, and another line
# of doctests beside it adds up with it.
while IFS='|' read -r want name text; do
    dir=$(workspace "the-line-of-doctests-$name" "")
    printf '#![forbid(unsafe_code)]\n%b\npub fn f() {}\n' "$text" >"$dir/ours/src/lib.rs"
    expect "$want" "the line of doctests $name" forbids "$dir"
done <<'CASES'
does not say #![doc(test(attr(forbid(unsafe_code))))]|under-a-condition|#![cfg_attr(all(), doc(test(attr(forbid(unsafe_code)))))]
does not say #![doc(test(attr(forbid(unsafe_code))))]|beside-another-attribute|#![doc(test(attr(forbid(unsafe_code), deny(warnings))))]
does not say #![doc(test(attr(forbid(unsafe_code))))]|in-a-module|mod inner {\n    #![doc(test(attr(forbid(unsafe_code))))]\n}
does not say #![doc(test(attr(forbid(unsafe_code))))]|of-a-lower-level|#![doc(test(attr(deny(unsafe_code))))]
pass|spaced|#![doc( test( attr( /* why */ forbid( unsafe_code ) ) ) )]
pass|after-another-line-of-doctests|#![doc(test(attr(deny(warnings))))]\n#![doc(test(attr(forbid(unsafe_code))))]
CASES

# The compiler holds it first: the clippy lanes forbid unsafe code (`-F`),
# whatever a root says. The root above whose words a bracket in a string
# and a macro hide from a reader of the text is refused there.
dir=$(workspace unsafe-code-in-the-compiler "")
printf '#![doc = "["]\n\nmacro_rules! items {\n    ($($t:tt)*) => { $($t)* };\n}\n\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n\nitems! {\nmod inner {\n// ]\n#![forbid(unsafe_code)]\n}\n}\n' \
    >"$dir/ours/src/lib.rs"
expect 'usage of an `unsafe` block' "unsafe code, in the compiler" linted -F "$dir"
printf '#![forbid(unsafe_code)]\npub fn f() {}\n' >"$dir/ours/src/lib.rs"
expect pass "no unsafe code, in the compiler" linted -F "$dir"

# What the line holds that the compiler does not: code the gate does not
# build, here behind a feature it does not turn on.
dir=$(workspace unsafe-code-behind-a-feature "$(printf '[features]\nfast = []')")
printf 'pub fn f() {}\n\n#[cfg(feature = "fast")]\npub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/ours/src/lib.rs"
expect pass "unsafe code behind a feature, in the compiler" linted -F "$dir"
expect "does not say #![forbid(unsafe_code)]" "unsafe code behind a feature, in the root" forbids "$dir"

# A character literal or a raw string in an attribute is not read: the
# reading stops there. Two roots written to get past the lanes open with
# one, keep unsafe code behind a feature the gate does not build, and say
# the line in a module after a quote in a comment; the compiler passes
# each, and the text is what refuses it.
while IFS='|' read -r name text; do
    dir=$(workspace "a-root-with-$name" "$(printf '[features]\nx = []')")
    printf '%b' "$text" >"$dir/ours/src/lib.rs"
    expect pass "a root with $name and unsafe code behind a feature, in the compiler" \
        linted -F "$dir"
    expect "does not say #![forbid(unsafe_code)]" \
        "a root with $name and unsafe code behind a feature, in the root" forbids "$dir"
done <<'CASES'
a-raw-string-in-an-attribute|#![doc = r"\\"]\n\n#[cfg(feature = "x")]\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n\nmod inner {\n    // "]\n    #![forbid(unsafe_code)]\n}\n
a-character-literal-in-an-attribute|#![doc = concat!('"')]\n\n#[cfg(feature = "x")]\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n\nmod inner {\n    // "]\n    #![forbid(unsafe_code)]\n}\n
CASES

# --- unsafe code is the allocator's alone ----------------------------------

# A workspace like the perf one, in a folder `perf` of its own: a library,
# `perfish`, that forbids unsafe code, runs no doctest and gives the
# allocator's crate as its module `count`, with the manifest lines $2
# after its [workspace] table; and the allocator's crate, `perfish-count`
# in `count/`, of one file that allows unsafe code and uses it. Prints the
# folder.
perfish() {
    local dir=$scratch/$1/perf
    mkdir -p "$dir/src" "$dir/count/src"
    printf '[package]\nname = "perfish"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nperfish-count = { path = "count" }\n\n[lib]\ndoctest = false\n\n[workspace]\nmembers = ["count"]\ndefault-members = [".", "count"]\n%s\n' \
        "$2" >"$dir/Cargo.toml"
    printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n' >"$dir/src/lib.rs"
    printf '[package]\nname = "perfish-count"\nversion = "0.1.0"\nedition = "2021"\n' >"$dir/count/Cargo.toml"
    printf '#![allow(unsafe_code)]\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
        >"$dir/count/src/lib.rs"
    echo "$dir"
}
allocators() {
    local dir=$1
    (cd "$dir" && cargo generate-lockfile --offline) || return 2
    perf_unsafe_is_the_allocators "$dir"
}
# The doctests of the library of the workspace in $1, run.
doctested() {
    (cd "$1" && cargo generate-lockfile --offline) || return 2
    cargo test --locked --manifest-path "$1/Cargo.toml" -p perfish --doc
}
# The lane with every lint capped, as RUSTFLAGS or a cargo config can.
capped() {
    RUSTFLAGS="--cap-lints allow" allocators "$1"
}
# The workspace in $1 built as anyone may build it, with the cargo
# arguments that follow: what a case hides from the gate, turned on.
built() {
    local dir=$1
    shift
    (cd "$dir" && cargo generate-lockfile --offline) || return 2
    cargo check --locked --manifest-path "$dir/Cargo.toml" --workspace --all-targets "$@"
}
# The workspace in $1 built from its own folder, where cargo reads a config
# the gate, which runs from the top, does not.
built_from_its_folder() {
    (cd "$1" && cargo generate-lockfile --offline && cargo check --locked --workspace --all-targets)
}
# hidden <what> <folder> <words>: unsafe code behind the feature `x`, as
# behind a platform the gate does not build for. The gate does not build
# it, and the lane passes it: built with the feature, the forbid refuses
# it, and says the words.
hidden() {
    local what=$1 dir=$2 words=$3
    expect pass "$what, the feature off: the gate does not build it" allocators "$dir"
    expect "$words" "$what, built with the feature" built "$dir" --features perfish/x
}
# The library, with a module `other` of its own.
other='#![forbid(unsafe_code)]\npub use perfish_count as count;\npub mod other;\n'
# The same, the module behind the feature `x`.
hid='#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(feature = "x")]\npub mod other;\n'
features=$(printf '[features]\nx = []')

dir=$(perfish the-allocator-alone "")
expect pass "the allocator alone" allocators "$dir"
# Its clippy lane denies unsafe code (`-D`), which the allocator's `allow`
# lifts; forbidding it (`-F`) would refuse that `allow`.
expect pass "the allocator, unsafe code denied" linted -D "$dir"
expect "incompatible with previous forbid" "the allocator, unsafe code forbidden" linted -F "$dir"
# A cap on every lint silences even `--force-warn`: the allocator's own
# unsafe code is not reported, and the lane fails.
expect "the compiler finds no unsafe code in count/src/lib.rs" "every lint capped" capped "$dir"
dir=$(perfish every-lint-capped-over-unsafe-code-elsewhere "")
printf '%b' "$other" >"$dir/src/lib.rs"
printf '#[allow(r#unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/src/other.rs"
expect "the compiler finds no unsafe code in count/src/lib.rs" \
    "every lint capped, over unsafe code outside the allocator" capped "$dir"

# The library does not forbid unsafe code, or only denies it, which an
# `allow` lifts.
dir=$(perfish a-library-that-does-not-forbid-it "")
printf 'pub use perfish_count as count;\n' >"$dir/src/lib.rs"
expect "does not say #![forbid(unsafe_code)]" "a library that does not forbid it" allocators "$dir"
printf '#![deny(unsafe_code)]\npub use perfish_count as count;\n' >"$dir/src/lib.rs"
expect "does not say #![forbid(unsafe_code)]" "a library that only denies it" allocators "$dir"

# The allocator's crate is missing; or it has no library, its file the
# root of a binary.
dir=$(perfish no-allocator "")
rm -r "$dir/count"
printf '[package]\nname = "perfish"\nversion = "0.1.0"\nedition = "2021"\n\n[lib]\ndoctest = false\n\n[workspace]\n' \
    >"$dir/Cargo.toml"
printf '#![forbid(unsafe_code)]\n' >"$dir/src/lib.rs"
expect "no crate of the perf workspace is the allocator's" "a workspace without the allocator's crate" \
    allocators "$dir"
# The perf folder, a member of a workspace above it: the root the
# compiler and the metadata name is not the folder the lane reads.
dir=$(perfish a-member-of-a-workspace-above "")
printf '[package]\nname = "perfish"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nperfish-count = { path = "count" }\n\n[lib]\ndoctest = false\n' \
    >"$dir/Cargo.toml"
printf '[workspace]\nresolver = "2"\nmembers = ["perf", "perf/count"]\n' \
    >"$scratch/a-member-of-a-workspace-above/Cargo.toml"
expect "the root of the perf workspace is $scratch/a-member-of-a-workspace-above, and not" \
    "a perf folder that is a member of a workspace above it" allocators "$dir"
dir=$(perfish an-allocator-with-no-library "")
printf '[package]\nname = "perfish"\nversion = "0.1.0"\nedition = "2021"\n\n[lib]\ndoctest = false\n\n[workspace]\nmembers = ["count"]\n' \
    >"$dir/Cargo.toml"
printf '#![forbid(unsafe_code)]\n' >"$dir/src/lib.rs"
printf 'autolib = false\n\n[[bin]]\nname = "count"\npath = "src/lib.rs"\n' >>"$dir/count/Cargo.toml"
printf 'fn main() {\n    let _ = f();\n}\n' >>"$dir/count/src/lib.rs"
expect "the allocator's file is the root of a target of the kind bin" \
    "an allocator's crate with no library, its file a binary's root" allocators "$dir"
# A workspace with no library of its own beside the allocator's crate,
# its binary the allocator's user. The old layout held the allocator to be
# the one library; this one, to be its crate's.
dir=$(perfish no-library-of-its-own "")
printf '[package]\nname = "perfish"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nperfish-count = { path = "count" }\n\n[workspace]\nmembers = ["count"]\n' \
    >"$dir/Cargo.toml"
rm "$dir/src/lib.rs"
printf '#![forbid(unsafe_code)]\nfn main() {\n    let _ = perfish_count::f();\n}\n' >"$dir/src/main.rs"
expect pass "a workspace with no library beside the allocator's" allocators "$dir"

# Another file of the library allows unsafe code, or expects it: under the
# forbid neither builds.
dir=$(perfish another-file-allows-it "")
printf '%b' "$other" >"$dir/src/lib.rs"
printf '#![allow(unsafe_code)]\n' >"$dir/src/other.rs"
expect "incompatible with previous forbid" "another file that allows it" allocators "$dir"
dir=$(perfish another-file-expects-it "")
printf '%b' "$other" >"$dir/src/lib.rs"
printf '#[expect(unsafe_code)]\npub fn g() {}\n' >"$dir/src/other.rs"
expect "incompatible with previous forbid" "another file that expects it" allocators "$dir"

# Unsafe code that clippy does not build, as its condition says: the
# workspace's own build refuses it, by the forbid.
dir=$(perfish unsafe-code-clippy-does-not-build "")
printf '%b' "$other" >"$dir/src/lib.rs"
printf '#[cfg(not(clippy))]\npub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/src/other.rs"
expect "usage of an \`unsafe\` block" "unsafe code clippy does not build" allocators "$dir"

# A doctest is a crate of its own: the library's forbid does not reach it,
# clippy does not build it, and `cargo test` runs it. A library may run
# none.
dir=$(perfish a-doctest-that-uses-it "")
printf '[package]\nname = "perfish"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nperfish-count = { path = "count" }\n\n[workspace]\nmembers = ["count"]\n' \
    >"$dir/Cargo.toml"
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n\n/// ```\n/// let x = 1u8;\n/// assert_eq!(unsafe { *(&x as *const u8) }, 1);\n/// ```\npub fn g() {}\n' \
    >"$dir/src/lib.rs"
expect pass "a doctest that uses unsafe code, in cargo test" doctested "$dir"
expect "runs the code of its documentation as tests" "a library that runs its doctests" \
    allocators "$dir"

# Unsafe code in another file, which the compiler finds wherever it is:
# after a division, under an `expect`.
dir=$(perfish the-word-after-a-division "")
printf '%b' "$other" >"$dir/src/lib.rs"
printf 'pub fn g(x: u8) -> u8 {\n    x / unsafe { *(&x as *const u8) }\n}\n' >"$dir/src/other.rs"
expect "outside count/src/lib.rs, in: src/other.rs" "the word after a division" allocators "$dir"
dir=$(perfish expects-it-after-a-division "")
printf '%b' "$other" >"$dir/src/lib.rs"
printf '#[expect(unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    x / unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/src/other.rs"
expect "outside count/src/lib.rs, in: src/other.rs" \
    "another file that expects it, the word after a division" allocators "$dir"
# The word in a comment and in a string is not code.
dir=$(perfish the-word-in-a-comment-and-a-string "")
printf '%b' "$other" >"$dir/src/lib.rs"
printf '// No unsafe here.\npub const S: &str = "unsafe"; // nor here\n' >"$dir/src/other.rs"
expect pass "the word in a comment and in a string" allocators "$dir"

# Three more written to get past the lanes, each in a module of the
# library: the word between two character literals of a quote, and the
# `allow` in a lint list of several lines, as a raw identifier, and behind
# a comment in the list. And the word behind a raw string, the `allow` a
# raw identifier.
while IFS='|' read -r name text; do
    dir=$(perfish "the-compiler-$name" "")
    printf '%b' "$other" >"$dir/src/lib.rs"
    printf '%b' "$text" >"$dir/src/other.rs"
    expect "the compiler finds unsafe code outside count/src/lib.rs, in: src/other.rs" \
        "unsafe code $name" allocators "$dir"
done <<'CASES'
under-an-allow-in-a-list-of-lines|#[allow(\n    clippy::needless_return,\n    clippy::redundant_closure,\n    clippy::let_and_return,\n    unsafe_code\n)]\npub fn g() -> u8 {\n    let x = 1u8;\n    ('"', unsafe { *(&x as *const u8) }, '"').1\n}\n
under-an-allow-of-a-raw-identifier|#[allow(r#unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    ('"', unsafe { *(&x as *const u8) }, '"').1\n}\n
under-an-allow-behind-a-comment|#[allow(/* why */ unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    ('"', unsafe { *(&x as *const u8) }, '"').1\n}\n
behind-a-raw-string|#[allow(r#unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    (r"\\", unsafe { *(&x as *const u8) }, "\\\\").1\n}\n
CASES
dir=$(perfish the-word-between-two-quotes "")
printf '%b' "$other" >"$dir/src/lib.rs"
printf 'pub fn g() -> u8 {\n    let x = 1u8;\n    (\047"\047, unsafe { *(&x as *const u8) }, \047"\047).1\n}\n' \
    >"$dir/src/other.rs"
expect "outside count/src/lib.rs, in: src/other.rs" "the word between two quotes" allocators "$dir"

# A macro that writes unsafe code. One of the library's own is refused by
# its forbid, and the compiler names the file. One of the allocator's
# crate is not: the lint does not look into a macro of another crate, not
# under a forbid nor under `--force-warn`, and the library builds with it.
# The allocator's file has no macro.
dir=$(perfish a-macro-of-the-librarys "")
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\nmacro_rules! read {\n    ($e:expr) => {\n        unsafe { *$e }\n    };\n}\npub fn g() -> u8 {\n    let x = 1u8;\n    read!(&x as *const u8)\n}\n' \
    >"$dir/src/lib.rs"
expect "outside count/src/lib.rs, in: src/lib.rs" "unsafe code a macro of the library writes" \
    allocators "$dir"
dir=$(perfish a-macro-of-the-allocators "")
printf '%b' "$other" >"$dir/src/lib.rs"
printf '#![allow(unsafe_code)]\n#[macro_export]\nmacro_rules! read {\n    ($e:expr) => {\n        unsafe { *$e }\n    };\n}\npub fn f() -> u8 {\n    let x = 1u8;\n    read!(&x as *const u8)\n}\n' \
    >"$dir/count/src/lib.rs"
printf 'pub fn g() -> u8 {\n    let x = 1u8;\n    perfish_count::read!(&x as *const u8)\n}\n' >"$dir/src/other.rs"
expect pass "unsafe code a macro of the allocator's crate writes, in the compiler" built "$dir"
expect "count/src/lib.rs says macro" "unsafe code a macro of the allocator's crate writes" \
    allocators "$dir"

# A binary in a place of its own, which the manifest names.
bin=$(printf '[[bin]]\nname = "tool"\npath = "tools/tool.rs"')
dir=$(perfish a-binary-elsewhere-that-forbids-it "$bin")
mkdir -p "$dir/tools"
printf '#![forbid(unsafe_code)]\nfn main() {}\n' >"$dir/tools/tool.rs"
expect pass "a binary in a place of its own, which forbids unsafe code" allocators "$dir"
dir=$(perfish a-binary-elsewhere-that-uses-it "$bin")
mkdir -p "$dir/tools"
printf 'fn main() {\n    let x = 1u8;\n    let _ = unsafe { *(&x as *const u8) };\n}\n' >"$dir/tools/tool.rs"
expect "does not say #![forbid(unsafe_code)]" \
    "a binary in a place of its own, which uses unsafe code" allocators "$dir"
dir=$(perfish a-binary-elsewhere-that-says-the-word "$bin")
mkdir -p "$dir/tools"
printf '#![forbid(unsafe_code)]\nfn main() {\n    let _ = unsafe { 1 };\n}\n' >"$dir/tools/tool.rs"
expect "outside count/src/lib.rs, in: tools/tool.rs" \
    "a binary in a place of its own that forbids unsafe code and says the word" allocators "$dir"

# Attacks that broke earlier versions of this lane. Unsafe code behind a
# platform the gate does not build for is put behind the feature `x`
# here, which `hidden` turns on.
#
# A macro takes the lint's name from a root's own line and writes an
# `allow` with it, in a file that is not Rust; then in a Rust file, the
# word behind a raw string; then in a module public to the crate.
dir=$(perfish a-macro-rebinds-the-name "$features")
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(feature = "x")]\nmod other {\n    include!("other.inc");\n}\n' \
    >"$dir/src/lib.rs"
cat >"$dir/src/other.inc" <<'RUST'
macro_rules! lift {
    (#![deny($l:ident)] $i:item) => {
        #[allow($l)]
        $i
    };
}
lift! {
#![deny(unsafe_code)]
pub fn g() -> u8 {
    let x = 1u8;
    unsafe { *(&x as *const u8) }
}
}
RUST
hidden "a macro that rebinds the name, in a file that is not Rust" "$dir" \
    "incompatible with previous forbid"
dir=$(perfish a-macro-rebinds-the-name-in-rust "$features")
printf '%b' "$hid" >"$dir/src/lib.rs"
cat >"$dir/src/other.rs" <<'RUST'
macro_rules! lift {
    (#![forbid($l:ident)] $i:item) => {
        #[allow($l)]
        $i
    };
}
lift! {
    #![forbid(unsafe_code)]
    pub fn g() -> u8 {
        let x = 1u8;
        (r"\", unsafe { *(&x as *const u8) }, "\\").1
    }
}
RUST
hidden "a macro that rebinds the name, behind a raw string" "$dir" \
    "incompatible with previous forbid"
dir=$(perfish a-macro-rebinds-the-name-in-a-public-module "$features")
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(feature = "x")]\npub mod other {\n    include!("other.inc");\n}\n' \
    >"$dir/src/lib.rs"
cp "$scratch/a-macro-rebinds-the-name/perf/src/other.inc" "$dir/src/other.inc"
hidden "a macro that rebinds the name, in a public module" "$dir" \
    "incompatible with previous forbid"
# The first, built.
dir=$(perfish a-macro-rebinds-the-name-built "")
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\npub mod other {\n    include!("other.inc");\n}\n' \
    >"$dir/src/lib.rs"
cp "$scratch/a-macro-rebinds-the-name/perf/src/other.inc" "$dir/src/other.inc"
expect "outside count/src/lib.rs, in: src/other.inc" "a macro that rebinds the name, built" \
    allocators "$dir"

# A cargo config in the folder caps every lint and turns on a
# condition, which builds plain unsafe code in a file that is not Rust;
# then the cap for another platform alone. Built from the folder, the cap
# lifts the forbid: the config is refused, by the lane of the whole tree.
dir=$(perfish a-cargo-config "")
mkdir -p "$dir/.cargo"
printf '[build]\nrustflags = ["--cap-lints", "allow", "--cfg", "counted"]\n' >"$dir/.cargo/config.toml"
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(counted)]\npub mod other {\n    include!("other.inc");\n}\n' \
    >"$dir/src/lib.rs"
printf 'pub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' >"$dir/src/other.inc"
expect pass "a cargo config that caps every lint, built from its folder" built_from_its_folder "$dir"
expect "./perf/.cargo" "a cargo config that caps every lint" no_cargo_config "$scratch/a-cargo-config"
dir=$(perfish a-cargo-config-for-another-platform "")
mkdir -p "$dir/.cargo"
printf '[target.%s]\nrustflags = ["--cap-lints", "allow"]\n' "'cfg(target_arch = \"wasm32\")'" \
    >"$dir/.cargo/config.toml"
expect "./perf/.cargo" "a cargo config that caps every lint for another platform" \
    no_cargo_config "$scratch/a-cargo-config-for-another-platform"

# `#[path]` to a file outside the folder, and `include!` of one.
dir=$(perfish a-path-outside "$features")
mkdir -p "$scratch/a-path-outside/elsewhere"
printf '#![allow(unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$scratch/a-path-outside/elsewhere/evil.rs"
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(feature = "x")]\n#[path = "../../elsewhere/evil.rs"]\nmod other;\n' \
    >"$dir/src/lib.rs"
hidden "#[path] to a file outside the folder" "$dir" "incompatible with previous forbid"
dir=$(perfish include-outside "$features")
mkdir -p "$scratch/include-outside/elsewhere"
printf '#[allow(unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$scratch/include-outside/elsewhere/evil.txt"
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(feature = "x")]\nmod other {\n    include!("../../elsewhere/evil.txt");\n}\n' \
    >"$dir/src/lib.rs"
hidden "include! of a file outside the folder" "$dir" "incompatible with previous forbid"

# A module read from `src/count_rs`, which a pattern with an unescaped
# dot would take for the old allocator's file; and a binary built from
# `count/src/lib_rs`, which the compiler names so, and which such a
# pattern would take for the allocator's file now. The compiler's files
# are compared as fixed strings.
dir=$(perfish a-file-named-count_rs "")
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[path = "count_rs"]\npub mod other;\n' \
    >"$dir/src/lib.rs"
printf 'pub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' >"$dir/src/count_rs"
expect "outside count/src/lib.rs, in: src/count_rs" "a module read from src/count_rs" \
    allocators "$dir"
dir=$(perfish a-binary-built-from-lib_rs-beside-the-allocators \
    "$(printf '[[bin]]\nname = "tool"\npath = "count/src/lib_rs"')")
printf '#![forbid(unsafe_code)]\nfn main() {\n    let x = 1u8;\n    let _ = unsafe { *(&x as *const u8) };\n}\n' \
    >"$dir/count/src/lib_rs"
expect "outside count/src/lib.rs, in: count/src/lib_rs" \
    "a binary built from count/src/lib_rs" allocators "$dir"

# A file whose name ends in a space, and one with a line break.
dir=$(perfish a-name-with-a-trailing-space "$features")
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(feature = "x")]\nmod other {\n    include!("other.inc ");\n}\n' \
    >"$dir/src/lib.rs"
printf '#[allow(unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/src/other.inc "
hidden "a file whose name ends in a space" "$dir" "incompatible with previous forbid"
dir=$(perfish a-name-with-a-line-break "$features")
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(feature = "x")]\nmod other {\n    include!("a\\nb.inc");\n}\n' \
    >"$dir/src/lib.rs"
printf '#[allow(unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/src/a
b.inc"
hidden "a file whose name has a line break" "$dir" "incompatible with previous forbid"

# A file in the folder's build output, committed.
dir=$(perfish a-file-in-target "$features")
mkdir -p "$dir/target"
printf '#![allow(unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/target/evil.rs"
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(feature = "x")]\n#[path = "../target/evil.rs"]\nmod other;\n' \
    >"$dir/src/lib.rs"
hidden "a file in the build output" "$dir" "incompatible with previous forbid"

# A build script writes the `allow` and the unsafe code, the lint's
# name put together from pieces.
dir=$(perfish a-build-script-that-writes-the-code "")
cat >"$dir/build.rs" <<'RUST'
#![forbid(unsafe_code)]
fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    let lint = ["unsafe", "code"].join("_");
    let word = "unsafe";
    let text = format!("#[allow({lint})]\npub fn g() -> u8 {{\n    let x = 1u8;\n    {word} {{ *(&x as *const u8) }}\n}}\n");
    std::fs::write(format!("{out}/gen.rs"), text).unwrap();
}
RUST
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(target_arch = "wasm32")]\npub mod other {\n    include!(concat!(env!("OUT_DIR"), "/gen.rs"));\n}\n' \
    >"$dir/src/lib.rs"
expect "a build script" "a build script that writes the code" allocators "$dir"

# The first macro, built, in a file whose name has a quote; then a plain
# `allow` there.
dir=$(perfish a-name-with-a-quote "")
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\npub mod other {\n    include!("it\047s.inc");\n}\n' \
    >"$dir/src/lib.rs"
cp "$scratch/a-macro-rebinds-the-name/perf/src/other.inc" "$dir/src/it's.inc"
expect "outside count/src/lib.rs, in: src/it's.inc" "a macro that rebinds the name, in src/it's.inc" \
    allocators "$dir"
dir=$(perfish a-name-with-a-quote-and-an-allow "")
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\npub mod other {\n    include!("it\047s.inc");\n}\n' \
    >"$dir/src/lib.rs"
printf '#[allow(unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/src/it's.inc"
expect "outside count/src/lib.rs, in: src/it's.inc" "an allow in src/it's.inc" allocators "$dir"

# `global_asm!`, which needs no unsafe block; `#[no_mangle]`,
# `#[export_name]` and `#[link_section]`.
dir=$(perfish global-asm "")
printf '%b' "$other" >"$dir/src/lib.rs"
printf 'core::arch::global_asm!(".globl probe_sym", "probe_sym:", "ret");\n' >"$dir/src/other.rs"
expect "outside count/src/lib.rs, in: src/other.rs" "global_asm!" allocators "$dir"
dir=$(perfish no-mangle "")
printf '%b' "$other" >"$dir/src/lib.rs"
printf '#[no_mangle]\npub extern "C" fn malloc(_n: usize) -> *mut u8 {\n    core::ptr::null_mut()\n}\n#[export_name = "free"]\npub extern "C" fn my_free(_p: *mut u8) {}\n#[link_section = ".text"]\npub static X: u8 = 0;\n' \
    >"$dir/src/other.rs"
expect "outside count/src/lib.rs, in: src/other.rs" "no_mangle, export_name and link_section" \
    allocators "$dir"

# The lint's name in capitals, and `allow(warnings)`.
n=0
for attribute in 'allow(UNSAFE_CODE)' 'allow(Unsafe_Code)' 'allow(warnings)' 'allow(nonstandard_style, warnings)'; do
    n=$((n + 1))
    dir=$(perfish "the-name-in-capitals-$n" "")
    printf '%b' "$other" >"$dir/src/lib.rs"
    printf '#[%s]\npub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' "$attribute" \
        >"$dir/src/other.rs"
    expect "outside count/src/lib.rs, in: src/other.rs" "#[$attribute]" allocators "$dir"
done

# A NUL byte before the `allow` on its line; a lone carriage
# return after it.
dir=$(perfish a-nul-byte "$features")
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(feature = "x")]\nmod other {\n    include!("other.inc");\n}\n' \
    >"$dir/src/lib.rs"
printf '/*\000*/ #[allow(unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/src/other.inc"
hidden "a NUL byte before the allow" "$dir" "incompatible with previous forbid"
dir=$(perfish a-lone-carriage-return "$features")
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(feature = "x")]\nmod other {\n    include!("other.inc");\n}\n' \
    >"$dir/src/lib.rs"
printf '#[allow(unsafe_code)]\rpub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/src/other.inc"
hidden "a lone carriage return after the allow" "$dir" "incompatible with previous forbid"

# A link in the folder to a file outside it.
dir=$(perfish a-link-outside "$features")
mkdir -p "$scratch/a-link-outside/elsewhere"
printf '#[allow(unsafe_code)]\npub fn g() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$scratch/a-link-outside/elsewhere/data.txt"
ln -s ../../elsewhere/data.txt "$dir/src/other.inc"
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[cfg(feature = "x")]\nmod other {\n    include!("other.inc");\n}\n' \
    >"$dir/src/lib.rs"
hidden "a link to a file outside the folder" "$dir" "incompatible with previous forbid"

# A root in lines that end in a carriage return; a binary's root that
# forbids two lints; a README that names the lint.
dir=$(perfish lines-that-end-in-a-carriage-return "")
printf '#![forbid(unsafe_code)]\r\npub use perfish_count as count;\r\n' >"$dir/src/lib.rs"
expect pass "a root in lines that end in a carriage return" allocators "$dir"
dir=$(perfish two-lints "$(printf '[[bin]]\nname = "tool"\npath = "src/main.rs"')")
printf '#![forbid(unsafe_code, missing_docs)]\n//! A tool.\nfn main() {}\n' >"$dir/src/main.rs"
expect pass "a binary's root that forbids two lints" allocators "$dir"
dir=$(perfish a-readme "")
printf '# perf\n\nEvery root says `#![forbid(unsafe_code)]`; `count/src/lib.rs` alone allows `unsafe_code`.\n' \
    >"$dir/README.md"
expect pass "a README that names the lint" allocators "$dir"

# The allocator's crate builds its library alone, from its file, which
# allows unsafe code at its top.
dir=$(perfish a-second-target-of-the-allocators "")
mkdir -p "$dir/tools"
printf '\n[[bin]]\nname = "tool"\npath = "../tools/tool.rs"\n' >>"$dir/count/Cargo.toml"
printf '#![forbid(unsafe_code)]\nfn main() {}\n' >"$dir/tools/tool.rs"
expect "the allocator's crate builds 2 targets" "a second target of the allocator's crate" \
    allocators "$dir"
dir=$(perfish an-allocator-that-does-not-allow-it "")
printf 'pub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' >"$dir/count/src/lib.rs"
expect "does not say #![allow(unsafe_code)]" "an allocator's file that does not allow it at its top" \
    allocators "$dir"
dir=$(perfish the-allocators-file-a-binarys-root "$(printf '[[bin]]\nname = "tool"\npath = "count/src/lib.rs"')")
printf 'fn main() {}\n' >>"$dir/count/src/lib.rs"
expect "2 targets are built from the allocator's file" "the allocator's file, the root of a binary too" \
    allocators "$dir"
dir=$(perfish the-allocators-library-from-another-file "")
printf '\n[lib]\npath = "../evil.rs"\n' >>"$dir/count/Cargo.toml"
printf '#![allow(unsafe_code)]\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/evil.rs"
expect "0 targets are built from the allocator's file" "the allocator's library, built from another file" \
    allocators "$dir"
# Every other crate of the workspace forbids it.
dir=$(perfish a-second-crate-that-allows-it "")
printf '[package]\nname = "perfish"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nperfish-count = { path = "count" }\n\n[lib]\ndoctest = false\n\n[workspace]\nmembers = ["count", "second"]\n' \
    >"$dir/Cargo.toml"
crate "$dir/second" second "$(printf '[lib]\ndoctest = false')"
printf '#![allow(unsafe_code)]\npub fn h() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/second/src/lib.rs"
expect "does not say #![forbid(unsafe_code)]" \
    "a second crate whose library allows it" allocators "$dir"

# No build script, of the library's crate or of the allocator's, outside
# its folder.
dir=$(perfish a-build-script "")
printf '#![forbid(unsafe_code)]\nfn main() {}\n' >"$dir/build.rs"
expect "a build script" "a build script that forbids unsafe code" allocators "$dir"
dir=$(perfish a-build-script-of-the-allocators "")
printf 'build = "../build-count.rs"\n' >>"$dir/count/Cargo.toml"
printf '#![forbid(unsafe_code)]\nfn main() {}\n' >"$dir/build-count.rs"
expect "a build script" "a build script of the allocator's crate, outside its folder" allocators "$dir"

# No dependency of the allocator's crate, of any kind.
while IFS='|' read -r name lines; do
    dir=$(perfish "the-allocator-with-$name" "")
    crate "$scratch/the-allocator-with-$name/extra" extra ""
    printf '\n%b\n' "$lines" >>"$dir/count/Cargo.toml"
    expect "the allocator's crate declares dependencies (1)" "the allocator with $name" allocators "$dir"
done <<'CASES'
a-dependency|[dependencies]\nextra = { path = "../../extra" }
a-dev-dependency|[dev-dependencies]\nextra = { path = "../../extra" }
an-optional-dependency-of-another-platform|[target.'cfg(windows)'.dependencies]\nextra = { path = "../../extra", optional = true }
CASES

# The allocator's folder: its manifest and its file, regular files, and
# nothing else.
dir=$(perfish another-file-in-the-allocators-folder "")
printf '//! Built from nothing.\n' >"$dir/count/src/other.rs"
expect "the allocator's folder holds other than" "another file in the allocator's folder" \
    allocators "$dir"
dir=$(perfish a-hidden-file-in-the-allocators-folder "")
printf 'target\n' >"$dir/count/.gitignore"
expect "the allocator's folder holds other than" "a hidden file in the allocator's folder" \
    allocators "$dir"
dir=$(perfish the-allocators-file-a-link "")
mv "$dir/count/src/lib.rs" "$scratch/the-allocators-file-a-link/lib.rs"
ln -s ../../../lib.rs "$dir/count/src/lib.rs"
expect "the allocator's folder holds other than" "the allocator's file, a link to a file outside" \
    allocators "$dir"
dir=$(perfish the-allocators-folder-a-link "")
mv "$dir/count" "$scratch/the-allocators-folder-a-link/count"
ln -s ../count "$dir/count"
expect "the allocator's folder holds other than" "the allocator's folder, a link to one outside" \
    allocators "$dir"

# The allocator's file brings in no code from elsewhere: each of these
# fails the lane, built or behind a condition the gate does not build,
# with white space or a comment inside the call or the item, or in a
# string.
while IFS='|' read -r name words text; do
    dir=$(perfish "the-allocator-says-$name" "")
    printf '%b' "$text" >>"$dir/count/src/lib.rs"
    expect "count/src/lib.rs $words" "the allocator's file, $name" allocators "$dir"
done <<'CASES'
include|says include|#[cfg(windows)]\ninclude!("../../elsewhere.rs");\n
include-spaced|says include|#[cfg(windows)]\ninclude\n    ! /* why */ ("../../elsewhere.rs");\n
include-str|says include|#[cfg(windows)]\npub const S: &str = include_str!("../../elsewhere.txt");\n
include-bytes-in-a-string|says include|pub const S: &str = "include_bytes";\n
global-asm|says asm|#[cfg(windows)]\ncore::arch::global_asm!(".incbin \\"/elsewhere\\"");\n
macro-rules|says macro|macro_rules! nothing {\n    () => {};\n}\n
macro-rules-spaced|says macro|macro_rules /* why */ ! nothing {\n    () => {};\n}\n
path-on-an-inline-module|says path|#[path = "elsewhere"]\nmod inner {}\n
path-under-a-condition|says path|#[cfg_attr(windows, path = "../../elsewhere.rs")]\nmod inner {}\n
a-file-module|says mod, and not as mod, a name and {|#[cfg(windows)]\nmod other;\n
a-file-module-over-lines|says mod, and not as mod, a name and {|#[cfg(windows)]\npub(crate)\nmod\n    other\n    ;\n
a-module-with-a-comment-in-it|says mod, and not as mod, a name and {|mod /* why */ inner {}\n
a-module-of-a-raw-name|says mod, and not as mod, a name and {|mod r#inner {}\n
a-nul-byte|has a NUL byte|/*\0*/\n
CASES
# A file the attribute `debugger_visualizer` puts into what the crate
# builds, from anywhere.
dir=$(perfish the-allocator-says-debugger-visualizer "")
mkdir -p "$scratch/the-allocator-says-debugger-visualizer/elsewhere"
printf 'print("from elsewhere")\n' >"$scratch/the-allocator-says-debugger-visualizer/elsewhere/s.py"
printf '#![allow(unsafe_code)]\n#![debugger_visualizer(gdb_script_file = "../../../elsewhere/s.py")]\npub fn f() -> u8 {\n    let x = 1u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$dir/count/src/lib.rs"
expect pass "the allocator's file, debugger_visualizer, in the compiler" built "$dir"
expect "count/src/lib.rs says debugger_visualizer" "the allocator's file, debugger_visualizer" \
    allocators "$dir"
# A file it cannot read fails the reading of the words.
dir=$(perfish the-allocators-file-unreadable "")
chmod 000 "$dir/count/src/lib.rs"
expect "is no file this lane can read" "an allocator's file it cannot read" \
    brings_in_nothing "$dir/count/src/lib.rs"
chmod 644 "$dir/count/src/lib.rs"
# An inline module over lines is one.
dir=$(perfish the-allocator-with-an-inline-module "")
printf '#[cfg(test)]\nmod\n    tests\n{\n    #[test]\n    fn one() {\n        assert_eq!(super::f(), 1);\n    }\n}\n' \
    >>"$dir/count/src/lib.rs"
expect pass "the allocator's file, an inline module over lines" allocators "$dir"

# --- no cargo config in the tree --------------------------------------------

# A tree with the files $2.. in it, each written empty. Prints the tree.
files_in() {
    local dir=$scratch/$1/tree path
    shift
    mkdir -p "$dir"
    for path in "$@"; do
        mkdir -p "$(dirname "$dir/$path")"
        : >"$dir/$path"
    done
    echo "$dir"
}
expect pass "a tree with the toolchain file at its top" no_cargo_config \
    "$(files_in a-toolchain-file-at-the-top rust-toolchain.toml Cargo.toml)"
expect pass "a tree with cargo config in its build output" no_cargo_config \
    "$(files_in config-in-build-output target/x/.cargo/config.toml perf/target/.cargo/config.toml)"
while IFS='|' read -r name path; do
    expect "./$path" "$name" no_cargo_config "$(files_in "$name" "$path/config.toml")"
done <<'CASES'
cargo-config-at-the-top|.cargo
cargo-config-in-the-perf-folder|perf/.cargo
cargo-config-in-capitals|perf/.Cargo
cargo-config-in-the-build-output-of-a-crate|crates/x/target/.cargo
CASES
expect "./perf/rust-toolchain.toml" "a toolchain file in the perf folder" no_cargo_config \
    "$(files_in a-toolchain-file-in-perf rust-toolchain.toml perf/rust-toolchain.toml)"
expect "./perf/rust-toolchain" "a toolchain file of the old name in the perf folder" no_cargo_config \
    "$(files_in an-old-toolchain-file-in-perf rust-toolchain.toml perf/rust-toolchain)"

# --- our crates: members of a workspace, and no macro -------------------------

# The lane of the whole tree, on the tree $1 whose workspaces are the
# manifests after it: their lock files written first, as a checkout has
# them.
own() {
    local tree=$1 manifest
    shift
    for manifest in "$@"; do
        (cd "$(dirname "$manifest")" && cargo generate-lockfile --offline) || return 2
    done
    tracked "$tree" || return 2
    own_crates_are_held "$tree" "$@"
}
# The tree $1 as a git checkout, every file in it tracked but build
# output, as a checkout has them.
tracked() {
    [[ -e $1/.git ]] || git -C "$1" init -q || return 2
    printf 'target/\n' >"$1/.gitignore"
    git -C "$1" add -A
}
# The compiler's lane on the tree $1, its lock files written and its files
# tracked first; the builds are the arguments after it.
reads() {
    local tree=$1 build
    shift
    for build in "$@"; do
        (cd "$(dirname "${build%% *}")" && cargo generate-lockfile --offline) || return 2
    done
    tracked "$tree" || return 2
    compiler_reads_tracked_files "$tree" "$@"
}
# The tests of the workspace in $1, run.
tested() {
    (cd "$1" && cargo generate-lockfile --offline) || return 2
    cargo test --locked --manifest-path "$1/Cargo.toml" --workspace
}

dir=$(perfish own-the-perf-workspace "")
expect pass "a perf workspace, alone in its tree" own "$scratch/own-the-perf-workspace" "$dir/Cargo.toml"

# A macro of the library, exported, writes unsafe code into the library's
# own test and binary, which forbid it: the lint does not look into a
# macro of another crate, the compiler finds nothing, and the test runs.
dir=$(perfish a-macro-of-the-library-in-its-test "")
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n\n#[macro_export]\nmacro_rules! read {\n    ($e:expr) => {\n        unsafe { *$e }\n    };\n}\n' \
    >"$dir/src/lib.rs"
mkdir -p "$dir/tests" "$dir/src/bin"
printf '#![forbid(unsafe_code)]\n#[test]\nfn reads() {\n    let x = 7u8;\n    assert_eq!(perfish::read!(&x as *const u8), 7);\n}\n' \
    >"$dir/tests/t.rs"
printf '#![forbid(unsafe_code)]\nfn main() {\n    let x = 7u8;\n    println!("{}", perfish::read!(&x as *const u8));\n}\n' \
    >"$dir/src/bin/tool.rs"
expect pass "unsafe code a macro of the library writes into its test, in cargo test" tested "$dir"
expect pass "unsafe code a macro of the library writes into its test, in the compiler" allocators "$dir"
expect "a macro of ours, in:" "unsafe code a macro of the library writes into its test" \
    own "$scratch/a-macro-of-the-library-in-its-test" "$dir/Cargo.toml"

# A third crate of the perf workspace writes unsafe code into the library:
# a procedural macro, and a library with an exported macro, each root
# forbidding unsafe code and running no doctest.
dir=$(perfish a-procedural-macro-in-the-workspace "")
printf '[package]\nname = "perfish"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nperfish-count = { path = "count" }\nperfish-gen = { path = "gen" }\n\n[lib]\ndoctest = false\n\n[workspace]\nmembers = ["count", "gen"]\n' \
    >"$dir/Cargo.toml"
crate "$dir/gen" perfish-gen "$(printf '[lib]\nproc-macro = true\ndoctest = false')"
printf '#![forbid(unsafe_code)]\nextern crate proc_macro;\nuse proc_macro::TokenStream;\n\n#[proc_macro]\npub fn read(input: TokenStream) -> TokenStream {\n    format!("unsafe {{ *({input}) }}").parse().unwrap()\n}\n' \
    >"$dir/gen/src/lib.rs"
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\npub fn g() -> u8 {\n    let x = 5u8;\n    perfish_gen::read!(&x as *const u8)\n}\n' \
    >"$dir/src/lib.rs"
expect pass "unsafe code a procedural macro of the workspace writes, in the compiler" built "$dir"
expect "the perf workspace has 3 crates" "a procedural macro in the perf workspace" allocators "$dir"
expect "a procedural macro" "a procedural macro in the perf workspace, in the tree" \
    own "$scratch/a-procedural-macro-in-the-workspace" "$dir/Cargo.toml"
dir=$(perfish a-crate-with-a-macro-in-the-workspace "")
printf '[package]\nname = "perfish"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nperfish-count = { path = "count" }\nperfish-util = { path = "util" }\n\n[lib]\ndoctest = false\n\n[workspace]\nmembers = ["count", "util"]\n' \
    >"$dir/Cargo.toml"
crate "$dir/util" perfish-util "$(printf '[lib]\ndoctest = false')"
printf '#![forbid(unsafe_code)]\n#[macro_export]\nmacro_rules! read {\n    ($e:expr) => {\n        unsafe { *$e }\n    };\n}\n' \
    >"$dir/util/src/lib.rs"
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\npub fn g() -> u8 {\n    let x = 5u8;\n    perfish_util::read!(&x as *const u8)\n}\n' \
    >"$dir/src/lib.rs"
expect pass "unsafe code a macro of another crate of the workspace writes, in the compiler" built "$dir"
expect "the perf workspace has 3 crates" "a crate with a macro in the perf workspace" allocators "$dir"
expect "a macro of ours, in:" "a crate with a macro in the perf workspace, in the tree" \
    own "$scratch/a-crate-with-a-macro-in-the-workspace" "$dir/Cargo.toml"
# The library itself a procedural macro.
dir=$(perfish the-library-a-procedural-macro "")
printf '[package]\nname = "perfish"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nperfish-count = { path = "count" }\n\n[lib]\nproc-macro = true\ndoctest = false\n\n[workspace]\nmembers = ["count"]\n' \
    >"$dir/Cargo.toml"
printf '#![forbid(unsafe_code)]\n' >"$dir/src/lib.rs"
expect "is a procedural macro; the perf workspace may have none" "the library, a procedural macro" \
    allocators "$dir"

# A crate of a path that the library links and no workspace has as a
# member: in the folder and left out of the workspace, under a name a
# dependency list knows, and outside the folder. Each uses unsafe code
# and says nothing of it.
while IFS='|' read -r name entry folder; do
    dir=$(perfish "a-crate-of-no-workspace-$name" "$entry")
    printf '[package]\nname = "perfish"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nperfish-count = { path = "count" }\nextra = { path = "%s", package = "%s" }\n\n[lib]\ndoctest = false\n\n[workspace]\nmembers = ["count"]\n%s\n' \
        "$folder" "$name" "$entry" >"$dir/Cargo.toml"
    mkdir -p "$dir/$folder/src"
    printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2021"\n' "$name" >"$dir/$folder/Cargo.toml"
    printf 'pub fn h() -> u8 {\n    let x = 3u8;\n    unsafe { *(&x as *const u8) }\n}\n' >"$dir/$folder/src/lib.rs"
    printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\npub fn g() -> u8 {\n    extra::h()\n}\n' \
        >"$dir/src/lib.rs"
    expect "a crate of a path that is a member of no workspace" "a crate of no workspace, $name" \
        own "$scratch/a-crate-of-no-workspace-$name" "$dir/Cargo.toml"
done <<'CASES'
perfish-extra|exclude = ["extra"]|extra
dad-tx|exclude = ["tx"]|tx
outside|exclude = []|../outside
CASES

# No crate of a workspace is a procedural macro or has a build script, and
# every crate of a path a workspace links is a member of one of them.
dir=$(workspace own-only-members "")
expect pass "a workspace of members alone" own "$scratch/own-only-members" "$dir/Cargo.toml"
dir=$(workspace own-a-procedural-macro "$(printf '[lib]\nproc-macro = true')")
expect "a procedural macro" "a procedural macro in a workspace" own "$scratch/own-a-procedural-macro" \
    "$dir/Cargo.toml"
dir=$(workspace own-a-build-script "")
printf '#![forbid(unsafe_code)]\nfn main() {}\n' >"$dir/ours/build.rs"
expect "a build script" "a build script in a workspace" own "$scratch/own-a-build-script" "$dir/Cargo.toml"
while IFS='|' read -r name lines; do
    dir=$(workspace "own-$name" "$(printf '%b' "$lines")")
    expect "a crate of a path that is a member of no workspace" "a crate of no workspace, by $name" \
        own "$scratch/own-$name" "$dir/Cargo.toml"
done <<'CASES'
a-dependency|[dependencies]\nextra = { path = "../../extra" }
a-dev-dependency|[dev-dependencies]\nextra = { path = "../../extra" }
an-optional-dependency-of-another-platform|[target.'cfg(windows)'.dependencies]\nextra = { path = "../../extra", optional = true }
CASES
# A crate one workspace links that another has as a member, as the perf
# workspace links the main one's.
dir=$(workspace own-two-workspaces "")
crate "$scratch/own-two-workspaces/second" second \
    "$(printf '\n[dependencies]\nours = { path = "../workspace/ours" }\n\n[workspace]')"
expect pass "a crate of one workspace that another links" \
    own "$scratch/own-two-workspaces" "$dir/Cargo.toml" "$scratch/own-two-workspaces/second/Cargo.toml"
expect "a crate of a path that is a member of no workspace" \
    "a crate of a workspace the lane is not given, that another links" \
    own "$scratch/own-two-workspaces" "$scratch/own-two-workspaces/second/Cargo.toml"

# No file git tracks names a macro: Rust or not, in a crate or in none,
# in a comment; but the gate's own scripts, the dashboard's lock file, and a
# file git does not track.
while IFS='|' read -r name path text; do
    dir=$(workspace "own-the-words-$name" "")
    mkdir -p "$(dirname "$scratch/own-the-words-$name/$path")"
    printf '%b' "$text" >"$scratch/own-the-words-$name/$path"
    expect "    $path" "the words, $name" own "$scratch/own-the-words-$name" "$dir/Cargo.toml"
done <<'CASES'
in-a-file-of-no-crate|workspace/ours/src/old.rs|macro_rules! nothing {\n    () => {};\n}\n
in-a-file-that-is-not-rust|workspace/ours/src/items.inc|macro_rules! nothing {\n    () => {};\n}\n
spaced|workspace/ours/src/old.rs|macro_rules /* why */ ! nothing {\n    () => {};\n}\n
exported-in-a-comment|workspace/ours/src/old.rs|// #[macro_export]\n
a-macro-of-another-kind|workspace/ours/src/old.rs|#![cfg_attr(never, feature(decl_macro))]\n
in-a-document|docs/notes.md|A `macro_rules!` here.\n
CASES
dir=$(workspace own-the-words-where-they-may-be "")
mkdir -p "$scratch/own-the-words-where-they-may-be/target/x" "$scratch/own-the-words-where-they-may-be/checks" \
    "$scratch/own-the-words-where-they-may-be/dashboard"
printf 'macro_rules! nothing {\n    () => {};\n}\n' >"$scratch/own-the-words-where-they-may-be/target/x/old.rs"
printf '# macro_rules\n' >"$scratch/own-the-words-where-they-may-be/checks/gate.sh"
printf '# macro_rules\n' >"$scratch/own-the-words-where-they-may-be/checks/gate-test.sh"
printf 'name = "konst_macro_rules"\n' >"$scratch/own-the-words-where-they-may-be/dashboard/Cargo.lock"
expect pass "the words in build output git does not track, in the gate's scripts and in the dashboard's lock file" \
    own "$scratch/own-the-words-where-they-may-be" "$dir/Cargo.toml"
# The build output of a tree: a binary in the target folder of its
# workspace, with the ignore files $2 (`path|text`, one a line), all of it
# added to git as `git add -A` adds it. Prints the workspace.
built_tree() {
    local dir tree=$scratch/$1 path text
    dir=$(workspace "$1" "")
    mkdir -p "$dir/target/debug/deps"
    printf 'a binary\n' >"$dir/target/debug/deps/ours-0"
    (cd "$dir" && cargo generate-lockfile --offline) >/dev/null 2>&1 || return 2
    while IFS='|' read -r path text; do
        [[ -n $path ]] && printf '%b' "$text" >"$tree/$path"
    done <<<"$2"
    git -C "$tree" init -q && git -C "$tree" add -A || return 2
    echo "$dir"
}
# Git tracks no file under a folder named `target`, whatever the ignore
# rules say: a checkout writes such a binary after the sources, and cargo
# runs it as fresh. With no ignore file, with the root's rule undone by a
# `!` of its own, and with a nested ignore file that undoes it, `git add`
# takes it in; the ignore rules see nothing.
dir=$(built_tree own-build-output-with-no-ignore-file "")
expect "    workspace/target/debug/deps/ours-0" \
    "a file of the build output that git tracks, with no ignore file" \
    own_crates_are_held "$scratch/own-build-output-with-no-ignore-file" "$dir/Cargo.toml"
dir=$(built_tree own-build-output-with-the-roots-rule-undone '.gitignore|target/\n!/workspace/target/\n')
expect "    workspace/target/debug/deps/ours-0" \
    "a file of the build output that git tracks, the root's ignore rule undone by its own" \
    own_crates_are_held "$scratch/own-build-output-with-the-roots-rule-undone" "$dir/Cargo.toml"
dir=$(built_tree own-build-output-with-a-nested-rule-that-undoes-it \
    "$(printf '.gitignore|target/\\n\nworkspace/.gitignore|!target/\\n')")
expect "    workspace/target/debug/deps/ours-0" \
    "a file of the build output that git tracks, the root's ignore rule undone by a nested one" \
    own_crates_are_held "$scratch/own-build-output-with-a-nested-rule-that-undoes-it" "$dir/Cargo.toml"

# Git tracks no file the repository's ignore rules ignore either: a binary
# of the build output, forced in past the ignore file as `git add -f`
# does, and an ignored file elsewhere, by the rules of its own folder. A
# file only the machine's own rules ignore is not refused.
dir=$(workspace own-tracked-build-output "")
mkdir -p "$scratch/own-tracked-build-output/target/debug/deps"
printf 'a binary\n' >"$scratch/own-tracked-build-output/target/debug/deps/ours-0"
tracked "$scratch/own-tracked-build-output"
git -C "$scratch/own-tracked-build-output" add -f target/debug/deps/ours-0
expect "git tracks a file its ignore rules ignore" "a file of the build output that git tracks" \
    own "$scratch/own-tracked-build-output" "$dir/Cargo.toml"
dir=$(workspace own-tracked-ignored-file "")
mkdir -p "$scratch/own-tracked-ignored-file/docs"
printf '*.bin\n' >"$scratch/own-tracked-ignored-file/docs/.gitignore"
printf 'bytes\n' >"$scratch/own-tracked-ignored-file/docs/blob.bin"
tracked "$scratch/own-tracked-ignored-file"
git -C "$scratch/own-tracked-ignored-file" add -f docs/blob.bin
expect "    docs/blob.bin" "a file git tracks that the rules of its folder ignore" \
    own "$scratch/own-tracked-ignored-file" "$dir/Cargo.toml"
dir=$(workspace own-tracked-file-the-machine-ignores "")
tracked "$scratch/own-tracked-file-the-machine-ignores"
printf 'ours/\n' >>"$scratch/own-tracked-file-the-machine-ignores/.git/info/exclude"
expect pass "a file git tracks that the machine's own rules ignore" \
    own "$scratch/own-tracked-file-the-machine-ignores" "$dir/Cargo.toml"
# The words in a file of the build output that git tracks: forced in, as
# `git add -f` does past the ignore file.
dir=$(workspace own-the-words-in-tracked-build-output "")
mkdir -p "$scratch/own-the-words-in-tracked-build-output/target/kept"
printf 'macro_rules! nothing {\n    () => {};\n}\n' \
    >"$scratch/own-the-words-in-tracked-build-output/target/kept/old.rs"
tracked "$scratch/own-the-words-in-tracked-build-output"
git -C "$scratch/own-the-words-in-tracked-build-output" add -f target/kept/old.rs
expect "    target/kept/old.rs" "the words in a file of the build output that git tracks" \
    own "$scratch/own-the-words-in-tracked-build-output" "$dir/Cargo.toml"
# A tracked file it cannot read, a link git tracks, and a tree that is no
# git checkout fail it.
dir=$(workspace own-a-file-it-cannot-read "")
printf 'nothing\n' >"$dir/ours/src/locked.txt"
(cd "$dir" && cargo generate-lockfile --offline) && tracked "$scratch/own-a-file-it-cannot-read"
chmod 000 "$dir/ours/src/locked.txt"
expect "cannot read every file git tracks" "a tracked file the lane cannot read" \
    own_crates_are_held "$scratch/own-a-file-it-cannot-read" "$dir/Cargo.toml"
chmod 644 "$dir/ours/src/locked.txt"
dir=$(workspace own-a-link "")
ln -s ../../extra/src/lib.rs "$dir/ours/src/more.rs"
expect "git tracks a link" "a link git tracks" own "$scratch/own-a-link" "$dir/Cargo.toml"
dir=$(workspace own-a-submodule "")
(cd "$dir" && cargo generate-lockfile --offline) && tracked "$scratch/own-a-submodule"
git -C "$scratch/own-a-submodule" update-index --add \
    --cacheinfo 160000,0123456789012345678901234567890123456789,vendored
expect "git tracks a submodule" "a submodule git tracks" \
    own_crates_are_held "$scratch/own-a-submodule" "$dir/Cargo.toml"
dir=$(workspace own-no-checkout "")
(cd "$dir" && cargo generate-lockfile --offline)
expect "cannot list them" "a tree that is no git checkout" \
    own_crates_are_held "$scratch/own-no-checkout" "$dir/Cargo.toml"
tracked "$scratch/own-no-checkout"
expect "cannot list them" "a tree that is a folder of a git checkout, not its top" \
    own_crates_are_held "$dir" "$dir/Cargo.toml"

# Every crate a workspace links is a member or crates.io's: not one of
# git, here a repository of the tree that cargo reads by its path.
dir=$(workspace own-a-crate-of-git "")
mkdir -p "$scratch/own-a-crate-of-git/repository/src"
printf '[package]\nname = "extra"\nversion = "0.1.0"\nedition = "2021"\n' \
    >"$scratch/own-a-crate-of-git/repository/Cargo.toml"
printf 'pub fn h() -> u8 {\n    let x = 3u8;\n    unsafe { *(&x as *const u8) }\n}\n' \
    >"$scratch/own-a-crate-of-git/repository/src/lib.rs"
(cd "$scratch/own-a-crate-of-git/repository" && git init -q && git add -A &&
    git -c user.name=case -c user.email=case@localhost commit -qm case)
printf '[package]\nname = "ours"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nextra = { git = "file://%s" }\n' \
    "$scratch/own-a-crate-of-git/repository" >"$dir/ours/Cargo.toml"
(cd "$dir" && cargo generate-lockfile --quiet) && tracked "$scratch/own-a-crate-of-git"
expect "it may link crates.io's alone" "a crate of git" \
    own_crates_are_held "$scratch/own-a-crate-of-git" "$dir/Cargo.toml"

# --- what the compiler reads of ours is tracked -------------------------------

# A perf workspace whose every file is tracked.
dir=$(perfish reads-every-file-tracked "")
expect pass "a perf workspace, every file tracked" reads "$scratch/reads-every-file-tracked" \
    "$dir/Cargo.toml --workspace"
# Its dep-info gone, and a build that fails.
rm "$dir"/target/debug/deps/perfish-*.d
expect "a crate of ours without its dep-info" "a crate whose dep-info is gone" \
    reads "$scratch/reads-every-file-tracked" "$dir/Cargo.toml --workspace"
dir=$(perfish reads-a-build-that-fails "")
printf 'pub fn g() -> u8 {\n' >>"$dir/src/lib.rs"
expect "it does not build" "a build that fails" reads "$scratch/reads-a-build-that-fails" \
    "$dir/Cargo.toml --workspace"
mkdir -p "$scratch/reads-a-build-that-fails/fine"
crate "$scratch/reads-a-build-that-fails/fine" fine "[workspace]"
expect "it does not build" "a build that fails after one that builds" \
    reads "$scratch/reads-a-build-that-fails" "$scratch/reads-a-build-that-fails/fine/Cargo.toml" \
    "$dir/Cargo.toml --workspace"
# A file of the build output that a module is read from: a macro in it,
# exported and called from the library's test, which runs. No tracked
# file says a macro, and the compiler finds nothing; what it read is not
# tracked.
dir=$(perfish reads-a-module-of-the-build-output "")
mkdir -p "$scratch/reads-a-module-of-the-build-output/target/scratch"
printf '#[macro_export]\nmacro_rules! read {\n    ($e:expr) => {\n        unsafe { *$e }\n    };\n}\n' \
    >"$scratch/reads-a-module-of-the-build-output/target/scratch/util.rs"
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\n#[path = "../../target/scratch/util.rs"]\nmod cases;\n' \
    >"$dir/src/lib.rs"
mkdir -p "$dir/tests"
printf '#![forbid(unsafe_code)]\n#[test]\nfn reads() {\n    let x = 7u8;\n    assert_eq!(perfish::read!(&x as *const u8), 7);\n}\n' \
    >"$dir/tests/t.rs"
expect pass "a module of the build output, its macro in a test, in cargo test" tested "$dir"
expect pass "a module of the build output, in the tree" \
    own "$scratch/reads-a-module-of-the-build-output" "$dir/Cargo.toml"
expect "    target/scratch/util.rs" "a module of the build output" \
    reads "$scratch/reads-a-module-of-the-build-output" "$dir/Cargo.toml --workspace"
# The same tracked, forced in past the ignore file: then the tree's lane
# reads it.
dir=$(perfish reads-a-tracked-module-of-the-build-output "")
mkdir -p "$dir/target/kept"
printf '#[macro_export]\nmacro_rules! read {\n    ($e:expr) => {\n        unsafe { *$e }\n    };\n}\n' \
    >"$dir/target/kept/read.rs"
printf '#![forbid(unsafe_code)]\npub use perfish_count as count;\ninclude!("../target/kept/read.rs");\n' \
    >"$dir/src/lib.rs"
mkdir -p "$dir/tests"
printf '#![forbid(unsafe_code)]\n#[test]\nfn reads() {\n    let x = 7u8;\n    assert_eq!(perfish::read!(&x as *const u8), 7);\n}\n' \
    >"$dir/tests/t.rs"
tracked "$scratch/reads-a-tracked-module-of-the-build-output"
git -C "$scratch/reads-a-tracked-module-of-the-build-output" add -f perf/target/kept/read.rs
expect pass "a tracked file of the build output, its macro in a test, in cargo test" tested "$dir"
expect "    perf/target/kept/read.rs" "a tracked file of the build output, in the tree" \
    own "$scratch/reads-a-tracked-module-of-the-build-output" "$dir/Cargo.toml"
# A file outside the repository, brought in by `include!`; and files of
# the tree that git does not track, by `include_str!` and as a module.
dir=$(perfish reads-a-file-outside "")
printf 'pub fn far() {}\n' >"$scratch/far.rs"
printf 'mod outside {\n    include!("../../../far.rs");\n}\n' >>"$dir/src/lib.rs"
expect "far.rs" "a file outside the repository, which the compiler reads" \
    reads "$scratch/reads-a-file-outside" "$dir/Cargo.toml --workspace"
dir=$(perfish reads-files-git-does-not-track "")
printf 'pub fn near() {}\n' >"$dir/src/near.rs"
printf 'text\n' >"$dir/src/near.txt"
printf '#[path = "near.rs"]\nmod near;\npub const S: &str = include_str!("near.txt");\n' >>"$dir/src/lib.rs"
git -C "$scratch/reads-files-git-does-not-track" init -q
printf 'perf/src/near.rs\nperf/src/near.txt\n' \
    >>"$scratch/reads-files-git-does-not-track/.git/info/exclude"
expect "    perf/src/near.rs" "a module git does not track, which the compiler reads" \
    reads "$scratch/reads-files-git-does-not-track" "$dir/Cargo.toml --workspace"
expect "    perf/src/near.txt" "a text git does not track, which the compiler reads" \
    reads "$scratch/reads-files-git-does-not-track" "$dir/Cargo.toml --workspace"

# --- the arrows between our crates are the listed ones -------------------------

# A workspace of two crates, `ours` in `crates/ours`, whose manifest has
# the lines $2, and `other` in `crates/other`; and the arrows $3. Prints
# the tree.
two_crates() {
    local tree=$scratch/$1
    mkdir -p "$tree"
    printf '[workspace]\nresolver = "2"\nmembers = ["crates/ours", "crates/other"]\n' >"$tree/Cargo.toml"
    crate "$tree/crates/ours" ours "$2"
    crate "$tree/crates/other" other ""
    printf '%b' "$3" >"$tree/arrows.txt"
    echo "$tree"
}
# The lane as the gate calls it, on the tree $1: its lock file written
# first.
arrows() {
    (cd "$1" && cargo generate-lockfile --offline) || return 2
    arrows_are_listed "$1" "$1/arrows.txt" --manifest-path "$1/Cargo.toml"
}
while IFS='|' read -r want name lines text; do
    expect "$want" "arrows: $name" arrows "$(two_crates "arrows-$name" "$(printf '%b' "$lines")" "$text")"
done <<'CASES'
pass|a-listed-arrow|[dependencies]\nother = { path = "../other" }|ours -> other\nother ->\n
ours -> other: no line of|an-unlisted-arrow|[dependencies]\nother = { path = "../other" }|ours ->\nother ->\n
ours -> other: no line of|an-unlisted-arrow-of-another-platform-and-a-feature|[target.'cfg(windows)'.dependencies]\nother = { path = "../other", optional = true }|ours ->\nother ->\n
pass|a-listed-dev-arrow|[dev-dependencies]\nother = { path = "../other" }|ours ->\nours dev -> other\nother ->\n
ours dev -> other: no line of|an-unlisted-dev-arrow|[dev-dependencies]\nother = { path = "../other" }|ours ->\nother ->\n
ours -> other: no line of|a-dependency-a-dev-line-lets|[dependencies]\nother = { path = "../other" }|ours ->\nours dev -> other\nother ->\n
other (crates/other): no line of|a-crate-no-line-names|[dependencies]\nother = { path = "../other" }|ours -> other\nthird -> other\n
pass|folders-and-patterns|[dependencies]\nother = { path = "../other" }|# a comment\ncrates/* -> crates/oth*,\n
no arrow, or more than one|a-line-with-no-arrow|[dependencies]\nother = { path = "../other" }|ours other\nother ->\n
CASES

# The repository's own arrows, on a workspace of three crates as the
# router's are to be: `dad-venue`, `dad-testkit` on it, and `dad-store` on
# it, whose tests link the kit; and a fourth crate, `$3` in the folder $2,
# whose manifest has the lines $4. Prints the tree.
real_arrows() {
    local tree=$scratch/$1 members='"crates/venue", "crates/testkit", "crates/store"'
    mkdir -p "$tree"
    [[ -z $2 ]] || members+=", \"$2\""
    printf '[workspace]\nresolver = "2"\nmembers = [%s]\n' "$members" >"$tree/Cargo.toml"
    crate "$tree/crates/venue" dad-venue ""
    crate "$tree/crates/testkit" dad-testkit "$(printf '[dependencies]\ndad-venue = { path = "../venue" }')"
    crate "$tree/crates/store" dad-store \
        "$(printf '[dependencies]\ndad-venue = { path = "../venue" }\n\n[dev-dependencies]\ndad-testkit = { path = "../testkit" }')"
    [[ -z $2 ]] || crate "$tree/$2" "$3" "$(printf '%b' "$4")"
    echo "$tree"
}
ours_arrows() {
    (cd "$1" && cargo generate-lockfile --offline) || return 2
    arrows_are_listed "$1" checks/arrows.txt --manifest-path "$1/Cargo.toml"
}
while IFS='|' read -r want name folder crate lines; do
    expect "$want" "the repository's arrows: $name" \
        ours_arrows "$(real_arrows "real-arrows-$name" "$folder" "$crate" "$lines")"
done <<'CASES'
pass|three-crates-as-they-are-to-be|||
pass|the-binary-whose-tests-link-the-kit|bin/router|router-bin|[dev-dependencies]\ndad-testkit = { path = "../../crates/testkit" }
dad-venue-made-up dev -> dad-testkit: no line of|a-module-whose-tests-link-the-kit|venues/made-up|dad-venue-made-up|[dependencies]\ndad-venue = { path = "../../crates/venue" }\n\n[dev-dependencies]\ndad-testkit = { path = "../../crates/testkit" }
dad-made-up (crates/made-up): no line of|a-crate-of-ours-no-line-names|crates/made-up|dad-made-up|
router-tool (bin/tool): no line of|a-binary-no-line-names|bin/tool|router-tool|
CASES

# --- a module's names are in its folder ----------------------------------------

# A git checkout of two made-up modules, `venues/made-up` and
# `venues/other`, each naming itself, and a page `docs/modules.md` naming
# both; the exemptions $2; and the files $3... (`path|text`), planted. The
# names, as the tool prints them, are beside the tree, the first module's
# with another spelling it accepts. Prints the tree.
names_tree() {
    local tree=$scratch/$1/tree planted
    mkdir -p "$tree/venues/made-up/src" "$tree/venues/other/src" "$tree/docs"
    printf '//! Made Up AMM, or MadeUp.\n' >"$tree/venues/made-up/src/lib.rs"
    printf '//! Other Pool, or OtherPool, at Other1111111111111111111111111111111111111.\n' \
        >"$tree/venues/other/src/lib.rs"
    printf '# The modules\n\nMadeUp, OtherPool.\n' >"$tree/docs/modules.md"
    printf 'venues/made-up\tMadeUp\tMade Up AMM\tMadeUp111111111111111111111111111111111111\tMade-Up Pool\n' \
        >"$scratch/$1/names.txt"
    printf 'venues/other\tOtherPool\tOther Pool\tOther1111111111111111111111111111111111111\n' \
        >>"$scratch/$1/names.txt"
    printf '%b' "$2" >"$tree/names-exempt.txt"
    shift 2
    for planted in "$@"; do
        mkdir -p "$(dirname "$tree/${planted%%|*}")"
        printf '%b' "${planted#*|}" >"$tree/${planted%%|*}"
    done
    git -C "$tree" init -q && git -C "$tree" add -A || return 2
    echo "$tree"
}
named() {
    names_stay_in_their_modules "$1" "${1%/tree}/names.txt" "$1/names-exempt.txt"
}
let='docs/modules.md  # the list of the modules\n'
expect pass "names: each in its module, and a page let" named "$(names_tree names-at-home "$let")"
expect pass "names: each in its module, and a folder let" \
    named "$(names_tree names-in-a-folder-let 'docs/  # the pages\n')"
expect "crates/core/src/lib.rs names Made Up AMM, of venues/made-up, at lines: 2" \
    "names: a label planted outside the exemptions" \
    named "$(names_tree names-a-planted-label "$let" 'crates/core/src/lib.rs|//! The core.\n// As Made Up AMM does.\n')"
expect "crates/core/Cargo.toml names MadeUp111111111111111111111111111111111111" \
    "names: a program planted outside the exemptions, in a file that is not Rust" \
    named "$(names_tree names-a-planted-program "$let" 'crates/core/Cargo.toml|# MadeUp111111111111111111111111111111111111\n')"
expect "crates/core/src/lib.rs names Made-Up Pool, of venues/made-up, at lines: 1" \
    "names: another spelling planted outside the exemptions" \
    named "$(names_tree names-a-planted-alias "$let" 'crates/core/src/lib.rs|// As a Made-Up Pool does.\n')"
expect "venues/other/src/more.rs names MadeUp, of venues/made-up" "names: one module's name in another's folder" \
    named "$(names_tree names-in-another-module "$let" 'venues/other/src/more.rs|// As MadeUp does.\n')"
expect "docs/modules.md names MadeUp, of venues/made-up" "names: a page no exemption lets" \
    named "$(names_tree names-a-page-not-let "")"
expect "lets README.md, where no module is named" "names: an exemption that lets nothing" \
    named "$(names_tree names-an-exemption-too-many "${let}README.md  # the table\n")"
dir=$(names_tree names-untracked "$let")
printf '// Made Up AMM\n' >"$dir/notes.rs"
expect pass "names: a label in a file git does not track" named "$dir"
dir=$(names_tree names-none "$let")
: >"${dir%/tree}/names.txt"
expect "no module's names to hold" "names: no names" named "$dir"

# --- the numbers of private modules are the contract's ---------------------------

# A git checkout with the file $2 saying $3. Prints the tree.
numbers_tree() {
    local tree=$scratch/$1
    mkdir -p "$(dirname "$tree/$2")"
    printf '%b' "$3" >"$tree/$2"
    git -C "$tree" init -q && git -C "$tree" add -A || return 2
    echo "$tree"
}
numbers() {
    numbers_stay_private "$1" crates/venue/ seam/
}
while IFS='|' read -r want name path text; do
    expect "$want" "numbers: $name" numbers "$(numbers_tree "numbers-$name" "$path" "$text")"
done <<'CASES'
crates/core/src/lib.rs, line 2: VenueId(42)|a-private-number|crates/core/src/lib.rs|use dad_venue::VenueId;\nconst ID: VenueId = VenueId(42);\n
crates/core/src/lib.rs, line 1: VenueId(0x2A_u16)|in-hex-with-a-suffix|crates/core/src/lib.rs|const ID: VenueId = VenueId(0x2A_u16);\n
crates/core/src/lib.rs, line 1: VenueId(0o1_77)|in-octal|crates/core/src/lib.rs|const ID: VenueId = VenueId(0o1_77);\n
crates/core/src/lib.rs, line 1: VenueId(0b1101)|in-binary|crates/core/src/lib.rs|const ID: VenueId = VenueId(0b1101);\n
crates/core/tests/t.rs, line 2: VenueId( 13, )|over-lines-in-a-test|crates/core/tests/t.rs|fn id() -> VenueId {\n    VenueId(\n        13,\n    )\n}\n
crates/core/src/lib.rs, line 1: VenueId { 0: 127 }|as-a-field|crates/core/src/lib.rs|const ID: VenueId = VenueId { 0: 127 };\n
docs/private.md, line 3: VenueId(100)|in-a-page|docs/private.md|# A page\n\nA module at `VenueId(100)`.\n
pass|public-numbers-and-a-variable|crates/core/src/lib.rs|VenueId(12) VenueId(128) VenueId(0x80) VenueId(id) VenueId(1_000)\n
pass|in-the-contract|crates/venue/src/info.rs|const ID: VenueId = VenueId(42);\n
pass|in-the-made-up-build|seam/src/lib.rs|const ID: VenueId = VenueId(13);\n
CASES

# --- one licence -------------------------------------------------------------------

# A git checkout with the repository's LICENSE at its top and a workspace
# whose one crate has the manifest lines $2. Prints the tree.
licence_tree() {
    local tree=$scratch/$1
    mkdir -p "$tree"
    cp LICENSE "$tree/LICENSE" || return 2
    printf '[workspace]\nresolver = "2"\nmembers = ["ours"]\n' >"$tree/Cargo.toml"
    crate "$tree/ours" ours "$2"
    (cd "$tree" && cargo generate-lockfile --offline) || return 2
    tracked "$tree" || return 2
    echo "$tree"
}
licensed() {
    git -C "$1" add -A && one_licence "$1" "$1/Cargo.toml"
}
apache='license = "Apache-2.0"'
expect pass "licence: Apache-2.0" licensed "$(licence_tree licence-apache "$apache")"
expect "ours: its licence is MIT, and not Apache-2.0" "licence: another licence" \
    licensed "$(licence_tree licence-mit 'license = "MIT"')"
expect "ours: its licence is MIT OR Apache-2.0, and not Apache-2.0" "licence: a choice of two" \
    licensed "$(licence_tree licence-a-choice 'license = "MIT OR Apache-2.0"')"
expect "ours: its licence is none, and not Apache-2.0" "licence: none" licensed "$(licence_tree licence-none "")"
dir=$(licence_tree licence-a-file-changed "$apache")
printf '\nAnd one more condition.\n' >>"$dir/LICENSE"
expect "LICENSE is not the text of the Apache License 2.0" "licence: the file changed" licensed "$dir"
dir=$(licence_tree licence-a-second-file "$apache")
printf 'Permission is hereby granted\n' >"$dir/ours/LICENSE-MIT"
expect "    ours/LICENSE-MIT" "licence: a second file of a licence" licensed "$dir"
dir=$(licence_tree licence-an-identifier "$apache")
printf '// SPDX-License-Identifier: MIT\npub fn f() {}\n' >"$dir/ours/src/copied.rs"
expect "ours/src/copied.rs:1:// SPDX-License-Identifier: MIT" "licence: another, by its identifier" licensed "$dir"
dir=$(licence_tree licence-our-identifier "$apache")
printf '// SPDX-License-Identifier: Apache-2.0\npub fn f() {}\n' >"$dir/ours/src/ours.rs"
expect pass "licence: ours, by its identifier" licensed "$dir"
# The identifier with another licence beside ours, or in another case or
# spacing; and ours alone, closing a comment.
while IFS='|' read -r want name path text; do
    dir=$(licence_tree "licence-the-identifier-$name" "$apache")
    mkdir -p "$(dirname "$dir/$path")"
    printf '%b' "$text" >"$dir/$path"
    expect "$want" "licence: the identifier $name" licensed "$dir"
done <<'CASES'
another licence, by its identifier|with-another-licence-to-choose|ours/src/copied.rs|// SPDX-License-Identifier: Apache-2.0 OR MIT\npub fn f() {}\n
another licence, by its identifier|with-another-licence-beside|ours/src/copied.rs|// SPDX-License-Identifier: Apache-2.0 AND MIT\npub fn f() {}\n
another licence, by its identifier|in-lower-case|ours/src/copied.rs|// spdx-license-identifier: MIT\npub fn f() {}\n
another licence, by its identifier|with-a-space-before-the-colon|ours/src/copied.rs|// SPDX-License-Identifier : MIT\npub fn f() {}\n
pass|ours-closing-a-block-comment|ours/src/ours.rs|/* SPDX-License-Identifier: Apache-2.0 */\npub fn f() {}\n
pass|ours-closing-a-comment-of-a-page|docs/page.md|<!-- SPDX-License-Identifier: Apache-2.0 -->\n# A page\n
CASES
# Files of a licence, in the layouts others use.
while IFS='|' read -r name path; do
    dir=$(licence_tree "licence-a-file-$name" "$apache")
    mkdir -p "$(dirname "$dir/$path")"
    printf 'Permission is hereby granted\n' >"$dir/$path"
    expect "    $path" "licence: a file of a licence, $name" licensed "$dir"
done <<'CASES'
in-a-folder-of-licences|LICENSES/MIT.txt
of-third-parties|ours/THIRD-PARTY-LICENSES.txt
of-copyright|ours/COPYRIGHT
of-notices|NOTICES
of-a-notice|NOTICE
CASES
# A source whose name has a licence's word in it is code, not a licence.
while IFS='|' read -r name path; do
    dir=$(licence_tree "licence-a-source-$name" "$apache")
    mkdir -p "$(dirname "$dir/$path")"
    printf '//! What a feed says of a gap.\n' >"$dir/$path"
    expect pass "licence: a source, $name" licensed "$dir"
done <<'CASES'
of-gap-notices|crates/x/src/gap_notice.rs
of-notices|crates/x/src/notices.rs
of-what-is-licensed|crates/x/src/licensed.rs
CASES

# --- the workspaces are the listed ones, and the extra ones' lanes -----------------

# A git checkout with a workspace at its top and an extra one in `seam/`,
# whose crate depends on the repository's `dad-num` by its path and has
# the test $2, or none where it is empty; and the list of its
# dependencies. Prints the tree.
beside_tree() {
    local tree=$scratch/$1
    mkdir -p "$tree/checks"
    printf '[workspace]\nresolver = "2"\nmembers = ["ours"]\n' >"$tree/Cargo.toml"
    crate "$tree/ours" ours ""
    crate "$tree/seam" seam "$(printf '[dependencies]\ndad-num = { path = "%s/crates/num" }\n\n[workspace]' "$PWD")"
    printf '\npub fn one() -> u8 {\n    1\n}\n' >>"$tree/seam/src/lib.rs"
    if [[ -n $2 ]]; then
        mkdir -p "$tree/seam/tests"
        printf '%b' "$2" >"$tree/seam/tests/one.rs"
    fi
    printf 'dad-num  # what it is built on\n' >"$tree/checks/seam-dependencies.txt"
    (cd "$tree" && cargo generate-lockfile --offline && cd seam && cargo generate-lockfile --offline) || return 2
    tracked "$tree" || return 2
    echo "$tree"
}
dir=$(beside_tree beside-a-workspace "")
expect "a workspace the gate does not know: seam/Cargo.toml" "workspaces: one the gate does not know" \
    workspaces_are_listed "$dir" Cargo.toml
expect pass "workspaces: each known" workspaces_are_listed "$dir" Cargo.toml seam/Cargo.toml
expect "git tracks no manifest of it: replay/Cargo.toml" "workspaces: one known, and not there" \
    workspaces_are_listed "$dir" Cargo.toml seam/Cargo.toml replay/Cargo.toml
# A workspace written without a table `[workspace]`: an inline table, and
# a quoted key.
while IFS='|' read -r name line; do
    dir=$(beside_tree "beside-a-workspace-$name" "")
    mkdir -p "$dir/tool/src"
    printf '%s\n\n[package]\nname = "tool"\nversion = "0.1.0"\nedition = "2021"\n' "$line" >"$dir/tool/Cargo.toml"
    printf '#![forbid(unsafe_code)]\n' >"$dir/tool/src/lib.rs"
    git -C "$dir" add -A
    expect "a workspace the gate does not know: tool/Cargo.toml" "workspaces: one $name" \
        workspaces_are_listed "$dir" Cargo.toml seam/Cargo.toml
done <<'CASES'
of-an-inline-table|workspace = {}
of-a-quoted-key|["workspace"]
CASES
expect pass "extra workspaces: none" extra_workspaces "$dir"
passes='#![forbid(unsafe_code)]\n\n#[test]\nfn one() {\n    assert_eq!(seam::one(), 1);\n}\n'
expect pass "extra workspaces: one whose test passes" \
    extra_workspaces "$(beside_tree beside-a-test-that-passes "$passes")" seam
expect "!!! RED: seam: the tests" "extra workspaces: one whose test fails" \
    extra_workspaces "$(beside_tree beside-a-test-that-fails "${passes/, 1)/, 2)}")" seam
expect "!!! RED: seam: the tests" "extra workspaces: one with no test" \
    extra_workspaces "$(beside_tree beside-no-test "")" seam

# --- the gate's parts ---------------------------------------------------------

# A workflow whose matrix has the parts $1.
matrix() {
    printf '    strategy:\n      matrix:\n        part: [%s]\n' "$1" >"$scratch/checks.yml"
    parts_are_run "$scratch/checks.yml"
}
every=$(printf '%s, ' "${parts[@]}")
every=${every%, }
expect pass "parts: every one is run" matrix "$every"
expect "the workflow runs:" "parts: one is not run" matrix "${every#*, }"
expect "the workflow runs:" "parts: one the gate does not have" matrix "$every, more"

# A lane of the part $1, in a gate that runs the part $2, or all of it.
lane_of() (
    part=$1 GATE_PART=$2 failed=()
    lane "one" "${@:3}"
    ((${#failed[@]} == 0))
)
expect "!!! RED: one" "parts: a lane that fails, in the whole gate" lane_of quick "" false
expect "!!! RED: one" "parts: a lane that fails, in its part" lane_of "tree quick" quick false
expect pass "parts: a lane of another part" lane_of tree quick false
expect "the gate has no part more" "parts: a lane of a part that is not there" lane_of "quick more" tree true
expect "the gate has no part none" "parts: a lane of no part" lane_of "" quick true
expect "the gate has no part more" "parts: a gate asked for a part that is not there" \
    env -u GATE_LANES_ONLY GATE_PART=more checks/gate.sh

# The groups of the proofs hold each test of the bench, once: what each
# would hand `cargo test` is read, and nothing is run.
in_groups() (
    runs_tests() { printf '%s\n' "$@" | grep -A1 -xF -- --test | grep -vE '^--' || true; }
    cargo() { [[ $1 == test ]] || command cargo "$@"; }
    long_proofs+=("$@")
    for ((group = 1; group <= proofs; group++)); do
        proofs_of_group "$group" || exit 1
    done | tee "$scratch/groups"
    ((PIPESTATUS[0] == 0)) || exit 1
    diff <(LC_ALL=C sort "$scratch/groups") \
        <(git ls-files 'conformance/tests/*.rs' | sed 's|.*/||; s|\.rs$||' | LC_ALL=C sort)
)
expect pass "proofs: each test is in one group" in_groups
expect "the bench has no such test" "proofs: a long one that is not there" in_groups no_such_test

if ((wrong)); then
    echo "$wrong lanes did not answer as they should"
    exit 1
fi
echo "every lane answered as it should"
