# The swap program

`swap` runs the instructions assembled by the router. Its only venue-specific
state is a registry in the config of each deploy. See [the specification](SPEC.md)
for the wire, authorization and runtime checks.

## Build

On Linux, install the **v1.56** platform-tools from Anza. For example, with
`cargo-build-sbf` **4.2.0**, `cargo-build-sbf --install-only --tools-version
v1.56` installs the tools without building a program. From the repository root:

```sh
# Once, if the locked dependencies are not already in your Cargo cache:
cargo fetch --locked --manifest-path program/Cargo.toml
# Then offline:
program/build.sh
```

The build uses the compiler, linker and object copier from that toolchain
(`PLATFORM_TOOLS` can point to the extracted `platform-tools` directory).
It builds the locked workspace in SBPFv3 and strips the ELF without running
`cargo-build-sbf`'s keypair-generating post-processing. It does not read any
keys, contact an RPC endpoint, or deploy. Its output is
`program/target/swap_program.so`, held to the length and SHA-256 in
[`build.txt`](build.txt): the identity the offline proofs load the program
by. The compiler records panic locations, so moving a line of code changes
the identity even where behavior does not change; a change of the source
goes with its new `build.txt` in the same commit.

The same bytes come out of `cargo build-sbf --arch v3` (cargo-build-sbf
4.2.0, whose default tools are v1.56), and so out of the Solana
Foundation's verifiable-build image, with no toolchain installed:

```sh
docker run --rm -v "$PWD":/build -w /build \
    solanafoundation/solana-verifiable-build:4.2.2 \
    cargo build-sbf --arch v3 --manifest-path program/swap/Cargo.toml \
    --sbf-out-dir /build/out -- --locked
sha256sum out/swap_program.so
```

`cargo build-sbf` also writes a new program keypair beside the ELF; it is
not the address of any deploy, and nothing should be deployed with it.

## The recorded deploy

The executable at the reference address was deployed at slot
**480,401,259**, ELF **182,960 bytes**, SHA-256
`e88f9e2f1cd9eae695bf5afd0437107ff2cc9d0bdb10eb07f4288b76f2dbc81b`
([its case](../conformance/cases/swap-deploy/case.txt)), the build
[`build.txt`](build.txt) names. Compare the executable, not the
upgradeable loader header or reserved trailing space. The ProgramData
account is 183,005 bytes; after its 45-byte header the ELF has a capacity
of 182,960 bytes. A router accepts that build there
(`dad_verify::SWAP_BUILDS`).

That build shares a group that is not all constant products by
sixteenths, walks a concentrated candidate across up to two ticks, prices
a pair of liquidity bins and weighs the split's own shares (SPEC §4.6.1
and §19, rules 8 to 11). Its deploy extended the ProgramData by 31,088
bytes (`ExtendProgram`) before the upgrade from a buffer.

Before it, from slot 479,858,028, the address ran `f0f88aed…` (151,872
bytes, in a ProgramData of 151,917 bytes), which added `JIT` groups and
the dividing patch (SPEC §4.6.1, §4.5 and §19, rules 6 and 7); from slot
477,730,301 it ran `c084aa34…` (75,456 bytes).

## Offline proofs

Use the non-swap venue executables listed in the
[conformance fixtures](../conformance/README.md). Put the rebuilt swap ELF in
that same local cache under its SHA-256 name, then run the route tests:

```sh
image=$(program/build.sh) &&
mkdir -p conformance/programs &&
for elf in "$image" program/target/swap_stub_venue.so; do
    hash=$(sha256sum "$elf") && cp "$elf" "conformance/programs/${hash%% *}.so"
done &&
env -u DAD_CONFORMANCE_RPC cargo test --locked \
    --manifest-path conformance/Cargo.toml --test 'route*' --test swap_corpus \
    --test swap_edges -- --include-ignored
```

The route tests cover exact-in, exact-out, a split and fallback to a direct
single-pool instruction when a config has no row. The config proof also loads
this ELF at a second address and rehearses a protocol row there: it
initializes that deploy, writes one row, adds a module's row with
[the admin tool](admin) at `n_slots`, reads the row back and compares it with
the module's byte for byte, then lands a route through that slot on that
deploy. LiteSVM runs these in the process with synthetic accounts and no
signing key. The proof does not read, or make a claim about, the live config.

### The frozen corpus

`conformance/swap-corpus` holds 107 `SWAP` instructions, byte for byte, and
what each must do: land with the balance changes written down, or be refused
with its exact error, by `swap` before or after any CPI, or by the venue. They
run on one scene made in `conformance/tests/swap_corpus.rs` (a fixed account
table and a four-row config) against this executable and a test-only venue,
`program/stub-venue`, which `build.sh` builds beside it into
`program/target/swap_stub_venue.so` and which the proof loads by its hash. The
venue's first data byte picks an honest swap or one of its misbehaviours; it is
never given a row in a real deploy. The corpus is the wire's compatibility
contract: its bytes change only with a deliberate change of contract, built
and proved as a new executable.

## The admin tool

`program/admin` makes the admin instructions and compares rows. It reads no
key, signs nothing and sends nothing: it prints an instruction's program,
accounts and data, and whoever holds the authority signs it elsewhere.
Addresses are public keys in base58. A module is named by its venue ID or its
name, as `modules` lists them.

```sh
admin() { cargo run --locked -q -p dad-swap-admin --features cli -- "$@"; }
admin modules                  # the public modules: venue ID, name, program
admin row <module>             # the module's 96-byte row, in hex
admin compare <module> <hex>   # with a row, or a config account (`-`: stdin)
admin set-venue <program> <admin> <slot> <module>
admin init-config <program> <authority> <fee-authority> \
    <max-fee-bps> <max-slack-bps> <flags>
admin set-params <program> <admin> <fee-authority> \
    <max-fee-bps> <max-slack-bps> <flags>
admin set-pause <program> <admin> <on | off>
```

`compare` takes a 96-byte row, or a whole config account, whose live row of
the module's program it reads. It names every differing byte and its field,
and exits with 1 if any differs. `init-config` and `set-params` refuse
parameters the program refuses and set the canonical Token-2022 extension
denylist. `flags` is the sum of `FEE_PINNED` (2) and `IX_GUARD_OFF` (4), and,
in `init-config` only, `PAUSED` (1): after it only `set-pause` writes the
pause, and nothing else. `set-venue` also updates a live row, whose venue
number may change to one no other live row holds.

## Deploys, fees and protocol rows

Upgrade authority can change the executable. Config admin can change the
registry and config parameters. They are separate roles, each held by a
single key outside the repository; initializing a deploy requires its
upgrade authority. At the reference deploy one key holds both, held by the
maintainers: `d7yEmvVxZqY3AyV9kYdKWWnvnQB1AUKrzQWmuGpfDAD`, the upgrade
authority its ProgramData names and the admin its config names, as anyone
can read on chain. No multisig stands behind either role.
Users who do not want to depend on either role can run the same ELF at a
separate address, with their own authorities and config. Give the router the
address and config of that deploy; only its live rows are usable through it.

The reference service's policy is **no operator fee on outside calls**. A
caller may request an integrator fee on a routed instruction; the executable
has no default fee. `max_fee_bps` is a ceiling, not a fee. With `FEE_PINNED`
the deploy restricts a requested fee to `fee_authority`; it still does not
charge if no fee was requested. A direct single-pool instruction does not use
this fee mechanism.

Once a protocol module is merged and stable:

1. Print the module's row with `admin row <module>`, which encodes
   `Venue::row()` for `Venue::info()`. Compare it with any existing live row
   using `admin compare`. Have another maintainer check the program address,
   venue ID, caps and minimum rules.
2. Rehearse on the offline bench using the intended deploy's config layout,
   as the config proof does. For a new entry, use `SET_VENUE` at `n_slots`,
   if it is below 105 (`admin set-venue`). Never recycle a tombstone. A config
   edit is not an executable upgrade.
3. Read back the resulting row and compare it with the module's using
   `admin compare`. Check that routes use the intended deploy and slot. An
   authorized config admin signs and applies a production registration
   separately; these build and proof steps do not apply it.
4. Once the reference deploy holds the row, record it, its slot and its
   96 bytes in hexadecimal, in
   [`conformance/cases/swap-deploy/rows.txt`](../conformance/cases/swap-deploy/rows.txt):
   the bench holds every public module's row to the row recorded for its
   program (`conformance/tests/swap_edges.rs`), so a module whose row
   changes is red until the deploy's row is written again.
