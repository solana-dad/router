#!/usr/bin/env bash
# Build the program's executable without invoking a deploy or key generator,
# and hold it to the identity `build.txt` gives.
set -euo pipefail
cd "$(dirname "$0")"

# cargo-build-sbf 4.2.0 uses this toolchain, but its finalization creates a
# keypair. Run the same compilation and strip steps directly instead.
tools=${PLATFORM_TOOLS:-"$HOME/.cache/solana/v1.56/platform-tools"}
tools=$(cd "$tools" && pwd -P)
export PATH="$tools/llvm/bin:$PATH" RUSTC="$tools/rust/bin/rustc"
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
export CARGO_TARGET_SBPFV3_SOLANA_SOLANA_RUSTFLAGS='-Zremap-cwd-prefix= -C llvm-args=-sbf-stack-size=4096 -C link-arg=-z -C link-arg=defs'
export CARGO_TARGET_DIR="$PWD/target"

"$tools/rust/bin/cargo" build --locked --offline --release --target sbpfv3-solana-solana >&2
image="$CARGO_TARGET_DIR/swap_program.so"
stripped="$CARGO_TARGET_DIR/swap_program.stripped.so"
"$tools/llvm/bin/llvm-objcopy" --strip-all \
    "$CARGO_TARGET_DIR/sbpfv3-solana-solana/release/swap_program.so" "$stripped"

# The identity the offline proofs load the program by: its length and
# SHA-256. The recorded deploy's (`../conformance/cases/swap-deploy`) is
# another executable, built from the tree the README names.
read -r size expected < <(awk '$1 == "swap" {print $2, $3}' build.txt)
read -r actual _ < <(sha256sum "$stripped")
actual_size=$(wc -c < "$stripped")
if [[ $actual_size != "$size" || $actual != "$expected" ]]; then
    printf 'swap build: expected %s (%s bytes), got %s (%s bytes)\n' \
        "$expected" "$size" "$actual" "$actual_size" >&2
    exit 1
fi
mv -- "$stripped" "$image"
printf 'swap build: %s (%s bytes)\n' "$actual" "$size" >&2

# The test-only venue the corpus calls, from the same build. Its identity
# is held by the corpus proof, which loads it by its SHA-256.
stub="$CARGO_TARGET_DIR/swap_stub_venue.so"
"$tools/llvm/bin/llvm-objcopy" --strip-all \
    "$CARGO_TARGET_DIR/sbpfv3-solana-solana/release/swap_stub_venue.so" "$stub"
read -r stub_sha _ < <(sha256sum "$stub")
printf 'stub venue build: %s (%s bytes), %s\n' "$stub_sha" "$(wc -c < "$stub")" "$stub" >&2
printf '%s\n' "$image"
