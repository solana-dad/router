# When a program upgrades

A module's quotes are what its venue's program pays only for the builds of
the program the module was proved on: its conformance proofs ran them, and
it names each in `Info::proved` by the SHA-256 of its executable. A venue
that upgrades its program may pay otherwise from the next slot on, and
nothing in its pools' bytes says so; a token program that upgrades may
move tokens otherwise under every venue. The router notices in the slot of
the upgrade and builds nothing through the program until the build is
proved; the repository is told within the hour, and an upgrade that
changes nothing the router depends on is proved by a machine and accepted
by running routers without a person deciding it.

## What the router does

The router follows, for each venue, its module's program and every other
program its swap loads that the module names a build of (a program its
quotes do not depend on, which the module names no build of, is not
followed); and the token programs `dad-tx` writes instructions for under
the upgradeable loader, SPL Token and Token-2022, at the builds
`dad_verify::TOKEN_BUILDS` names, the ones every case of the bench runs. A
program under a loader that cannot upgrade (the associated token program,
the memo program) is not followed: its code cannot change.

Each is followed by the account an upgrade writes: its data account under
the upgradeable loader, which holds the code behind a header, not the
program's own account, which an upgrade leaves as it was. That account is
not the store's, and a repair of the store never names it: it is asked of
the feed by its address, and read again from the node at the start and as
soon as the repair of a hole in the feed is done, the one way the feed can
miss a write of it. It is not read on a timer (see [the
deploy](deploy.md)).

**The headers are read first**, one call for all of them: the 45 bytes
before the code, which say the slot of the deploy. Only an upgrade writes a
program's code, it writes its slot with it, and the loader takes at most
one a slot; so where that slot is the one a proved build was deployed at (a
module names each of its builds with it), the program runs that build, and
its code, up to 10 MiB, is not read. The code of any other is read whole
and hashed: an upgrade, a build an operator accepts by its hash, a node
that does not serve part of an account.

Those reads are one call for all; where it fails, each account is read
alone, asked again every 10 s, holding back no other. A program's data
that one answer of the endpoint cannot hold (a program takes up to
10 MiB; solana.dad refuses an answer past one MiB, and its keyless
endpoint past half of one) is read alone in parts of 256 KiB
(`dataSlice`), and held only where its header, read again after the
last part, did not change. The reader keeps what it so read: the next
read of that account is of its header alone, one call, and where the
header and the length are the same it answers the bytes kept, at that
call's slot. A read is taken only
at a later slot than the one held; one that finds the deploy held (the
same slot of deploy in its header, the same length) is the same build, and
marks nothing: only an upgrade writes a program's code, with its slot, at
most once a slot.

- A write of it makes the venue, or the token program, **unverified at
  once, in that slot**, before anything is hashed.
- The executable is read past the header, up to the end of the ELF (the
  zeros after it are not hashed), and hashed on a blocking thread, about
  ten milliseconds a megabyte, never on the writer's thread.
- A hash its module names (for a token program, `TOKEN_BUILDS`) lifts the
  mark (`verified`); one the operator accepts lifts it too, said so
  (`accepted`). Any other keeps it, with the hash and the slot. A write
  older than the one held, or the hash of a write a later one replaced (of
  the same slot too), changes nothing.
- A request reads which venues and token programs are held out in one load:
  the guard replaces what it publishes when a verdict changes.

What an unverified venue does is `verify.on_unverified`:

| Setting | Quotes and builds | `/ready` |
|---|---|---|
| `stop` (the default) | left out of every route, quote and build; a plan pinned through it is answered 409 `venue_unverified` | the warnings `held_out:<venue>` and `unverified:<venue>`, never red |
| `warn` | quoted and built as before, **on a program the router has not proved**; each of its steps says `unverified: true` | the warning `unverified:<venue>`, never red |

`warn` is an operator's explicit choice: a router under it quotes and
builds through a program whose build nothing proved, and its trades may
pay otherwise than quoted, or fail, until the build is proved.

**A build checks the guard in the same load it builds from.** The router
checks a plan before anything is read for it, and checks it again where
its instructions are made, from the one load of the guard's verdicts they
are made in: a venue whose program is written while the build reads the
wallet or waits for a coin is not built through. A route the search
served before the write is not built either.

**A cold quote checks again after the wait.** The venues held out are taken
before the read. Where the answer then steps through a venue that the wait
held out, the quote is searched again on the venues held out now, and that
search keeps the request's deadline and the light profile's freshness
check: a pool the feed does not follow, older than eight slots, is read or
the quote is refused. The answer that check and discovery end on, after
their own waits, is checked the same way, and searched again while the
deadline lasts. The venue held out is not served. Another pool of the
same pair still is, where that check passes. Every wait of the quote ends
at its deadline, the writer's publication of what was read included.

**A token program.** Under `stop`, while SPL Token or Token-2022 runs a
build no list accepts, every route whose legs move a token of it is held
out: a quote that would serve one, and a build of one, is answered 409
`token_program_unverified`, naming the program; the answers it took are
counted (`dad_router_routes_held_token_program_total`), and
`dad_router_token_program_unverified{program}` is 1. `/ready` warns
`held_out:<program>` and `unverified:<program>` (`SplToken`, `Token2022`).
A known upgrade is never red, and neither is one of the two programs never
read while the other was: the routes that do not move the held program's
tokens stay, which on the recorded market is the 11 pools of Token-2022
when SPL Token is the one held, and the 99 when it is the other way. While
every token program was never read, past the warm-up, under `stop`,
`/ready` is red `programs_unread`: every token route is held out and
nothing was read of the programs that move them.
An upgrade of SPL Token holds out nearly everything, for wrapped SOL and
USDC are its tokens: of the 154 pools the bench has recorded it holds out
143, all but the 11 that trade two coins of Token-2022; an upgrade of
Token-2022 holds out 55 (`conformance/tests/upgrade.rs`, each pool traded
each way). Under `warn` a token program is warned of alone.

**The bytes a transaction loads.** A program counts in the
`loadedAccountsDataSizeLimit` a build declares at the larger of the image
its module (or `dad-tx`) declares and the length of the account its code
is in, as the guard read it for the build it runs, in the same load: a
program deployed again in a longer account, a build accepted among them,
loads all of it. Under `stop` only builds proved or accepted run routes.

**At the start**, until every program was read once, or for 60 s at most,
the router is red `programs_unread`: it does not say it is ready on venues
it knows nothing of. A program still not read then leaves its venue (or
its token program) unverified, warned of or held out as above, and the
reads go on. Under `stop`, while every venue is held out for want of a
read (none of its programs read), the router stays red `programs_unread`:
it does not say it is ready on a market it holds wholly out. A venue held
out for a build its module was not proved on does not count, and nor does a
token program. The token programs are judged on their own: while every one
of them was never read, the router stays red, as above.

`dad_router_venue_unverified{venue}` is 1 while a venue is unverified, its
program not read yet included; `dad_router_venue_programs_unread` counts
the programs never read since the start; `dad_router_verify_accepted_builds`
is how many builds the operator accepts. The deploy of the `swap` program
is held to its own builds the same way, with its own setting and a red of
its own: see [the deploy](deploy.md).

## A build the router proves itself

Under `verify.on_unverified = stop`, with `verify.own_proof` on (the
default), a venue held out for a build no list names comes back by itself,
pool by pool, as this router sees that it trades on the new build. What it
looks at is all after the upgrade:

- **The prices.** Twenty trades of other people on the new build, five of
  each side, quoted as well as on the build before (below). A trade counts
  where a basis point less in moves the quote by more than four atoms, the
  rounding: in one of a few atoms, or one that takes all a pool has, what
  the build charges does not show.
- **Each pool.** A trade of each side on it, quoted to the rounding, or no
  further off than the venue was, and our own swaps on it: from those trades, half of what the trader received traded back and a
  tenth of what it gave traded again, exact in and, where the pool quotes
  it, exact out. Each is built as any build is, through the `swap` program,
  and run by the node with `simulateTransaction`: **nothing is signed or
  sent**. It has to run with a tenth of its compute limit to spare; and,
  where the program prices the one who calls it, within two basis points of
  its quote, for the trades of others do not show what it asks of ours.

**Only the pools that showed it are served.** Any other pool of the venue
is in no route, and a plan pinned through one is answered 409
`venue_unverified`. An upgrade can refuse a kind of pool it took before:
no trade lands on such a pool, and it stays out, without the router
knowing why. A pool nobody trades waits for its first trade. The rest of
the venue waits for no one: pools come in as they are shown, until a list
names the build and the venue is served whole.

Until it is back, `/ready` says in the detail of `held_out:<venue>` what is
missing: the fills priced of those asked for, the swaps of ours that fail
and why, the node where it simulates none.

Once it is, `/ready` warns `own_proof:<venue>` with the pools in, each
step through the venue says `unverified: true`, and each leg is declared a
quarter and 5,000 compute units more than its model says, for the model
was measured on the build before.

A venue that loads two programs, both on builds no list names, proves them
together.

**As well as on the build before.** While a venue runs a build a list
names, the router keeps how far its quotes were over what each side of the
trades was paid, and how far under. On the new build:

- a quote off by a basis point or more, by a gap that fewer than one fill
  in a thousand had, is a wrong price, whatever the self-check's bar
  forgives the venue: in a venue the module quotes exact, any; in one it
  quotes 1 to 2 basis points off, one of 3. With nothing known of the build
  before, any is. One under five basis points is passed over where some
  hundred fills say it is about as rare on the new build;
- what the quotes of a side are off by on average is no more than it was,
  but for a tenth of a basis point over what is paid, a whole one under it,
  and what the chance of the fills seen makes of it;
- the trades no price is read of (the module prices none, or no fill is
  read) are no more of a hundred than they were, by twenty, nor by half of
  those that were read; or than fifty, with nothing known. The build does
  not come in before its trades are enough to say so. A venue served is not
  taken out for these: anybody can send them.

A venue whose quotes had a gap is asked for ten times the trades. One that
fails the last two stays out, with `build_refused:<venue>` and the numbers,
until its trades say otherwise.

**A wrong price**, as above or a fill of any size past the model's bar,
takes the whole venue out at once, with the warning
`build_refused:<venue>` and why, on trial or served. Past the bar, the pool
it was on is never served on that build. The rest is shown again from
nothing, on ten times the trades: two hundred, fifty of each side; and on
two thousand once a second price was wrong.
**Our swaps** refuse the venue where one kind of them runs on no pool
and fails on three, of two wallets, until one runs.

What was proved is kept in `state.dir`, in the file `proved-builds`: a
line for each pool, of the venue's identifier, the SHA-256 of the
executable (two joined by `+` where both are new) and the pool's address,
and `wrong` after it where the pool priced wrong; one with `was` in the
pool's place, of how the venue was quoted before and how many gaps it had
not took it out; and one for each venue with `listed` in the builds' place,
of how it is quoted on the builds a list names, written every five minutes
and at the stop, and begun again where its module names other builds or is
of another revision (`Venue::revision`, raised where a module is corrected
on the builds it named already), as is the one with `was`. A router that starts again on it serves the pools shown at
once, and those `wrong` never: where the module was at fault and not the
build, take their lines and the one with `was` out, the router stopped, or
name the build. Without the file, all is proved again, and nothing is known
of the builds before.

What this does not prove: the token programs and the `swap` program; a
venue whose trades the self-check cannot judge, or that nobody trades; one
pool, or one size of trade, priced worse within the gaps its venue had, or
by under five basis points on three trades in a thousand; and
anything where the node serves no `simulateTransaction` or the feed no
transactions. All of these stay held out, as with `verify.own_proof` off,
until a build is accepted by hand.

While a venue is on trial the self-check keeps the states of every pool,
as with `selfcheck.sample = 1`, within `selfcheck.kept_mib`: a pool out of
the sample would never be shown.

## Accepting a build without a restart

`verify.accept` lists builds an operator accepts beside the ones the
modules name, by the SHA-256 of their executable. `verify.accept_file`
names a file of more, one SHA-256 a line (an empty line, or one that
starts with `#`, says nothing), which the router reads at the start (a
line that does not read stops it) and **again every 2 s** while it runs:
where what it holds changed, the guard takes the new list and judges every
venue and token program again on it, under the same lock as a write, and
what a request loads is replaced. A build written into the file is
accepted within seconds; one taken out of it is held out again. A file
that no longer reads (gone, or a line that is no SHA-256) keeps the list
it last gave, with the warning `accept_unread` and
`dad_router_verify_accept_file_unread` 1, until it reads again.

## The watch

`checks/program-watch` is what a maintainer's runner calls once an hour,
[Program watch](../.github/workflows/program-watch.yml) at minute 17, on the
maintainers' runner while the repository is private:

```
DAD_PROGRAM_WATCH_RPC=<a node's URL> cargo run --release -p dad-program-watch
```

Its list is the modules' own: the programs each public module is held to,
with the builds it names, the token programs with `TOKEN_BUILDS`, and the
reference deploy of the `swap` program with the repository's builds.
Nothing is kept by hand: a module added to the repository is watched with
no change to the watch. It reads the head of each program's data account
in one call (the slot of its deploy); a program deployed at the slot of a
build every module following it names runs that build, since only an
upgrade writes a program's code and it writes the slot with it, at most
once a slot. Any other is read whole and hashed; where the node refuses
an answer that long (rpc.solana.dad refuses one past a few MiB), in parts
of 1 MiB, kept only where its header did not change between the first
and a read after the last. The URL is read from the environment, never
from the command line: the workflow takes it from the secret
`DAD_PROGRAM_WATCH_RPC`, and a public node's where none is set.

Where a program runs a build a list following it does not name, it prints
the issue to open (its title, an empty line, its body: the program, the
modules not proved on what it runs, the build's hash, the slot of its
deploy, its length) and ends with status 1; the runner opens the issue and
runs the proof below, whose verdict it adds to the issue. A build an open
issue names already is neither written nor proved again. Status 0: every program runs a build its lists name.
Status 2: the node did not answer, or no module follows the program
(nothing would run the build, and no verdict is given).

The proof runs the build the cases were proved on beside the new one,
and from the slot of the upgrade the chain serves the new one only. So
the watch keeps every build a case names: on GitHub's runner, which
keeps nothing between runs, in an Actions cache it restores every hour
and saves again where it read a build from the chain (one the cases name
and the cache does not hold yet, while the chain still runs it); on a
runner of the maintainers', in its folder of programs. A build that is
held nowhere is not proved: the verdict says which.

## The proof of a new build

```
DAD_CONFORMANCE_RPC=<a node's URL> cargo run --release --manifest-path conformance/Cargo.toml --bin prove
cargo run --release --manifest-path conformance/Cargo.toml --bin prove -- <program> <sha256> <slot>
```

With a node and no argument, the tool reads every program a module or
`TOKEN_BUILDS` follows; for each whose build no list names it keeps the
executable under its hash, held to it, and proves it. Given a program, a
build held in `conformance/programs/` and the slot of its deploy, it
proves that one. The proof (`dad_conformance::prove`):

- **The differential.** The same trades are run through the proved build
  and the new one, from the same state, and everything the router
  depends on is compared: the runtime's answer (its error, and the
  program whose error it is); every account the transaction names, its
  lamports, its length and its bytes; the events the router reads back,
  what the programs logged as data, returned, or called with their data
  (an event a program logs by calling itself among them); and the
  compute, held on the new build to what the module declares. The trades
  are:
  - on every recorded case of every module that follows the program
    (every module, for a token program), every pool each way and in each
    mode the module builds, a ladder of amounts and eight more drawn by
    their length in bits, each held on the new build to everything a swap
    is held to where it is on the proved one (`trades:<module>`);
  - each module's own proofs, its search grids among them, its decoder's,
    the route proofs, the compute proof of every module and, for a token
    program, the token proofs, each run once on the builds the cases name
    and once with the new build in their place (`DAD_CONFORMANCE_UPGRADE`),
    every transaction the bench sends written down
    (`DAD_CONFORMANCE_TRANSCRIPT`) and the two transcripts compared ask by
    ask (`proofs:<file>`). The route proofs (`proofs:route_legs`) run every
    venue's leg inside a route, called by the `swap` program as the router
    builds it: a build that answers otherwise only when another program
    calls it is met there, and a route's bench loads the build
    `DAD_CONFORMANCE_UPGRADE` names. A proof that pins a number the new
    build moves fails, and the build differs. A program no module follows
    has no piece and no verdict.
- **Fresh cases** (`fresh:<module>`): every case of those modules recorded
  again at a fresh slot, on the new build, and the trades run on them,
  held to every proof: a layout the new build writes that the recorded
  states do not hold (an account made longer) is met there. Without a
  node, a folder of cases recorded on the new build may be given
  (`DAD_PROVE_FRESH`); with neither, the piece is not run.

**`equivalent`** (status 0): nothing differs anywhere, and every proof
passes. The tool prints the `ProgramBuild::new(..)` line for the module's
`Info::proved`, the counts it compared (for the release's commit), and the
`accept:` line, the hash a running router's `verify.accept_file` takes to
lift the hold within seconds. **`differs`** (status 1): the first trades
that differ, by piece; the venue stays held until a release changes the
module. **`undecided`** (status 3): a piece not run yet.

It runs in pieces, each one's word kept in the work folder
(`DAD_PROVE_WORK`, or `conformance/target/prove`), so that a run stopped
goes on where it was, and `DAD_PROVE_PIECES` names the pieces to run now:
on a machine shared with others it runs one piece at a time; on a runner
it is plain CPU, every piece at once. A runner needs the repository, the
toolchain, the executables the cases name (`cargo run --bin fetch`), a
node's URL in `DAD_CONFORMANCE_RPC` for the new build and the fresh cases,
a few GB of disk for the bench's target folder and the transcripts, and
no key: nothing is sent to a chain.

## Recorded proofs and the finalized check

`conformance/cases` is the historical corpus. Its executables are held by
SHA-256 and length, and the complete proof suite still uses those bytes and
those accounts. `conformance/live-cases` contains refreshed records of
cases whose programs changed. It is an overlay, not an exemption: the
finalized check reads every case, including unchanged records, and no
refreshed case can drop an account or program named by its historical
counterpart. A missing refresh still leaves the stale record to fail.

`cargo run --locked --manifest-path conformance/Cargo.toml --bin fetch --
--live` requires `DAD_CONFORMANCE_RPC`. It first verifies the historical
archive without a node, then holds all live identities (executable hash,
deployment slot, loader and lengths) to the finalized node; a cache hit
never replaces that read. A changed identity needs its own evidence: a
proof of equivalence or an explicit negative proof on the local bench.
A build that refuses swaps must be held to the program's own error and to
no token movement, not entered in `Info::proved` or accepted by a router.

`conformance/case-inventory.txt` pins the historical paths and bytes.
`conformance/live-evidence.txt` pins the exact fresh recordings associated
with the live evidence, separately from the folders being checked. Each
case seal covers its manifest and every account file; changing a fixture
requires an explicit evidence update, not just the same executable hash.

The finalized check brackets full ELF reads with two single-request
marker batches. Each batch reads every canonical ProgramData header (or
immutable legacy executable account) at one finalized slot. The full read
checks the upgradeable executable account's canonical ProgramData pointer;
replacing its executable requires a deploy with a new slot. Between the
batches, reads are bounded below by the last finalized context. A missing
or older answer, changed deploy, size or header, or a roster too large for
one request fails the check. This anchors program identities at the final
reported slot, not the balances in recorded cases and not any update after
that observation.

## What a maintainer does when the issue arrives

1. **Read the issue**: the program, the module or modules that follow it,
   the new build's hash and the slot it was deployed at.
2. **Read the proof's verdict** the runner attached.
   - `equivalent`: the operators append the `accept:` line to their
     routers' `verify.accept_file`, and the venue (or the token program)
     resumes within seconds, with no restart. The `ProgramBuild::new(..)`
     line goes into the module's `Info::proved` (for a token program,
     `TOKEN_BUILDS`) with the counts in the commit; the older build stays
     named, so that a router that reads an old copy is not made wrong by
     it. The cases are recorded again on the new build in the same
     release.
   - `differs`: the module changes until its proofs pass on the new build,
     or declines what the new build does that it does not price, with the
     proof of the program's side: record the module's cases on the new
     build, as each was first recorded (`DAD_CONFORMANCE_RPC=<a node's URL>
     cargo run --manifest-path conformance/Cargo.toml --bin record --
     <venue> <pool or mint> <case name>`, and `--bin fetch` for the new
     executable), run the module's proofs (`cargo test --manifest-path
     conformance/Cargo.toml --test <the module's test>`), change the module,
     add the build to its list.
3. **Release.** Routers built from the release verify the venue again on
   the next write they see, or at their start.

Meanwhile an operator decides for their own routers: `stop` holds the
venue out until then; `warn` keeps it quoted on a build nothing proved;
and once the operator has checked the new build themselves, a line in
`verify.accept_file` (or `verify.accept`) accepts it until the release
names it.
