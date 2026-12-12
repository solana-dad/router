# The deploy of the `swap` program

Every route the router builds goes through the `swap` program: one
instruction that runs the route's legs, each the venue's own swap, and
holds the trader to what the route was quoted at. The program runs at any
address its operator deploys it at, each deploy with its own config, its
own admin and its own upgrade authority. A router routes through the one
`swap.program` names: the reference deploy,
`DADMMjfNnY6z8H9h9RfHZ9tfarBySsj4Yb65qLyKJDAD`, unless told otherwise.
Anyone who prefers not to rely on the reference deploy deploys the same
build at an address of their own, writes its config, and points their
routers at it.

## What the router follows

Two accounts derived from the program's address:

- **the config**, the program's `[b"config"]`: the venues the deploy
  routes through, one row a venue (its program, its number, its limits,
  where a minimum in its instruction is a real one), the ceilings of the
  fee and of the slack, the Token-2022 extensions it refuses, and its
  pause;
- **the program data**, where the upgradeable loader keeps the program's
  code: the executable the deploy runs, and its length, which is what a
  transaction loads for the program.

Neither is the store's: no venue claims them, and a repair of the store
never names them. Each is asked of the feed by its address and told to the
router with every account the writer applies; and both are read again from
the node, in one call: at the start, every 60 s, and as soon as the repair
of a hole in the feed is done. A pause, a row or an upgrade written while
the feed was cut is so seen once the hole is repaired, at the latest a
minute later. Where the call fails, each account is read alone, asked
again every 10 s until it answers, holding back no other.

A write of the feed is taken at the slot held or a later one: writes of
one slot come in the stream's order, the last the one that stays. A read
is taken only at a later slot than the one held, as the store takes one: a
node may answer for a slot before it ran the write the feed gave of it. A
read that fails changes nothing: the last good state stays.

**Once a change.** A write of the config whose owner, presence or bytes
differ from the last is read once, into one value: the bytes the assembler
builds from, whether the program and this build read it, its pause, and
the venues of the build that have a live row in it. A cell holds that value
until the next change. A build borrows it and copies nothing; a write of
the same bytes at a later slot reads nothing again
(`dad_router_swap_config_read_total` counts the reads).

## What each state does

| The deploy | `/ready` | A build through the program |
|---|---|---|
| config not read yet, not on chain, not owned by the program, of a length or a layout this build does not read, or whose bump does not derive its address (the program derives it again at every call) | red `swap_config_unusable`, saying which | 503 `swap_config_unusable` |
| config paused | green | 503, `swap is paused on chain` |
| program data not read yet, not on chain, or holding no executable | red `swap_program_unverified` whatever the setting: there is no image to load, and no build declares one of no bytes | 503 `swap_program_unverified` |
| program data holding a build the router does not accept, or being hashed | `swap.on_unverified = stop` (the default): red `swap_program_unverified`, and no route goes through the program; `warn`: the warning `unverified:swap`, and routes go on | `stop`: 503 `swap_program_unverified` |

Red is a gate: while the deploy is red, every quote and every build is
answered 503, a direct single step too. A router that cannot read the
config of the deploy it was told to use says so at once rather than answer
with routes it cannot build.

**Rows.** A route through the program takes only venues with a live row in
the deploy's config, one the program runs (not a tombstone, not a row that
says its program holds funds between two calls). A venue of the build with
no row there is served on its own single steps, as the venue's own swap,
never in a route. A deploy's operator writes a venue's row once its module
is stable; rows are never reused, so a row written in haste is a row lost.

## The builds a router accepts

The executable in the program data is read past the loader's header, up to
the end of the ELF (the zeros after it are not hashed), and named by its
SHA-256. A write of the program data marks the deploy unverified in the
slot it was written at, before the hash; the hash lifts the mark when it
is one the router accepts:

- always, the build deployed at the reference deploy:
  `e88f9e2f1cd9eae695bf5afd0437107ff2cc9d0bdb10eb07f4288b76f2dbc81b`,
  deployed at slot 480,401,259 at the reference deploy
  (`dad_verify::SWAP_BUILDS`): `swap.accept_builds = repository`, the
  default;
- and those `swap.accept_builds` lists, by their hashes, beside them.

The same build deployed at another address is the same program, accepted
by its hash wherever it runs.

**A redeploy of the program.** Before a new build is deployed, every router
that routes through the deploy is given its hash: `swap.accept_builds =
<new>` (the repository's stay accepted). Then the build is deployed; each
router marks the deploy unverified for the time of its hash (about ten
milliseconds a megabyte), and accepts it. The repository then names the new
build among its own, and the routers go back to `repository` with the
release that does. A router that was not told turns red at the deploy,
under `stop`, until it is. A deploy that runs another build than the
repository's from the start (an operator's own) is listed the same way.

**Redeploy with the instruction guard on.** Roll out builders that read
`IX_GUARD_OFF` and, with that bit clear, name the read-only Instructions
sysvar on every `swap` instruction before upgrading the executable.
Accepting its new hash alone is not enough. Builds issued without the
sysvar must be rebuilt: the new executable refuses them with
`Coverage(6)` even when their wire did not ask for the guard. Use the
recorded executable for parity replays of those old builds, not the
bench's source-built default. To rehearse newly assembled builds:

```sh
cargo test --manifest-path conformance/Cargo.toml --test route_allowance \
  a_guarded_pumpswap_sale_names_the_sysvar_and_pays_its_quote
```

This runs on the source build by default. Run it again with
`DAD_CONFORMANCE_UPGRADE=<swap program>=<recorded hash>` for the recorded
build.

## Metrics

| Series | What it says |
|---|---|
| `dad_router_swap_config_usable` | 1 where the config is read and usable |
| `dad_router_swap_paused` | 1 where the config is paused |
| `dad_router_swap_rows` | the venues of the build with a live row in the config |
| `dad_router_swap_program_unverified` | 1 where the executable is not a build the router accepts, or not read yet |
| `dad_router_swap_config_read_total` | the config's changes read: once a change |

## What it costs

The reads every 60 s are of the deploy's two accounts alone: its config
(10,208 bytes) and its program data (183,005 bytes at the reference
deploy), under 200 KB a minute. The venues' program data, some of it
10 MiB an account, is read at the start and after a hole's repair only,
never on a timer ([when a venue upgrades its program](upgrade.md)).

**Open.** Where a provider's largest message is smaller than a venue's
program data account, its feed does not carry that program's writes, and
an upgrade is seen only at the next hole's repair or the next start. A
check on a timer of the head of the account alone (its first 45 bytes, the
slot of its deploy) would cost a few bytes; it waits for a reader call that
reads part of an account, which the reader's contract does not have yet.
