# Changelog

What changed in each release of the repository's crates. The format is
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crates
follow [semantic versioning](https://semver.org/).

## Unreleased

- Where a coin's pools could be and are not is let go with the coin. The memo
  of the coins requests named (`index.derived`) lets the least lately read go
  at its bound; the store kept the absences read for them until it was at its
  own. A coin named again is read again, in one call. `dad_store::Writer` has
  a method more, `forget_absences`.
- After a short break of the feed, quotes come back with `/ready`. A hole is
  repaired by the blocks of its slots, and until the last was read every pool
  was behind the gate: 20 blocks are some 100 MB of a node's answers, and
  for those seconds nearly every quote was refused `reread_unanswered`. They are
  now read while the feed is away, as the chain confirms them, 300 at most,
  and the last ones as each is confirmed, not all once the hole's end is.
- A snapshot no longer holds where a coin's pools could be and are not. Each
  coin a request names is looked for at the addresses its venues derive, and
  the absences read there were saved and loaded again at every start, and
  could be most of what it held. Only an absence an open pool reads is saved;
  a coin's first request after a start reads the others again, in one call.
- A module can say which instructions of its program are swaps from the whole
  of their data: `dad_venue::Venue::is_swap`, a method more, whose default is
  the first bytes `Venue::swaps` lists, as before. A program that puts its tag
  elsewhere, after bytes its caller chooses, had no trade the self-check saw.
- The router's own proof of a build (`verify.own_proof`) forgets how a venue
  was priced once its module is corrected. That history was kept by the
  builds the module names: where a module was corrected on the same builds,
  a new one could come back with a gap that was the old module's. A module
  says it is corrected with `dad_venue::Venue::revision`, a method more,
  `0` by default; the pools shown, and those that priced wrong, stay.
- A pool whose account names no mint (a Meteora DBC curve: its quote mint is
  its config's) no longer stays unquoted for as long as it trades once the
  read of its config was let go. The index asked for the config once; past
  4,096 asks the oldest go, and where that one went nobody asked again, for
  that pool or any other of the same config, and a snapshot carried the gap
  over. It asks at each write of the pool now, while the config is not held.
  The reader behind the requests reads it between 90 and 99 % of the state
  tier's bound too, where it read mints alone. And a request reads it: a pool
  the directory or a lookup names that is held and not opened was passed over,
  and the request answered `no_route`. `dad_index::ReadAsk` has a field more,
  `opens`.
- A start from a snapshot is repaired by its blocks up to 1,500 slots
  (`dad_ingest::repair::START_SLOTS`), and not 600 as a detach is. The save,
  its copy, the load and the index all go by before the feed's first slot:
  where they took over two minutes, everything held was read again. Where
  the blocks cost more than that, it still is.
- A short hole in the feed while everything held is being read again no
  longer starts the reading over. What was read stays read: the hole's
  blocks are read beside the rest, the accounts they name are read first,
  and the pools already read are quoted again once those are, while the
  rest is still read. Where the blocks cannot be had (no `getBlock`, more
  than 600 slots, a block refused three times) it starts over, as before.
  `dad_store::Coverage` has a field more, `unread_below`, and
  `dad_store::Writer` a method more, `repaired_past`.
- `/ready` is not green while a quote of wrapped SOL for USDC would be refused
  for a repair. A repair that reads everything again left it red until half of
  the pools were served, and the pools between the two could be among the last:
  ready, and most quotes declined. It stays red (`store_unread`) until a quote
  of the first hub for the second (`route.hubs`) meets no pool behind the gate.
  A hole repaired by its blocks turns nothing red, as before.
- A block too large for one answer no longer has everything held read again.
  Where the endpoint refuses `getBlock` for the size of its answer, asking
  again cannot help: the repair of a hole asked three times, then read again
  every account held, and quotes that need them were declined meanwhile. The
  JSON-RPC reader now asks for the block's signatures and for each of its
  transactions that did not fail, fewer at once where the endpoint says it is
  limited. It spends at most a minute of `rpc.calls_per_second` so in ten;
  past that the repair reads again, as before. No setting, type or metric
  changes.
- A coin is bought and sold as soon as its curve migrated, whatever config
  its platform names. The pool a Raydium LaunchLab curve moves to was looked
  for under three configs listed by hand; one under another was no
  successor, and where the curve was first read after its migration the pair
  was taken to migrate for `stopped_slots` more: quotes through the coin were
  declined `impact_unknown`. The curve names its pool now
  (`dad_venue::Pool::successor`, from its platform's config), and says
  whether it moved and what it raised (`Pool::moved`, for LaunchLab, Trends,
  Virtuals and boop.fun): a pool of the pair that holds at least half of that
  ends the migration, listed before the curve was read or not. While the
  curve says it waits, no pool does, whoever opened it. Both methods have a
  default.
- So is a coin whose curve moved into a pool of shares of a vault (Virtuals,
  into Meteora DAMM v1). No account of such a pool's own says what it holds,
  so it was never taken for the one the curve filled; its module says it now
  (`dad_venue::Pool::reserves`, `None` by default).
- The decoder of Raydium CPMM reads, in a transaction whose logs were cut
  short, a swap whose coin withholds a fee on its transfers and reached the
  trader's account from other pools too (a route split over them): its part
  of what was withheld is the one rate's that took it of them all. The swap
  was not read, and the route's trade lacked that branch.
- `feed.zstd` (off by default) asks a Yellowstone endpoint to compress the
  subscription with zstd: less than half the bytes come, for a few
  hundredths of a core. Only the subscription is asked for it, and an
  endpoint that does not compress streams as before. The limit on a
  message's length is on what it opens into, and an account over it is still
  named. `dad_source_yellowstone::Settings` has a field more, `zstd`.
- A router held at its state bound reads, with no request, the mints of the
  pools the feed brings back. The reader behind the requests stopped at 90 %
  of the bound, the very mark a sweep cuts to, and a pool listed asleep
  never asked for its mints: such a pool stayed `not_held` until a request
  came for it, and `unroutable` went on and off for as long as the tier was
  full.
- An account a pool reads that its program makes longer is no longer let go
  quiet. The feed was asked for each account at the exact length its module
  reads, so the writes of a longer one never came, and its pool went on
  being quoted from the bytes before. The full profile now asks for the
  owner and the leading bytes, and for the length only where an account has
  no leading bytes. The pool is refused, or priced on the new bytes where
  its module reads them, and `/ready` warns `outgrown:<venue>`
  (`Warning::Outgrown`, a variant more to match) with the account, its pool
  and the two lengths (`dad_index::Index::outgrown`). A write a module
  claims costs nothing more.
- The 0.3.0 changelog is corrected: the growth of Perena's program was
  within the existing loaded-bytes headroom. No published crate changed.
- `dad-router-record` dials once an attempt and bounds the dial, the version
  call and the opening of the subscription together. An endpoint that
  accepts but closes or does not answer spends one attempt, and three
  failed attempts in a row end the recording.
- A venue's module can say that the venue does not serve the wallet of a
  request (`Decline::Trader`, a variant more to match). A build of a pair is
  then tried once more without that venue; a quote sent back or a ticket is
  never changed. The decline is 409 `venue_unavailable`, with the venue's
  label in `venue` ([building a
  route](docs/build.md#a-venue-that-does-not-serve-the-wallet)).
- A venue's module can name the trader's accounts it must know to say
  whether the venue serves the wallet (`Pool::trader_needs`, none by
  default). A build reads them in its one call, with `userAccounts` too,
  and where one was not read it builds no leg of that pool: a pair is tried
  once more without the venue, and the decline is 503 `trader_unread`
  (`Code::TraderUnread`, a variant more to match), apart from the venue's
  own refusal and naming no account ([building a
  route](docs/build.md#where-the-venues-word-on-the-wallet-is-not-known)).
- A venue's module that must judge every wallet can be quoted: a search
  measures a leg with `Pool::leg_shape`, for wallets nobody has, and a build
  asks `Pool::leg` as before. The default is `leg`, and a module that names
  `Pool::trader_needs` answers both; until now each of its routes was
  declined `not_held` before a wallet was known. What a build answers does
  not change. `check::descriptor` holds a pool that names such accounts to
  it, and the test kit has a venue that does (`KIT_JUDGES`)
  ([the contract](docs/module-contract.md#a-leg-measured-before-there-is-a-wallet)).
- `/ready` is red (`store_unread`, 503) where holes in the feed come one
  after another and nearly no pool can be quoted for 15 s. It stayed green
  while every quote was refused `reread_gate`, since the repair went on and
  was never done. It is green again as soon as pools are served or the
  repair is done, and at the latest 15 s after the node can be read past the
  hole's end again; one hole soon repaired, or a part of the pools behind the
  gate, does not turn it ([readiness](docs/readiness.md#reds)).
- `/swap` and `/swap-instructions` answer `venue_unavailable` and
  `trader_unread` with the `quoteId` of the quote sent back or of the
  ticket, as they answer its build. They answered with a new id of the
  request's own, which the log's `request` line still has ([building a
  route](docs/build.md#the-quoteid-of-the-two-declines)).
- A hole in the feed no longer leaves a sound venue out of routes, nor has a
  request told `no_route` for what the hole hid. A request that has a route
  is answered as before ([how it works](docs/how-it-works.md)).
  - Writes lost in the slot a hole ends at are read again too, and what the
    node answers at that slot, which it may be running still, is read again
    at a later one. Such a state was taken for whole until it was next
    written, a sound module judged on it, and its venue held out.
  - A trade whose state a hole told after it may have left short is not
    judged.
  - A venue red only for trades judged on such a state, before the feed said
    the hole, comes back on probation at the first trade that shows its
    module right on a whole state, with no restart. The end of the repair
    does not bring it back, nor do refused requests. With no trade judged for
    150 slots after the repair it is a red as any. A bar passed on a whole
    state is one too, during a repair as at any other time, and so is one on
    a state whose every account was written past a hole told later.
  - While such a venue is out, a request that finds no route without it, and
    would have a candidate with it, is refused 422 `stale` in place of 404
    `no_route` or 422 `filtered_out`.
  - While a hole is repaired, "no route" is no longer said on a pool the
    request's coins derive that was read not on chain before the hole. The
    request reads it, and is answered with it, or refused 422 `stale` where
    it cannot be read. A quote from memory and a stream read nothing and say
    `stale`. A pool at an address no venue derives is found as before.
- A coin the router found no pool of is looked for again once a hole in the
  feed is repaired, at most once a minute. A pool made in the hole at an
  address no venue derives is read by no repair, and the coin was answered
  404 `no_route` for the rest of the ten minutes it is remembered.
  `dad_cold::discover::Discoveries::begin` takes the end of the last hole
  repaired.
- The router's own proof of a build (`verify.own_proof`) tries no swap on a
  pool whose state a hole in the feed may have changed. The swap was priced
  on the state held, and where it failed for that it counted against the
  pool, and could have the build refused.
- A trade the feed tells late is not judged. Where the transactions stop
  for some seconds and the accounts do not, a trade was judged as soon as it
  came, with the others of its slot not told yet: the state taken for the
  one it found could be older, and a sound venue be held out. One told once
  the head is two slots past it is now counted `late` in
  `dad_router_selfcheck_fills_total`; `dad_selfcheck::accuracy::Abstain` has
  a variant more, `Late`.
- A venue red for a trade its module got wrong is no longer let back because
  a hole told later could have lost a write of an old account. The repair
  reads that account again: where it is as it was when the trade was judged,
  the hole lost nothing of it, and the red is the module's.
- The dashboard's folder can be opened again as soon as its last `Store` is
  dropped, in the same process too. The drop waits for the archive to write
  the parts already closed, and only then gives the folder back; a pass that
  was running held it until its end.
- `/ready` is 503 `store_unread` where a repair reads again everything held
  and more than half of the pools stay behind the gate for 15 s, until half
  are served. It said ready for as long as that took, minutes where much is
  held, while nearly every quote was refused `reread_gate`. A hole repaired
  by its blocks, or read again within that time, is not red, as before. Once
  red, `store_unread` is 15 s away again as soon as pools are served: it was
  back at the next hole. `dad_ingest::Report` has a field more, `rereading`.
- A reader of the dashboard's store that outlives it (a `Moment` held on, a
  query cut short) no longer deletes files past the disk's ceiling once the
  folder is given back: another `Store` could have opened it and counted
  them as its own. They stay, and the next `Store` holds them to its ceiling.
- `venues/rise` names the build its program runs since slot 487,404,258
  (`8b8cec14…`), beside the one before it. Both trade alike. The module
  declares the program at the length its account now has, 1,405,517 bytes,
  from 1,402,661.
- A repair that reads again everything held gives way while the writer is
  behind the feed: while the queue holds an eighth of its bound or more, it
  has 1 ms a second, and its 20 ms in 120 again once the queue holds less.
  Under a feed that left it no sixth of the writer the queue filled, the
  feed was cut, and the hole of that cut had everything read again from the
  start, which filled it again.
- Holes in the feed one after another are repaired by their blocks where the
  slots they lack are 600 at most, less the blocks already read. They were
  counted from the start of the first to the end of the last, with what the
  feed gave between them, and a few short ones minutes apart had everything
  held read again.
- The writer catches up when the feed gives more than it takes. While the
  queue holds a 256th of its bound or more (256 KiB), what several
  transactions of one slot wrote is published at once, each pool once,
  instead of after each transaction. It fell further behind the more
  transactions there were, until the router answered `store_behind`. A
  price is still of one moment between two transactions, and each slot's
  last state is published. The self-check judges no trade on such a state.
- A reconnection no longer repairs days of the chain for a hole of seconds.
  A provider may open a session with each account's last write, at the slot
  it was written at. Where such a write came before the session's first
  slot, the hole was said from that write's slot: past 600 slots everything
  held is read again, with quotes refused `reread_gate` meanwhile. The hole
  now runs from the last whole slot before the session ended.
- A start no longer reads everything again for the accounts a provider sends
  as the session opens (`is_startup`), each at the slot of its last write.
  The oldest of them was taken for where the first session began, and what
  lies between it and the tip for a hole: a start from a fresh snapshot was
  never repaired by its blocks. Such an account now neither begins a session
  nor ends a hole. `AccountUpdate` has a field more, `startup`, and
  `Slots::write` takes it.
- Nor do those accounts begin the hole of what a feed's full queue drops, or
  of a session cut because the router took nothing: it was said from the
  slot of the oldest, and everything held was read again. One written once
  the session had begun is still in the hole. `Sink` has a method more,
  `push_startup`, which a sink may leave as it is.
- `SIGUSR1` has the snapshot saved at once, whatever `snapshot.every_s` is
  (`Router::save_snapshot`). A router started beside another from a copy of
  a fresh file has a short hole to repair. The signal ended the process
  until now ([the snapshot](docs/snapshot.md)).
- `dad-decode` reads the moves inside a token program's `Batch` (p-token, tag
  255). A swap that moved both sides in one batch read as no transfers, so
  neither a decoder nor the reading from transfers gave its leg. Each
  instruction it carries is now a `Transfer` of its own at the batch's call,
  so a call may have more than one, and a token account opened or closed in a
  batch is known by it. A batch the program would refuse is `Layout`, and
  nothing of it is read. A decoder that opened batches itself has to stop, or
  counts each move twice.
- `dad-decode` names the wallet of a trade a router ran less its commission.
  Where the router's account kept or paid out part of what it was handed, or
  was paid in SOL, the trade was the account's own; it is the signer's that
  paid most of what the route sold and got most of what it bought
  (`Attribution::PassedOn`, [the trades](docs/decode.md)). And a vault of
  another program that pays a pool's side of a swap is no longer read as the
  wallet that sold, nor an account of the venue's own that a swap's payment
  goes through as the wallet that bought.
- `dad-decode` cuts a route between two tokens into a sale and a buy only at
  a quote that all of the route goes through. A route that split, one branch
  of it through a quote, was cut there by the order of its legs, and the two
  trades said that branch's amounts for all of it. It is one trade now, whole
  ([the trades](docs/decode.md)).
- The writer does about a third less at the same traffic (30 % fewer
  instructions on a recorded feed of 1,970 transactions a second). What a
  busy mint's pools pay with a neighbour is kept in sums of 32 pools, and a
  pool that moved has its own sum worked out again, where every pool of the
  neighbour was joined again; the rates are published in parts shared with
  those before, where the whole table was copied once a slot; the middles
  of two busy mints are found again from the first neighbour that came or
  went. A registry finds the venues of an account by its owner, where it
  asked every one, and the writer finds pools and the accounts that mark
  them in hashed maps. `dad_search::market::Rates` and `Middles` share their
  lists (`Arc`), and `Rates::rates` is a `RateList`, read by place as
  before.

## 0.3.0 - 2026-12-27

Forty-six more venues to try, four modules that are on with no setting, and
a router that takes a venue back by itself after its program was upgraded.
Each crate keeps a version of its own: `dad-router`, `dad-modules`,
`dad-service` and the crates whose interface broke are 0.3.0 or their next
minor version ([which](#which-version-each-crate-has)).

### Before you upgrade

- **0.2.0 leaves six venues out of every route today.** Their programs were
  upgraded after it, and it names none of the builds that run now:
  Raydium LaunchLab, Meteora DLMM, Meteora DAMM v1 and Meteora DAMM v2,
  and of the experimental ones Meteora DLMM Pro and Deriverse. This release
  is proved on the builds they run
  ([which](#programs-that-were-upgraded)).
- **Four modules are on that were off**: `venues/byreal`,
  `venues/pancakeswap`, `venues/dlmm-pro` and `venues/juplend` are stable.
  Unless `profile.experimental` named them already, the list of venues
  changes: the snapshot 0.2.0 saved is not loaded and the first start is a
  cold one, or name the four in `profile.exclude_venues`.
- **`Orca V2` is another venue.** `Orca V2` and `OrcaV2` now name Orca's
  Token Swap V2 deployment. Use `Whirlpool` (or `Orca Whirlpool`) to select
  or exclude the concentrated pools, in a request's `includeDex` and
  `excludeDex` and in the settings alike. Whirlpool's `swap_v2` is still
  handled by `venues/orca-whirlpool`.
- **Some requests are refused that were built.** A token account or a mint
  in `destinationTokenAccount` (`recipient`) is 400 `bad_recipient`; a token
  account in `feeAccount` is declined `platform_fee`; `/v1/swap` answers 400
  `platform_fee` at once to a fee on the output paid to another recipient.
  A build that adds a fee its quote did not price answers the
  `otherAmountThreshold` its transaction holds, not the quote's
  ([builds](#builds)).
- **A quote waits where it was refused.** A search that meets a pool behind
  the gate (a hole of the feed under repair) reads it within
  `request.cold_ms`, instead of `reread_gate` at once, or an answer on the
  other pools.
- **`/ready` is red in one more case, and warns less.** `store_behind` is red
  too while slots come but late, more than 25 behind the node. A verdict of
  its own late by a moment warns `verdict_late` and is red `internal` only
  past 5 s. `bound_near` is warned only where a bound is a limit.
- **A venue held out comes back by itself** (`verify.own_proof`, on by
  default), with the warnings `own_proof:<venue>` and
  `build_refused:<venue>`. Turn it off to hold a venue out until a build is
  accepted by hand. It asks the node for `simulateTransaction`.
- **The self-check counts apart what it counted together**: `emptied`,
  `stopped` and `refused:absent` in the trades it looks at, `unfollowed`,
  `caller`, `short` and `no_clock` among the fills it does not judge. An
  alarm on `unroutable` or on `other_writer` sees fewer.
- **New settings**: `verify.own_proof`, above; `listen.events`, a port that
  streams what the router did, and `rpc.program_scan`, which states that the
  node serves `getProgramAccounts`, both `none` by default. No default
  changed. The memory of `addresses.threads` counts
  the writer's thread too (2 MiB more).
- **If you build on the crates**, some calls and types changed
  ([what breaks](#what-breaks-for-a-build-on-the-crates)).

### New protocol modules

Forty-six, all experimental: off until `profile.experimental` names them.
Each is proved against its program from mainnet, on the states the
[conformance bench](conformance/README.md) recorded.

| Folder | Venue |
|---|---|
| `venues/add-decimals` | Saber (Decimals): wrappers that mint a token of more decimals against the one they hold, and give it back, at a fixed rate |
| `venues/aldrin` | Aldrin: the constant-product pools of its first AMM program |
| `venues/bankineco` | Perena Star: vaults whose shares are savings dollars, minted and burnt for the vault's base asset at the vault's own price of a share, less its fee each way |
| `venues/bonkswap` | Bonkswap: constant-product pools on reserves the pool's own account keeps |
| `venues/boop-fun` | Boop.fun: one launch curve per coin, paid in native SOL, until it graduates |
| `venues/crema` | Crema: concentrated liquidity, a fixed fee taken from the input |
| `venues/dexlab` | DexLab: constant-product pools on its deploy of the program FluxBeam runs, Token-2022 mints included |
| `venues/gavel` | Gavel: the constant-product pools of Ellipsis Labs' Plasma, with the virtual limit order at each leader window's snapshot, either side pinned either way |
| `venues/guacswap` | Guacswap: constant-product pools on a deploy of Bonkswap's source |
| `venues/helium` | Helium's treasuries: MOBILE and IOT redeemed for the HNT held for them, one way |
| `venues/huma` | Huma: USDC deposited for PST, or for the mode that earns none, and withdrawn at once |
| `venues/hylo-exchange` | Hylo Exchange: hyUSD and a leveraged token against each token that backs them, at Pyth's price less a fee, and hyUSD against USDC |
| `venues/jup-earn` | Jupiter Lend Earn: a token lent for its interest-bearing token and back, at the rate of the lending market JupLend's pools share |
| `venues/m-swap` | M Swap: the dollars backed by M0's M, swapped one for another at what each is worth |
| `venues/memefun` | MemeFun: one launch curve per coin that never graduates, paid in wrapped SOL |
| `venues/metadao` | MetaDAO: the pool each futarchy DAO trades its token in, a proposal's arbitrage included |
| `venues/omnipair` | Omnipair: constant-product pairs that lend their reserves, priced with the interest owed at the clock's slot |
| `venues/openbook-v2` | OpenBook V2: an order book, quoted by walking the resting orders and taken in whole lots |
| `venues/orca-v1` | Orca V1: legacy constant-product pools on the original SPL Token Swap deploy |
| `venues/orca-v2` | Orca V2: constant-product pools on Orca's second SPL Token Swap deploy |
| `venues/penguin` | Penguin: constant-product pools on a deploy of SPL Token Swap |
| `venues/perena` | Perena: Numeraire's pools of two stablecoins or three, each coin on a curve of its own against the pool's unit of account, the input or the output pinned |
| `venues/rise` | Rise: one floor-price market per coin, minted and burnt on its curve against a collateral |
| `venues/saber` | Saber: stable-swap pools of two vaults, the amplification's ramp, the trade fee on the output and the admin's share of it |
| `venues/sanctum-infinity` | Sanctum Infinity: INF and each stake pool's token of its one pool, against wrapped SOL, at what each is worth |
| `venues/sanctum-multi` | Sanctum Multi: the same program on Sanctum's deploy for stake pools of several validators |
| `venues/sanctum-single` | Sanctum Single: the same program on Sanctum's deploy for stake pools of one validator |
| `venues/sanctum-sols` | Sanctum SOLS: pools that mint their token for SOL and give the SOL back for it, one for one, out of the lamports the pool holds |
| `venues/saros` | Saros: constant-product pools on a deploy of SPL Token Swap, most charging only the owner's fee |
| `venues/saros-dlmm` | Saros DLMM: liquidity in single-price bins, a volatile fee, and an optional rewarder hook |
| `venues/scale-amm` | Scale's AMM: constant-product pools over a fixed shift, on reserves the pool's own account keeps |
| `venues/sendfun-amm` | send.fun AMM: constant-product pools of a send.fun coin against wrapped SOL |
| `venues/sendfun-launchpad` | send.fun Launchpad: one launch curve per coin, paid in wrapped SOL until it moves to send.fun AMM |
| `venues/solayer` | Solayer: vaults that mint a token of their own for the token they hold and give it back for it, one for one |
| `venues/stabble-clmm` | Stabble CLMM: concentrated liquidity on a build of Raydium's program, a fixed fee taken from the input |
| `venues/stabble-stable` | Stabble Stable Swap: stable-swap pools of two to five tokens whose balances the pool keeps, the amplification's ramp, the swap fee on the output, in a vault the pools share |
| `venues/stabble-weighted` | Stabble Weighted Swap: weighted pools of two to four tokens whose balances the pool keeps, the power of their weights in the program's fixed point, the swap fee on the output, in a vault the pools share |
| `venues/stableswap` | Stableswap: pairs of stablecoins that trade one for one, less a fee that is the pair's each way, out of vaults the pairs share |
| `venues/stake-pool` | SPL Stake Pool: SOL for a stake pool's token and back out of the pool's reserve, at what the pool counts its stake to be worth, less its fee each way |
| `venues/stepn` | StepN: constant-product pools on a deploy of SPL Token Swap |
| `venues/token-swap` | Token Swap: SPL Token Swap's own deploy, and the base of the deploys built from its source |
| `venues/trends` | Trends: one launch curve per coin, paid in wrapped SOL until it moves to Raydium CPMM |
| `venues/vault-liquid` | Vault's liquid unstaker: stake pools' tokens for SOL out of one pool at what their stake is worth, and the ones it holds back for SOL |
| `venues/virtuals` | Virtuals: one launch curve per coin, paid in VIRTUAL until it moves to Meteora DAMM v1 |
| `venues/voltr` | Voltr: an asset deposited for shares of a vault and withdrawn at once |
| `venues/xorca` | xORCA: ORCA staked for xORCA at the rate of the vault that backs it, one way: the way back is paid days later |

What to know of some of them:

- Experimental support for Aldrin (`venues/aldrin`): the constant-product
  pools of its first AMM program. Exact in, both ways, priced to the atom
  the program pays, the input it leaves with the trader included.
- Experimental support for Scale's AMM (`venues/scale-amm`):
  constant-product pools over a fixed shift, up to five fee beneficiaries
  and the platform, mints of both token programs. Exact in, both ways,
  priced to the atom the program pays.
- Experimental support for Crema (`venues/crema`): concentrated liquidity
  over tick arrays, a fixed fee taken from the input. Exact in and exact
  out, both ways, priced to the atom the program pays.
- Experimental support for Saros DLMM (`venues/saros-dlmm`): bins of one
  price each, the volatile fee of the pair's references at the quote's
  clock, pairs with and without the rewarder hook, and mints under
  Token-2022 with or without a transfer fee. Exact in and exact out, both
  ways, priced to the atom the program pays. A swap crosses at most 24
  bins: the program logs an event for each bin and runs out of heap past
  29.
- Experimental support for Stabble CLMM (`venues/stabble-clmm`), a build
  of Raydium's concentrated-liquidity program. Exact in and exact out, both
  ways, priced to the atom the program pays on the recorded pools.
- Experimental support for Omnipair. Quotes accrue the lending pairs'
  interest at the quote slot and cap the payout at the reserve's cash.
- Experimental modules for SPL Token Swap, Orca V1, Orca V2, Bonkswap,
  DexLab, StepN, Penguin, Guacswap and Saros. These modules quote exact
  inputs and build swaps for the states covered in the conformance bench.
  Except for DexLab, every pool is listed once at the router's start.
- A protocol module, experimental: `venues/sanctum-infinity`, one pool of
  some two hundred stake pools' tokens, each against wrapped SOL, and its
  own token, INF. Exact in and exact out, both ways, each pinned to the
  atom the program pays.
- A protocol module, experimental: `venues/hylo-exchange`, where hyUSD and
  a leveraged token are minted and redeemed at Pyth's price of what backs
  them: jitoSOL, cbBTC, ZEC, HYPE and ONyc, and USDC for hyUSD. Exact in
  alone. A price is quoted on while the program will still take it a second
  later, for the swap to land: hyUSD takes one for three seconds, and Pyth's
  are posted every five.
- `venues/perena` quotes the pools of three coins, each of their pairs a
  pool of its own: USDC, USDT and PYUSD.
- `venues/stabble-stable` quotes the pools of three to five tokens too, each
  of their pairs a pool of its own, priced on the balances of all of them.
- `venues/stabble-weighted` quotes the pools of three and four tokens too,
  each of their pairs a pool of its own, and the pools of two whose account
  is longer than the usual one.
- A protocol module, experimental: `venues/m-swap`, the dollars backed by
  M0's M (Wrapped M, USDK, USDKY, USDSF and USD.infra), swapped one for
  another at what each is worth, with no fee. Exact in and exact out, both
  ways. Its program holds no minimum, so it is built only through the `swap`
  program, and only once the config names the venue.
- A protocol module, experimental: `venues/openbook-v2`, an order book. A
  quote walks the resting orders, expired ones and the room of the event
  heap included, in whole lots. Its program holds no minimum, so it is
  built only through the `swap` program, alone or in a route of several
  steps, and only once the config names the venue.
- A protocol module, experimental: `venues/gavel`, a constant
  product with a virtual order each leader window that takes a trade back
  to the window's first price. A quote takes the window of its clock: the
  order first, then the curve. Exact in and exact out, both ways, each
  pinned to the atom the program pays.
- Eight protocol modules, experimental, each pinned to the atom its program
  pays: the launch curves of `venues/boop-fun`, `venues/memefun`,
  `venues/trends`, `venues/virtuals` and `venues/sendfun-launchpad`; the
  pools of `venues/sendfun-amm`, whose fee is read from the platform's
  config, as its launch curves' is; the pool each DAO of `venues/metadao`
  trades its token in, with what the program gains between a proposal's
  markets; and the floor-price markets of `venues/rise`. An exact-out quote
  is answered where the program pins its output, a buy of
  `venues/virtuals`, and is `unsupported` elsewhere. That program has no buy
  of a given input: one is quoted at the most coins the input pays for and
  sent with it as the ceiling, alone or anywhere in a route.

### The other modules

- Four protocol modules are stable, on with no setting: `venues/byreal`,
  `venues/pancakeswap`, `venues/dlmm-pro` and `venues/juplend`. A router
  that did not turn them on in `profile.experimental` follows them after
  the upgrade, and its list of venues changes with them: the snapshot the
  build before saved is not loaded, and the first start is a cold one,
  unless `profile.exclude_venues` names the four. Each was proved again on
  cases recorded on the chain's state of the day, every trade but one of
  `venues/pancakeswap`'s (500,000 USDC, a walk past a transaction's
  compute, which the router never builds), and run on a router following
  mainnet, its swaps built and simulated on the chain, none sent. Of 143
  simulated within three slots of their quote, 139 paid the quote to the
  atom and 4 within 0.31 bps; three more, built with no slippage, were
  refused by their bound, the pool having moved. Of 75 simulated six slots
  or so after their quote, none paid more than 2.5 bps under it. The
  self-check judged every fill of the three with a decoder to the atom or
  within its tolerance: 2,959 of `venues/byreal`'s on one router in four
  hours, 524 on another started fresh, and there the few of the other two
  (4 and 1). No decoder reads `venues/juplend`'s fills, which are not
  judged.
- Three stay experimental. `venues/manifest` paid its quote to the atom in
  every swap simulated (73, of up to 0.4 SOL, up to six slots after the
  quote); it stays off until it is measured at the sizes a router routes
  through it. `venues/archer`'s books held nothing to sell on the pairs
  asked. `venues/deriverse` could not be measured: it opened no pool on a
  router started fresh, and declared less compute than a large swap
  spends. Both are fixed, below.
- `venues/deriverse` opens on a router started from nothing. Its pools
  open through the program-wide maps, read from the node since they are no
  longer watched; the pool, standing in for them, did not want them, and
  their read was dropped as an account no venue claims and no row holds,
  read again about once a second and dropped again: every quote of it
  `fetching`. A pool opened again from a state, refused for an account,
  now wants that account in its unit, as a pool not opened yet did, and
  the read is kept. The feed is still not asked for the maps. On a router
  following mainnet with the module alone, started with no state, both
  ways of SOL/USDC were quoted through it within half a minute, and no
  write was dropped.
- A leg of `venues/deriverse` declares its compute from the walk its
  quote made (`walk_steps`, the price lines and resting orders visited):
  42,000 units, and 1,700 a step of a sale, 1,200 of a purchase. It
  declared a flat 80,000, and a purchase of 20,000 USDC that visited 68
  steps burnt 112,143. On 184 swaps of two recorded states, from 1 to 74
  steps, each burnt 5 to 12% under its number. A leg built without its
  quote's steps declares the most a transaction has.
- The decoders of `venues/byreal` and `venues/pancakeswap` read the swaps of
  a transaction that holds its logs. Their programs' events end at the tick,
  with no fees after it, and the reading borrowed from Raydium CLMM wanted
  those: every such swap was `layout`. `SwapEvent` holds `fees`, `None` where
  the event states none, in the place of `fee_0` and `fee_1`. Byreal's
  `swap_v3_dyn` is read too (`Decoder::with_swaps`).
- `venues/meteora-damm-v2` prices a swap that gives token b inside a pool's
  rate limiter's window, which had no quote: the build of slot 484,841,442
  charges it the base fee, whatever its size. `DammV2Pool::fee_numerator`
  and `fee_bps` answer a number, no longer an option: no fee of a pool
  depends on the size of a swap.
- Pump.fun's curve quotes every spend it can fill. Where a buy's net and
  fees, each rounded, come to an atom less than the spend, the program takes
  that much; the module refused it as `no_depth`, one spend in 1,900 at the
  usual fees and one in 51 at 195 basis points with no creator's share. The
  leg names the whole spend, and the atom stays with the trader
  (`Pool::keeps_input`). `price::Priced` has a new field, `left`.
- PumpSwap says when a buy leaves an atom of its spend with the trader
  (`Pool::keeps_input`): its fees and net, each rounded, may come to one
  less than the spend, one spend in 2,000 to 10,000 by the pool's fees.
  Such a buy inside a route, or through the `swap` program, was held to the
  whole spend and failed on chain, with nothing traded.
- `venues/meteora-damm-v1` says its vaults, their token accounts and their
  share mints are shared (`Pool::shared`), and the index reads them as
  they are now at each quote, as it reads a config, instead of opening
  every pool of a vault again at each of its writes. A swap of any pool of
  a mint writes that mint's vault, and wrapped SOL's is read by two to
  four thousand pools on mainnet. On a router following mainnet, each
  swap of the venue cost the writer about 1,200 publishes and 30 ms on
  average, up to 2,500 and 75 ms in its busiest minutes; read live, about
  30 publishes and 2 ms. Its five-second peaks over 85% of a core
  halved, and how far it fell behind the feed, up to 88 slots in four
  hours before, was 8 at most in the hour and a half after, a start
  included. Another pool's swap leaves what a
  pool's shares are worth but for a unit's rounding; the pool's spot rate
  (what ranks it) is the one of its last publish, which its own swaps
  bring.
- Five more modules say which of their accounts many pools share
  (`Pool::shared`), and a write of one no longer opens every pool that
  reads it again: the fee vaults of `venues/raydium-launchlab` (each swap
  of a launch pays into its platform's), the platform's token account of
  `venues/scale-amm`, the pool authority of `venues/dlmm-pro`, the vaults
  of `venues/stabble-stable` and `venues/stabble-weighted`. A quote asks
  each only whether swaps run or tokens are taken, and reads it as it is
  now. Anyone can write such an account, by sending it a lamport.
  `Pool::paid`, new, says which of them a swap only pays into: a write of
  such a one's balance alone is no change to the pools that read it, so
  it holds up no rate and hides no fill from the self-check.
- The accounts of programs that a quote reads are followed by the feed. The
  feed follows the accounts the modules declare (`Info::watch`), and some
  read others beside: read once when the pool was opened, they stayed as
  they were that day. `venues/archer` now declares its makers' books and
  their registry (its quotes went stale, then were refused `no_depth`),
  `venues/openbook-v2` the two sides of a book and its events,
  `venues/voltr`, `venues/huma`, `venues/helium`, `venues/heaven` and the two of send.fun
  the settings, limits and prices they read. `conformance/tests/declared.rs`
  holds every module to it, on every recorded case; the lists of validators
  of the stake pools alone are left out, for what an epoch's start writes of
  them (`venues/stake-pool`).

### Programs that were upgraded

- `venues/dlmm-pro` is proved on the build its program deployed at slot
  482,848,103 (`f5772ba1…`), its cases recorded again on it; the build of
  480,098,866 it was proved on is no longer the chain's. The program's
  image is 1,594,989 bytes. That build adds the swap that fills in part and
  a switch for every pool (`SwapPartialFill`, `SetCircuitBreaker`). The
  module reads the switch, the circuit breaker its pool authority holds
  once an operator made one: swaps off, every quote is `inactive` and every
  leg declined, as the program refuses them (`ActionDisabled`). A swap that
  fills in part is read as the venue's trade (`Venue::swaps`), never built:
  it pays what the module quotes for the input it took, to the atom but
  where it stops at a tick it names, at most 3 parts in a million less.
- `venues/meteora-dlmm` is proved on the build its program deployed at slot
  484,841,302 (`54a34155…`), its cases recorded again on it, and still on
  the build before it (`7a03a146…`). The new one pays the same to the atom
  and logs one more event in each swap: a leg declares 1,300 compute units
  more, whichever build runs it. The program's image is 1,769,061 bytes.
- `venues/meteora-damm-v2` is proved on the build its program deployed at
  slot 484,841,442 (`d4fc8fca…`), its cases recorded again on it; the build
  of 457,080,014 it was proved on is no longer the chain's. The program's
  image is 1,253,893 bytes. That build no longer writes the amounts a pool
  tracks on an account from before it had them (the first layout): it stops
  the swap, and the module gives such a pool no quote. No pool of that
  layout is left on mainnet. A swap burns about 2,000 compute units less
  than on the build before; the leg's numbers stay as they were.
- `venues/meteora-damm-v1` is proved on the build its program deployed at
  slot 485,053,726 (`14f791cb…`), its cases recorded again on it, and still
  on the build before it (`ea4e6581…`). The new one pays the same to the
  atom and burns fewer compute units; the leg's numbers stay as they were.
  The program's image is 1,270,541 bytes.
- `venues/raydium-launchlab` is proved on the build its program deployed at
  slot 484,231,613 (`2411580d…`), its eleven cases recorded again on it; the
  build of 478,594,274 is no longer the chain's. The new one trades the same
  and burns fewer compute units.
- `venues/deriverse` is proved on the build its program deployed at slot
  484,280,923 (`75379eb0…`), its case recorded again on it; the build of
  475,835,000 is no longer the chain's. The new one trades the same.
- `venues/bankineco` is proved on the build its program deployed at slot
  486,624,278 (`00cfea3f…`), its cases recorded again on it, and still
  on the build before it (`1a00869f…`). The new one pays the same to the
  atom and burns fewer compute units; the leg's numbers stay as they were.
  The program's image is 1,501,421 bytes.
- `venues/perena` declares its program at the length it has since it was
  deployed again at slot 486,673,403: 1,116,136 bytes, from 1,100,736. The
  executable is the same. The 15,400 bytes more were within the 65,536 a
  build keeps over its count of the bytes a transaction loads
  (`LOADED_BYTES_HEADROOM`): none fell short for it.

### When a venue's program is upgraded

- A venue held out for a build no list names comes back by itself, pool by
  pool, once the router has seen that it trades on it
  (`verify.own_proof`, on by default): others' fills on the new build
  quoted as well as on the build before (off by no gap the venue had not,
  on either side, and no further off on the whole), and the router's own swaps run by the node with
  `simulateTransaction`, never sent. A pool the new build refuses stays
  out, and so does the venue where a price or our swap is wrong. `/ready`
  warns `own_proof:<venue>` or `build_refused:<venue>`, and each step says
  `unverified`. See [a build the router proves
  itself](docs/upgrade.md#a-build-the-router-proves-itself).
- The service's reader passes `simulateTransaction` on to its node, which
  that proof needs. An embedding that wraps a reader passes it on too.
- `held_out:<venue>` says in its detail what the router's own proof still
  lacks: the fills priced of those asked for, the swap of ours that fails
  and why, the node that simulates none, or why the build was refused.
- A leg through a build no list names is declared a quarter and 5,000
  compute units more than its model says, under `verify.on_unverified =
  warn` too: an upgrade can cost more than the build the model was
  measured on.

### Quotes

- A pool of more than two mints is traded pair by pair: `Venue::pairs`,
  `Venue::names_pair` and `Candidate::pair`, a pool of its own for each
  pair of one account. No route and no split crosses two pairs of one
  account. `Venue::known` names the account of a venue that keeps one pool
  for many mints. `Candidate` has a new field: build it with
  `Candidate::account` or `Candidate::of_mint`.
- No pool pays more than the ceilings a market publishes for it, by which a
  search passes over pools. Three kinds did, and could be passed over while
  they paid the most. Between two amounts of a ladder, an order book that
  fills whole lots, a small swap whose fee rounds to an atom and a price
  that steps paid up to 463 parts in a million over the lines through the
  rungs: the bound now has a thousandth of slack. A price that steps with
  the slot paid up to 3,037 parts in a million over a slot later: a spot
  answer is read a slot on too, and a pool that moves a basis point there
  has no ladder. Where fees take most of a swap, the atom their rounding
  leaves is worth more than the bound adds: such a pool is read and not
  bounded. `conformance/tests/ceilings.rs` asks every module's recorded
  pools between those amounts, at their own slot and later ones.
- A pool that refuses is asked for its spot answer once a request. Where a
  pool of a pair had no published spot, the look through every middle mint
  halved an amount and asked the pool again at each step, up to a hundred
  times a quote, and each time it refused.
- The spot answers of `venues/deriverse`, `venues/manifest` and
  `venues/openbook-v2` are `u64::MAX` past a u64, as the contract says, and
  not a refusal.
- A split looks past the routes its search found. Its candidates keep room
  for the pools of the pair, at most half of the 24, so a deep pool of the
  pair that cannot take the whole amount alone is still among them where
  the routes found are many. Where the best route moves the price by
  10 bps or more, the split also prices routes of two steps through up to
  five hubs at an eighth of the amount (`HUB_SHARE`), so that a route
  through a hub whose pools refuse the whole amount takes a part of it.
  Where no single route fills the amount, a split is looked for before
  the ask is refused: routes that each fill a part serve it. On a
  router's snapshot of mainnet, 182 asks of $1 to $100,000 priced against
  every route (`perf`'s `oracle`): the best single route was already the
  search's (0.03 bps left on average), but the split left 2.69 bps on
  average below the best split of at most four routes, 19.1 bps at
  $100,000, and refused asks that routes of the pair fill (`work_spent`).
  It now leaves 0.74 bps on average and 1.8 at $100,000, and serves them,
  for about 2% more quotes a search. On 1,092 live asks, each beside the
  version before at the same slot: 906 answered instead of 888, the
  answers of both 0.40 bps better on average and 4.0 at $100,000, and the
  median time of a quote the same.
- A leg whose program may leave atoms of its input with the trader
  (FluxBeam, the token-swap deploys, Aldrin) joins routes and splits. The
  source may keep the atoms; a wrapped SOL account in the middle closes
  over them; another mint in the middle is routed only through an account
  the wallet has, since one made for the route would stay open and cost
  its rent.
- A request that may read waits for a pool the store holds and the writer
  is about to publish. With the state tier full, a pool met between a
  write and its boundary counted as missing its own account: the request
  read again what was held, or, its read just landed, was answered
  `fetching` with its deadline far. It now asks again past the writer's
  next boundary, within `request.cold_ms`.
- A coin whose lookup ended before it read every pool the directory notes
  for it is looked up again by the next request: a read the node refused
  (an endpoint's `upstream throttled`, for one), a lookup evicted, or one
  that spent its four rounds. The coin was taken as looked at in full, from
  the pools the router held, and no later request read the directory for
  it: it was quoted through the pools held until the feed brought the
  others with a trade on them, which a quiet pool may never have. On a
  router started from its directory with no snapshot, behind an endpoint
  that throttled its reads, a coin with 99 pools noted had none of them
  read, and pairs stayed up to half below a router that held their pools,
  ask after ask.
- A pool whose account names no vaults (`venues/meteora-damm-v1`'s), opened just
  after a transaction's balance of one of its vaults that no pool wanted
  yet, quotes from the boundary that opened it. The store holds such a
  balance until a pool wants the account, and put it once the pool, first
  published without it, wanted it: the pool missed the vault until the
  vault's next write, a quiet vault's for as long as nobody traded it.
- With `route.between_busy` on, a pool of a busy mint that misses a mint of
  its own (one the node was not asked to read yet) is read again for the
  busy mint's rates when that mint comes, which publishes the pool again,
  not at every slot. A router whose asks for mints were let go past the
  index's bound at a start read every such pool again at every slot, and
  published the busy mint's rates and their middles again with them.

### Builds

- A build that pays another wallet (`destinationTokenAccount`, alias
  `recipient`) reads that wallet's account, in the call that reads the
  trader's accounts or alone: a token account or a mint named there is
  refused, 400 `bad_recipient`, as the code's own sentence always said. It
  was built, and paid the output into an associated account the token
  account owns, out of the wallet's reach (Jupiter's field of the same name
  takes a token account). Where that read fails or comes late, 503 `rpc`:
  never paid blind.
- The integrator's `feeAccount` is read in the same call, where the build
  reads the wallet: a token account there is declined `platform_fee`. It
  was paid into an associated account the token account owns (Jupiter's
  `feeAccount` is a token account).
- A build that adds a fee its quote did not price (`feeAccount` and
  `feeBps` on a quote sent back that priced none) answers the amounts and
  the bound its transaction holds: `otherAmountThreshold` is `minReturn`
  exact-in and `maxAmountIn` exact-out. It was the quote's, which knew no
  fee: exact-in, up to the whole fee above the least the transaction
  delivers.
- `/v1/swap` answers 400 `platform_fee` at once where a fee on the output
  is asked and the recipient is another wallet. It searched first, and
  could answer 422 `work_spent` for a request no route can serve.
- A step of Bonkswap or Guacswap is always built through the `swap`
  program. Their instruction limits the price, not what it pays, so a step
  sent alone, by the plain instruction, could pay less than the minimum the
  answer said. Every other module's own instruction holds it: a new test
  sends each recorded pool a swap asked for an atom more than it pays, and
  the program refuses it. The fixed-rate modules (Saber's decimals, Sanctum
  SOLS, Solayer) decline such a swap instead.
- So are a buy on Boop.fun and an exact-out buy on Raydium LaunchLab. Whole
  when it was built, such a buy can land on a curve that others left short:
  the program then fills it in part, Boop.fun with the minimum scaled down.
  A second test lands each swap after another wallet's.
- A sale through Sanctum SOLs or VaultLiquid Unstake into a wrapped SOL
  account made before rent was cut was refused by the `swap` program: the
  venue syncs the account it pays, which writes its rent reserve again. A
  pool now says so (`Pool::syncs_output`), and the route syncs the account
  first where it may be there already.
- A pool says where its leg may leave part of its input
  (`Pool::keeps_input`) and the size of the lots its amount is written in
  (`Pool::amount_in_divisor`): a route divides the amount, holds its
  source to the input at most, and leaves open the account in the middle
  that may keep a remainder.
- A pool says where its venue's program holds no minimum
  (`Pool::requires_swap_program`): it is then built only inside the `swap`
  program, which holds the floor, never as a direct swap, and not at all
  while the config has no row of its venue.

### Feed, forks, repairs and restarts

- `store_behind` is red too while slots still come, but late: the node is
  asked for its slot every 2 s, and a store more than 25 slots behind it is
  not ready. The rule looked only at a feed gone quiet, so a router whose
  writer could not keep up answered on prices of minutes before, ready all
  along, and whoever asked it had no reason to ask another. Both halves of
  the rule read the node's last answer, not the highest it ever gave: one
  wrong slot is gone at the next answer, where it was red at every pause of
  the feed until a restart.
- A request whose search meets a pool behind the gate (a hole in the feed
  being repaired, a slot the chain left not read again) reads that pool
  before it is answered: its accounts and its two mints, 32 pools a read,
  two reads at most, on the request's own lane within `request.cold_ms`,
  and the search runs again on what was read. It is never answered on the
  pools left alone: where the read fails, is late, or the pool is still
  behind once read (a node behind the feed), it is refused. A request was
  refused `reread_gate` in a millisecond with no read tried, or answered
  on the other pools of its pair however far below the one left out
  (654 bps below on a pair whose main pool was behind the gate after a
  cut). New counters `quotes_gated_read_total` and
  `quotes_gated_refused_total`.
- A Yellowstone Ping labelled `dad-tx-gap:processed:<first>:<resume>`, a
  provider's notice that the transactions of those slots may be missing
  from a stream that asks for them, is a hole the router repairs, as
  `dad-gap:` is for account writes: the balances of the vaults it follows
  come with the transactions. It was read as a keepalive, and the hole
  left those balances behind until the vaults were written again.
- A node whose `rpc.discover` does not name `getBlock`, with `rpc.blocks`
  left at `none`, is asked for one block (the first slot's, with no
  transaction): a block, or the node's word that it has no such block,
  says it serves them. solana.dad's discovery names its own methods alone,
  and a router left at the defaults repaired every reconnect of the feed
  by reading everything it held again, at `rpc.calls_per_second`, its
  pools behind the gate for minutes; a short hole is now repaired by the
  keys its blocks wrote.
- The accounts read again for a write the feed may have lost are gathered
  for up to 8 slots and asked together, so at most one call goes out every
  8 slots unless one fills up. A call went out for each few of them, nine a
  second on a busy feed. None is read later than before: the first read is
  within 64 slots of the write, the next within 75. The table keeps 65,536
  of them, four times as many, so that a busy slot no longer makes it
  forget some unread.
- A venue whose module asks for it (`Venue::census`, `venues/gavel` the
  first) has every pool listed once, a minute past the start: one scan of
  its program by its watch of pools, on the background lane, its turns
  taken with the discoveries' scans, no account the store holds read
  again. A pool that trades a few times a day is quoted from the start,
  not from its next trade. Only where the provider scans: `rpc.program_scan`
  states it for an endpoint that serves `getProgramAccounts` without
  naming it, as solana.dad's does with a token. Counted in
  `cold_census_scans_total`, `cold_census_cut_total` and
  `cold_census_pools_total`.
- The vaults of Raydium's CPMM and AMM v4 pools are asked of the feed by
  their owner, the one authority of each program (`Venue::vaults_owner`).
  Tokens sent straight to a vault, by a plain transfer that names no
  account of the pool's program, were not told until the pool's next
  trade: it was quoted on the old balance meanwhile, under what the
  program paid one way and over it the other. One pool sent tokens four
  times in 15 hours was quoted so for 1 to 158 slots each time.
- Under `profile.mints` or `profile.pools`, a venue answers all its module
  says: that its few pools are listed once at the start (under
  `profile.mints` alone: listed pools are followed by address), which pool a swap
  trades where it does not write it, and the pools a launch curve migrates
  into in its own quote. The allowlist answered the trait's defaults for
  the three, and such pools were missed until a trade wrote them.
- The writer's work is bounded whatever a venue's pools cost it. What pools
  pay is worked out for the busy mints' rates no longer than 40 ms a slot
  (`IndexSettings::rates_time`): the pools left are counted as paying
  anything, which a search reads itself, and come first the next slot. One
  write of an account that is not a pool's own publishes at most 256 pools
  again at once (`IndexSettings::moved_most`): the others are let go, opened
  by whoever reaches them, and published again a few a slot. A pool that
  refuses at a state's clock is not asked at the later clocks its bound is
  read at.
- An address derived for a pool is not derived again at every write of it.
  Archer and Deriverse keep theirs when a pool is opened again, and
  Deriverse derives none to say what an account names; the writer lends the
  modules a memory of addresses, as the threads that build do, and
  `dad_token::pda::of_two` is remembered in it (Scale's AMM, Stableswap and
  Vault Liquid name a pool's vaults by derivation).
- The writer works out less at each boundary, with the same answers. A
  pool's spots (what it pays at most each way), where the index keeps the
  busy mints' rates (`route.between_busy`), are worked out the first time
  the rates or a search read them, as its ladders are, and not at each
  publish: a pool written at several boundaries of a slot has them worked
  out once. And a publish kept for the self-check looks for the writers
  told of its transaction only where one is: it read the whole list, up to
  4,096 entries, at every publish. New count `spots` of
  `index_rates_work_total`.
- A pool's spots and ladders are worked out again where an account it
  reads live (a mint, a shared config, which republish no pool) moved
  since. One worked out while the account stood elsewhere was kept to the
  pool's next publish: a mint's transfer fee that went from none to 10%
  and back, the spot read in between, left the pool a ceiling a tenth
  under what it paid, and a search could pass over it. The supply of a
  mint that is not busy counts as such a move: a few venues price a share
  by it. A pool put to sleep answers no spot once such an account moved.
  The busy mints' rates look again at the pools of an account that moved,
  64 a slot, each in its turn.
- A pool listed asleep and never opened, for want of room, is marked by
  the accounts it was priced from (its vaults, what its open read, and the
  accounts it reads live), as a pool published is: only a write of its own
  account marked it, and a vault that doubled alone left it a ceiling of
  half what it paid, which a search passes over. A pool asleep that such a
  write reaches has no ceiling from the next boundary, so that a search
  reads it, and is opened again in its turn, 64 a slot in all: thousands
  can be priced from one account written at every swap. It wants those
  accounts of the store itself: they went with the last pool that did, and
  their writes were told to none. A busy mint's rates count one that waits
  its turn as paying anything, from the next slot, and work one out again
  once where an account it reads live moved, no longer at every slot.

### Self-check

Trades it judges that it did not, or judges better:

- A swap of a venue whose module has no decoder is judged wherever it runs:
  its fill is read from what the swap's own call moved, the transfers,
  mints, burns and lamports made under it, at whatever depth
  (`dad_router_selfcheck_fill_sources_total`, source `transfers`). It was
  read from the payer's balances alone, of a transaction of one swap between
  two tokens: a leg of a route, a fee paid to a third account and a side
  minted or burnt gave no fill. Where what moved leaves two readings, none
  is read.
- A trade told before its writes is judged in its place in the slot: the
  place was kept only for the writes of the same boundary, and the trade was
  counted as another writer's (`other_writer`).
- A transaction that takes a pool's account writable and never hands it to
  the program that owns it, as an arbitrage that looks at ten pools and
  trades on one, is no writer of the pool: the runtime lets no other program
  change it. It hid every trade of the pool near it (`other_writer`).
- An account a pool reads live, rewritten with the bytes it had, moved
  nothing: a trade beside such a write is judged (`live_written` before).
- A pool that mints or burns a side is judged on the supply each trade
  found. Its own trades moved the mint, and none was judged (`live_written`).
- A trade whose swap names the pool read-only, its program keeping what
  moves in another account, is judged as any other.
- A venue whose swap is a wrapper's, its pools owned by another program, is
  judged. The router asks its feed for the transactions of the program that
  owns the pools too: those that wrote a pool in a fill's slot were not
  streamed, and the fill was counted as another writer's. The last write of
  a venue's pools is found by their owner, so `selfcheck_blind` can say it.
- A pool whose program prices the transaction that calls it is judged as
  the fill's transaction called it. Such a program reads the
  transaction's top-level instructions (the instructions sysvar) and
  charges some callers more, as rows of a pool's own config that add a
  spread where a listed program or signer is in the transaction: its
  module quotes the router's own transaction, and another's fill paid
  what that transaction was charged: read as it is, such a fill would be
  judged on a quote its transaction was not given. The check hands the
  pool the call that ran the swap: the sysvar of the fill's transaction,
  rebuilt from its top-level instructions, its signers and the place of
  the one that ran the swap, and the swap's own call, its data, its
  accounts with which the transaction signed, how deep it ran and the
  program that called it. A program can price by those too: one waives a
  spread for a route its router signed, as an address of its own, in the
  call it made, and such a fill judged on the sysvar alone read 20 bps
  over the quote. Without the sysvar the fill is not judged (`caller`),
  as a trade a provider decoded.
- A pool whose account the swaps do not write is found on a router started
  from nothing. No feed brings such a pool: a router learnt of it from one
  trade in `selfcheck.sample` (16), and a coin that also had a pool the
  feed brings was answered on that one, however thin. Every trade on such a
  pool now notes it in the directory as the trade names it, with no read,
  and the next request for its coin reads it, the coin asked for before or
  not. `venues/fluxbeam` is the one module concerned.
  `dad_router_selfcheck_named_total` counts the pools noted so.
- A fill of a pool that reads a shared account is judged on that account
  as it was before the fill's boundary read it again, the copy the
  transaction found; another transaction's write of it in the fill's slot,
  before the trade or after it, gives `live_written`, as does one not held
  at the look, or forgotten and read again since. The writes of shared
  accounts that moved them are remembered for that in
  `index.before.waits`, 4,096 at most, 24 bytes each.
- A fill on a state before older than 150 slots, a quiet pool's, is judged
  by what the self-check let go of that pool. One transaction told as
  writing any pool kept, or one write refused of any account they read, once
  it was let go at its age, left every such fill `other_writer`. The slot
  let go last is kept for each pool and each account now, 4,096 of each at
  most in `index.before.waits` (3 MiB, from 1), and a write of a shared
  account refused at a slot before that of the copy the fill found no longer
  counts. On two routers started together on one feed, an hour on,
  `venues/meteora-damm-v1` had 488 of 857 fills judged with it and 294 of
  857 without, none past its bar in any venue; most of the others are pools
  that had not traded since the start, or that traded twice in a slot.
- `venues/dlmm-pro` has a decoder: a swap is read from the two transfers
  under its call, the trader's input into one reserve and the other
  reserve's output into the trader's account, at the top level or as a hop
  of a route. Its fills were read from the payer's balances, which only a
  transaction whose one swap is the trade gives: most of its swaps are hops
  of other programs' routes, and on a router following mainnet the check
  judged 116 of its fills of 2,048 kept with a state before
  (its `selfcheck_blind` on for hours), while 6,274 more had a
  state before proven and no fill read (`no_fill`). A swap that names a
  referral's account, or fills in part, is not read.
- The decoder of `venues/omnipair` reads the program's checked transfers. It
  looked for plain ones, which the program does not make, and read no swap.
- A pool with a mint not written for long, wrapped SOL or USDC among them,
  is judged again once the self-check's table of refused writes (4,096
  addresses) has let marks go: a mark let go of another address counted
  from the mint's own last write, so every such pool was given no state
  before for good. On two routers of one build on one feed, `venues/raydium-clmm`
  had 3.5% of its fills judged on the one that had let marks go, and 29%
  on the other.
- A trade on a pool of several tokens is judged on the pair it moved, read
  from the mints its own swap call moved. The pair was chosen without them,
  and a trade could be judged on another pair of the same account.

Trades it no longer judges, or counts apart:

- A swap paid into a Token-2022 account that the transaction closed, and
  had not opened, is not judged (`unsaid` in `selfcheck_fills_total`). The
  feed tells the balances a transaction leaves, not what that account held
  before: what it held was read as paid, and a quote right to the atom put
  its venue in probation.
- A trade that emptied its pool, liquidity taken out in the same
  transaction, is counted `emptied` in `selfcheck_trades_total`, no longer
  `unroutable`: the pool answers `no_depth` because nothing is left in it.
  Any other refusal, and a `no_depth` with a vault that holds, stays
  `unroutable` and counts toward the alarm.
- A `swap2` of Meteora DAMM v2 or DBC that may fill in part is judged on the
  input it took, and not at all where it emptied the pool before the amount
  it named (`short`). Held to the least input that pays what came out, a
  right quote read as a wrong one and put the venue in probation. `SideByte`
  has a new field, `partial`.
- Under the light profile, a trade on a pool the feed does not follow is
  not judged (`unfollowed` in `selfcheck_fills_total`). A transaction
  tells the balances of the vaults of any pool it names, so such a pool
  was judged on a state that lacked what nobody had streamed, and a venue
  whose module was right left every route.
- A trade that moves an account the pool reads before its swap, as one that
  posts a price and trades on it, is not judged on the price before it
  (`other_call`); nor is a deposit into a stake pool whose share of the fee
  went to another account than the trader's, which pays the trader less
  than the module quotes its own, or a withdrawal out of the account of
  the pool's fees, which is charged none (`unquoted_call`).
- A swap on Stableswap that carries a proof signed by the exchange's router
  is not judged (`unquoted_call`): it runs at the fee the proof names, and
  the module quotes the swap that carries none, at the pair's fee.
- A buy on PumpSwap whose coins the program burns (`boost_buy_and_burn`) is
  not judged (`unquoted_call`): it pays no fee, and the module quotes the buy
  that pays them. Judged, it took the venue out of routes.
- A trade on send.fun's launch curves or AMM that names a partner is not
  judged (`unquoted_call`): the program charges it at the partner's rates,
  and the module quotes the trade that names none, as a leg does. A few of
  them took the venue out of routes.
- A decoded swap that anything named a vault of its pool before, in its
  transaction, is not judged (`other_call`), as one its own program called
  on the pool before was not: coins sent straight to a vault move the price
  the swap finds, and the fill read as a quote that missed.
- A swap of a venue's program that routes through another venue's pool
  alone (a multi-hop swap through a launch curve) is not counted as an
  `unknown_pool` trade of its venue. Its route runs the other venue's
  program on that pool, and that instruction is already looked at as the
  other venue's trade. On a router following mainnet, every such route
  was an `unknown_pool` trade, and the short `unroutable` spells of the
  venue came from them: each rise of the count matched those routes in
  the slots around it, one for one.
- A swap of `venues/raydium-launchlab` that pays a sharer's cut, a rate
  on top of the curve's fees that the trader's front end sets and the
  module's legs leave at zero, is not judged (`unquoted_call`). It was
  judged on the module's quote, which prices no cut, and read as a model
  quote 50 bps over its fill at a rate of 0.5%: a bar of the model passed,
  which turns the venue red at once, and with `selfcheck.stop_on_red` the
  router held the curves out of its routes until twenty clean fills. Two
  such trades did so on a router following mainnet within its first hour
  once more fills were judged by their own pool (above).
- `unroutable:<venue>` no longer counts the trades on a pool whose own
  account says it does not trade, a curve complete, a pool migrated or
  disabled: they are `stopped` (`dad_router_selfcheck_trades_total`), and
  kept apart as the forgotten are. A curve a buy completes is looked at in
  the trades of its last slots once the stop is written, and each was
  counted against the venue: on a router following mainnet, the
  `unroutable` of two bonding curves' venues went on and off 16 times in
  fifty minutes, for 156 and 83 such trades of 199,000 and 13,000,
  while the fill check, on the state each trade found, refused none as
  inactive. A pool the chain fills that had stopped before is still the
  fill check's to say (`refused:inactive`).
- A trade is never judged on the clock of a later slot (`no_clock`). After
  a stall, or a session of the feed lost, the router is told trades of
  slots behind the clock it holds, and a price that moves with the time is
  another on it: on a router stopped for eight seconds again and again,
  all seven breaches, of two venues, were judged on a clock 1 to 23 slots
  ahead of the trade. With this, the same stops gave none.
- A swap that ended before the amount it names is not judged on the input
  it took where that was rounded up (`short`): a launch curve's last buy,
  which gets the tokens left (28 lamports taken of 9,900,000 named, read
  as a quote 41 bps under the fill), and a swap of the concentrated pools
  that came to its own price limit (956 atoms taken, read as 8 bps over).
  Only where the difference is no more than the input's last atom buys:
  one past it is a breach as before. `SwapCalls::stops` says which calls
  can end so, and `Fill` has a new field, `may_stop`.
- A swap of `venues/bonkswap` or `venues/guacswap` that pays the
  referrer's share to another than its trader is not judged
  (`unquoted_call`): the share comes out of the output, and the module
  quotes the swap whose trader is its own referrer.
- A trade on a published pool whose vault is held not on chain counts
  `refused:absent`. The index says such a pool trades (what an absence
  means is its module's to say) and every quote of it is refused, and the
  check took the index's word: `routable`.
- A published pool that misses one account after another is `fetching` for
  150 slots from the first trade that met it so, then `not_held`. The slots
  were counted for each account, and started again at each.
- `selfcheck_blind:<venue>` waits 64 slots of the head (about 25 seconds)
  for the trade of a write that ends 1,024 slots with no trade of the
  venue seen. The write comes first, and the first trade of a quiet venue
  made it blind for the half second between: one venue's
  `selfcheck_blind` went on and off seven times in four and a half hours.

### What the router says of itself

- `listen.events` (none by default): a port that streams what the router
  did, one JSON object a line, for a program beside it that keeps or shows
  it: each quote with its steps and the pools that did not price, each
  build, each trade the self-check judged and what it said of the router's
  quote, readiness, the holes of the feed once repaired, the venues, the
  build each of their programs runs, the metrics that moved, and how many
  requests were answered 503 with no quote's record (`turned_away`): with
  the quotes alone, an outage read as a quiet hour. The buffer holds 8 MiB,
  a part of the ledger; a slow reader loses events and is told which, and no
  quote waits for it. A reader is written to ten times a second at most.
  `Observer::recorded` tells a build of
  the record of every quote, a live one's too, `Observer::built` of every
  build and `Observer::judged` of every trade looked at; `Observer::quoted`
  is told what it was. `Parts::build` names the build in what is streamed.
- An optional dashboard (`dashboard/`), a program and a workspace of its
  own that the router neither needs nor builds: it reads one router's
  `listen.events` or several, keeps the rows in Parquet files, answers SQL
  over them, and shows them live in the browser on boards anyone may change,
  save and hand to others. Six come with it: monitoring, quotes and routes,
  venues, trades, pools, memory and feed. An open board is to cost the
  router beside it nothing: what several pages ask alike is asked once, again
  only when there is something new, not at all for a page that is hidden,
  and all that is asked again takes a tenth of a core.
- `memory_held_bytes`: what every part holds together, beside
  `memory_state_bytes`, a part of it. `connections_refused_total` counts
  the events' port too.
- `bound_near:<part>` is warned only where the bound is a limit: the state
  tier's, and a fixed part's that holds work (a queue, the cold path's
  flights, the log's ring). A memo sits at its share by design, and so do
  five fixed parts: `store.shards` (made whole as the store starts),
  `addresses.threads` (charged whole as the router starts),
  `store.balances` (the latest balances that wait), `cold.clean` (the
  coins found clean) and `index.before` (the states the self-check keeps).
  `/ready` warned `bound_near:store.shards` on every router, all the
  time; on one following mainnet, its state tier at a quarter of its
  bound, five parts were warned, and `index.before`, which sits near its
  bound once the self-check has run a while, came and went every few
  seconds, a verdict told anew in the log each time.
- A readiness verdict late by a moment stands: `/ready` warns
  `verdict_late` past a second (`ready::LATE`), and reads red `internal`
  only past 5 s (`ready::STALE`, 20 turns; it was 4). On a busy machine the
  task that keeps it waited up to 2.5 s now and then, and every quote asked
  meanwhile was answered 500 by a router that could quote. A task that
  panicked reads red at once, where the verdict was to grow stale first if
  it was the one that keeps it.

### What breaks for a build on the crates

- `Pool::requires_swap_program` takes the input and the leg's mode: a venue
  may hold the minimum one way and not the other. `false` is a promise that the
  module's own instruction holds the output asked for. `check::descriptor`
  asks a leg for twice its output and fails a module that builds the same
  bytes; `conformance/tests/minimum.rs` proves it on the programs.
- `Pool::keeps_input` takes the query and answers `Kept::Nothing`,
  `Kept::Dust` or `Kept::Lots`, no longer a mint and a `bool`: the answer
  is of the amount too, and says which remainder a wrapped SOL account can
  close over. A module that answered `true` answers `Kept::Lots`.
- `Follower::first` is gone, and `Plan::refill` takes no follower: nothing
  answered it, and a repair that reads again walks what the store holds
  freshest first by bands of slots, as it did.
- `check::spot` asks every pool at one atom, at 2^32 and at `u64::MAX`
  (`check::SPOT_ENDS`), whatever amounts it is given, and fails a module
  whose spot answer refuses for the amount. `check::spot_ends` asks that
  alone, and `conformance/tests/spot.rs` asks it of every module of the
  repository on its recorded pools.
- `Leg::amount_in_mask`: a venue whose program reads its input amount
  through a mask, its data carrying `amount ^ mask` at `amount_in_at`,
  says the mask, and the assembler writes the running input masked the
  same way (`RUNNING_IN` with XOR, the patch's `expect` read back from
  the data unmasked, 8 bytes more in the step). `None` on every module
  here, whose steps are written as before, to the byte. A field more in
  `Leg` and `SwapLeg`: a module that builds a leg writes it.
  `check::descriptor` refuses a mask with no place for it, and an
  exact-out leg that names one.
- `TxSeen::signers`: how many of its first keys signed, as its message's
  header says, where the source says (`None` elsewhere); the Yellowstone
  source says it. A `TxSeen` written field by field needs it. A
  recording keeps a transaction with its signers as a kind of record of
  its own (7): one made before reads as it was, with none.
- `judge_called`, `call_seen` (with `CallSeen`, the call it reads, owned)
  and `instructions_sysvar` in `dad-selfcheck`, and `Abstain::Caller`
  (`caller`): a match on `Abstain` needs the new arm.
- `Outcome::Stopped` (`stopped`): a trade on a pool its own account says
  does not trade (`Venue::trading`), refused as inactive; `Venues::looked`
  keeps it out of the alarm's window. A match on `Outcome` needs the new
  arm. `Venues::blind` takes the head's slot.
- `SwapCalls` has a list `surcharged` (`Named`: a call and where the rate
  it pays on top of the venue's fees is): a call whose rate is more than
  nothing is not the module's to quote (`Abstain::UnquotedCall`). A
  `SwapCalls` written field by field needs the new one (`surcharged: &[]`
  keeps today's judgments); one made with `..SwapCalls::default()` does
  not.
- `Candidate` has a new field, `pair`: build it with `Candidate::account` or
  `Candidate::of_mint`.
- `SwapEvent` of the decoders of `venues/byreal` and `venues/pancakeswap`
  holds `fees` in the place of `fee_0` and `fee_1`; `price::Priced` of
  `venues/pumpfun` has a new field, `left`; `DammV2Pool::fee_numerator` and
  `fee_bps` answer a number, no longer an option; `SideByte` and `Fill` have
  a new field each, `partial` and `may_stop`.

### What is new for a build on the crates

- `Info::pool_owners` and `Info::owns_pools`: the programs that own a
  venue's pools, by what it watches. `dad-testkit` has a venue whose swap
  is a wrapper's (`KIT_WRAPPED`).
- `Pool::prices_caller` and `Pool::quote_called(query, called)`: a pool
  whose program prices its caller says so, and answers for the call that
  ran a swap, `Called`: the instructions sysvar's data as the swap read
  it, the swap's data, its accounts each with whether the transaction
  signed it, how deep it ran and the program that called it. `false` and
  `quote` by default: a pool that implements neither is unchanged. A pool
  that wraps another forwards both.
- `Venue::unwritten`: where a swap that does not write its pool names it
  and the two mints of its pair. `None` by default. `Sight::noted` answers
  the directory's note, and `Sight::traded` is told each trade on such a
  pool the router does not hold.
- `Pool::shared`: whether an account the pool reads is one many pools
  read whose writes by the others leave the pool's price where it was, as
  a vault a program keeps for every pool of a mint. `false` by default.
  The index reads such an account live where it is held. The kit's
  `VaultsSpec::shared` and `VaultsSpec::vaults` make pools that say so.
- `dad record` and `record` take a module by the name of its folder in
  `venues/`, as the tool's other commands do: `dad record dlmm-pro …`
  answered "no module answers", the folder's name being none of its
  venue's spellings. A test records every module by its folder's name.
- `perf`'s `oracle`: on a router's snapshot, the search's quote of each
  ask of a list beside every route the snapshot's pools offer: the best
  single route, and the best split of at most four routes and of more,
  with and without the search's own rule for a split. It says how many
  bps the search leaves below each, run by hand.
- `benchmark/`: an HTTP client that measures a released binary beside any
  other router that answers quotes, from outside. It signs and sends
  nothing.

### Which version each crate has

- 0.3.0: `dad-api`, `dad-assembler`, `dad-cold`, `dad-index`, `dad-ingest`,
  `dad-modules`, `dad-router`, `dad-search`, `dad-selfcheck`, `dad-service`,
  `dad-source`, `dad-source-jsonrpc`, `dad-source-replay`,
  `dad-source-yellowstone`, `dad-store`, `dad-venue-byreal`,
  `dad-venue-raydium-clmm`, `dad-verify`.
- 0.2.0, from 0.1: `dad-frame`, `dad-token`, `dad-tx`, `dad-venue`,
  `dad-venue-archer`, `dad-venue-deriverse`, `dad-venue-dlmm-pro`,
  `dad-venue-fluxbeam`, `dad-venue-heaven`, `dad-venue-juplend`,
  `dad-venue-manifest`, `dad-venue-meteora-damm-v1`,
  `dad-venue-meteora-damm-v2`, `dad-venue-meteora-dbc`,
  `dad-venue-meteora-dlmm`, `dad-venue-moonit`, `dad-venue-orca-whirlpool`,
  `dad-venue-pancakeswap`, `dad-venue-pumpfun`, `dad-venue-pumpswap`,
  `dad-venue-raydium-cpmm`, `dad-venue-raydium-launchlab`,
  `dad-venue-raydium-v4`.
- 0.1.0, new: the forty-six modules above, `dad-venue-<folder>` each.
- Unchanged: `dad-budget`, `dad-cells`, `dad-decode`, `dad-metrics`,
  `dad-num`, `dad-wire`.

## 0.2.0 - 2026-12-17

### Before you upgrade

Some defaults and answers changed, and one venue stops taking what 0.1.0 builds.

- The swaps of `venues/raydium-launchlab` name the fee vaults at their new
  addresses (`program::platform_fee_vault`, `program::creator_fee_vault`).
  The venue rejects the old ones from 21 December 2026, 13:00 UTC: **a swap
  of that module built by 0.1.0 fails from then on**. A leg's compute counts
  what the program now spends to derive them.
- A trade is declined past a tenth of impact by default, not half:
  `guard.impact_bps` is 1,000 (it was 5,000), and so is `maxImpactBps` where
  a request names none. Through thin pools quotes up to half under the
  pair's price were served. A large buy on a new launch curve passes a
  tenth honestly: a client that makes one states its own `maxImpactBps`.
- The guard's settings are followed: `guard.fee_bps`, `guard.impact_bps`
  and `guard.unknown_impact` are the limits of every request that names
  none. They were read and printed, and nothing used them.
- The log keeps no record of each quote unless `log.quotes = all`: the
  default is `none` (it was `all`, some 580 bytes a quote, and a quote
  waited for room in the log).
- `includeDex` and `excludeDex` name 256 venues at most; a longer list is a
  400.
- `reread_busy` (the node's calls a second are spent) and
  `reread_unanswered` (the node failed or was late): what was `reread_gate`,
  which is now a node behind the feed alone.

### Protocol modules

- A protocol module, experimental: `venues/juplend`, pools whose reserves
  are positions in a lending market, with the interest that moves them by
  the second and the market's limits on what a swap takes out.
- Two protocol modules, both experimental: `venues/dlmm-pro`, liquidity
  and limit orders walked tick by tick under a base and a dynamic fee,
  exact input only; and `venues/pancakeswap`, concentrated pools over the
  module of the program it is built from. That module's `Concentrated`
  states two more things of a build: whether its exact output holds where
  the output's mint withholds a transfer fee (`pins_withheld_output`; such a
  quote was built to revert on `venues/byreal`, by its program's source, and
  is now refused), and what it burns over the original (`more`).
- The order-book module that reads a program-wide map beside each swap
  no longer watches it (776 to 803 KB, rewritten several times a second:
  most of the account bytes a feed sent, which held up every write
  behind them). The maps are read from the node when a pool opens, for
  the bytes a build declares, and again by a repair.

### Quotes and builds

- `/quote` takes `next`, the amounts of the swaps of the same pair that
  follow the quote's own in a bundle, and answers a quote for each in
  `next`, priced on the pools as the swaps before it leave them
  (`Pool::quote_after`), its measures and flags those of its place: each
  is the `quoteResponse` of its own build, so that its floor is the one
  of its place, where a quote of the state held prices every swap after
  the first too high. One route, exact in, at most 31 swaps after the
  first, through pools whose module says the pool a swap leaves (a launch
  curve's); any other route is `unsupported`. `dad_search::route::next`
  prices them on any market.
- A build that delegates its priority fee (`"auto"`) is priced, where the
  node offers each block's prices (`getBlockStats`: the reader's new
  `block_stats` ability, from `rpc.discover` or `rpc.block_stats = true`),
  at the middle of the newest 150 blocks' 90th percentiles of what their
  non-vote transactions paid a compute unit: ahead of nine in ten of a
  typical block's transactions. Before, and still on any other node, it
  was the 75th percentile of the recent prioritization fees of three
  accounts, each slot's least, which is mostly the floor: on mainnet the
  floor, 10,000 micro-lamports, against about 600,000 now.
  `dad_router_priority_read_from{from}` says which was read. A reader
  that offers no block prices answers `Reader::block_prices` "not
  offered", its default.
- An exact-in quote that is no cycle and samples no four steps is first
  looked at on its pair's pools alone: the look at every middle, held to
  the price the guard would measure the best pool against (the best route
  after it that shares no pool with it and carries the amount), prices a
  route of two or three steps wherever what it can pay at most is above
  that, and stops at the first that pays more. Where none does, the look
  ended within its work (`ONE_STEP_LOOK`, 128 units, and `ONE_STEP_READS`
  middles and pools) and met no pool that misses an account, the best
  pool is held to the guard and served without the later tiers, unless a
  split is looked for beside it. Anywhere else the ask is searched whole,
  from the start: so too a pair whose pools take more than a quarter of
  the work, or with an end that is a hub of a few pools, and for
  `LOOKED_SLOTS` (1,024) a pair the look did not serve in the same search
  buffers. The answer is the whole search's, its work aside (`Spent`):
  fewer quotes, and no cut mark where the tiers it leaves out would have
  been cut. A search the route memo keeps is whole. On a replay of
  recorded mainnet asks, exact in with no split, the median quote took
  half the time and every answer was the same.
- A pool's place in the index keeps the mints and depths of what it
  holds, copied by the writer at each replace of its state or asleep
  record, so that the depth a ceiling reads is read in the place, with
  no reference taken on the state. A place is counted at 32 bytes more
  (`POOL_BYTES`, 328).

### Light profile, and endpoints with limits

- Light profile, on a reader of one call a second (solana.dad with no key):
  ready in about a minute, where it took six to eleven; with a key, at
  five calls a second, in seven seconds, where it took one minute.
  - A venue's program is known by the header of its data account where a
    module names a build deployed at the slot it says: one call for every
    program, and no code read (`dad_verify::Guard::headed`,
    `Reader::heads`, which a reader need not offer). An embedding that
    wraps a reader passes `heads` on. `Executable::len` is an `Option`:
    none for a build known so.
  - The writes a feed seems to have lost are read together, one call at a
    time, not a call for each account.
  - Readiness waits for the chosen coins' pools, 120 s at most: the red
    `chosen_unread`.
- Light profile: a ready router refused quotes it could answer. An account
  not held yet counts for its size where a request's read is cut under the
  provider's cap; a pool whose price moved into another array has it read
  for the same request; a read later than its request still lands, for the
  next; requests that want the same pools share one read.
- Light profile: a chosen coin's concentrated pools (Whirlpool, Raydium
  CLMM) are found by their addresses at the venues' fee tiers
  (`Venue::tiers`), with each core hub: the four that hold the most of the
  coin, none under a hundredth of the deepest. Before, they were found only
  once a trade named them, and two starts quoted one trade differently. The
  deepest such pool between SOL, USDC and USDT is read too: a coin sold for
  USDC through SOL was paid up to 0.6% less without it.
- Light profile: between two core hubs a search reads the eight deepest
  pools. There are dozens, nearly all dust, and reading them all refused SOL
  for a chosen coin as `reread_limit` at any amount.
- The router runs on an endpoint that caps the size of an answer, as
  solana.dad's does with no key: a program's data is read in parts of 256
  KiB, a block of accounts refused for its size in smaller ones, and a
  request's read is cut by bytes. Before, no venue's program was ever read
  there and the router never became ready.
- On a provider of one call a second, a request for a coin not held reads its
  pools: a read the calls a second do not allow waits its turn behind, and
  four calls may go at once. It was answered `discovering` every time.
- An account of another program at an address a coin derives a pool at is no
  pool: a coin with one was looked for again every second, for good.

### Feed, forks, repairs and restarts

- The Yellowstone feed no longer stops on a refusal. A stream the
  provider closes because its reader drained too slowly
  (`RESOURCE_EXHAUSTED` with "too slow", "lagged" or "slow consumer") is
  asked again as it was after the wait: before, it read as a
  subscription refused, so each close halved the keys asked for (and
  merged the owner filters), and a second close within 10 s stopped the
  feed for good, red `feed_refused` until a restart. A subscription
  refused even halved is now asked again as it is after each wait (1 s
  doubling to 30 s), red `feed_refused` with the provider's words
  (`Report::refused_why`) until a session holds 10 s. Only a token
  refused or an endpoint with no subscription stop the feed. A status's
  `grpc-message` is read percent-decoded, as the provider wrote it (tonic
  sends each space as `%20`).
- A fork is left as soon as a slot processed shows it off the tip's fork
  (the highest slot processed and its ancestors), not at the confirmation:
  its accounts are unverified at once, their pools behind the gate
  (`reread_gate`, the venue's other pools served), and read again. The
  writes of the fork the chain took that the store had refused, below a
  fork's slot it held, are put then, and the store takes a write of a
  slot not left over a row of a slot left, whatever their slots. A slot
  left at the tip that a later tip is built on is alive again, and a
  write of a slot settled as left that comes after is never put (before,
  it was put and held until written over: minutes on mainnet). Counted
  `dad_router_forks_at_tip_total`, `dad_router_forks_alive_total`,
  `dad_router_fork_writes_taken_total`, `dad_router_fork_writes_late_total`,
  `dad_router_fork_writes_lost_total`, `dad_router_fork_gated_pools`.
  On ten minutes of a mainnet feed with 193 slots left, the accounts held
  off the chain's fork and served went from 13,066 to 4,275
  account-seconds, the longest from 238 s to 6.4 s.
- A restart from a snapshot read whole no longer reads every account it
  held again. The snapshot's header now holds the slot the store followed
  the chain whole to when the save began (`Store::settled`: confirmed, no
  write it missed waiting to be read, no slot the chain left unread, no
  repair running; 0 otherwise), where it held the head, which nothing
  read. The start's hole begins 64 slots below it and is read by its
  blocks where they cost less than reading everything again (a block
  weighs 16 calls of 100 accounts), with what the store holds above that
  slot read again too; a cold start, a file cut short or bad, or one saved
  with no slot settled, is read again whole as before. The layout is the
  same: an older router loads the file, and a file an older router wrote
  is taken as settled at its head. At the end of every repair by blocks
  each pair's pools are ranked again: a pair ranked while its pools were
  held back by the repair kept them out until one of them moved.
  `dad_router_repair_start_above_total` and
  `dad_router_repair_start_reread_total` count the start's two paths.
- While a hole is read again (a start's, which reads every account a
  snapshot held, or a later one's), the writer gives the reads 20 ms every
  100 ms at least, a sixth of its time, whatever the feed. With 1 ms a
  second, a writer the feed kept busy read a start's two million accounts
  again at about a thousand a second and never ended: the router stayed
  not ready (`store_unread`).
- A full profile asks its feeds for every mint of the two token programs
  (`dad_ingest::lost::mint_filters`: 82 bytes and initialized at byte
  45, of either program, or a Token-2022 mint with extensions by its
  account type at byte 165), where every feed takes each owner filter as
  it is (`max_owner_filters`); `Queue::mints` then stops reading again
  a mint held for longer than 750 slots where a transaction moves its
  tokens, as the feed brings the burn that moved its supply. Merged, the
  filters would be a token program's every account, so past what a feed
  takes no mint is asked. `OwnerFilter::at` compares bytes of any length
  (it took 32).
- A mint the store holds for longer than 750 slots (about five minutes) is
  read again from the node when a transaction of the feed moves its tokens
  (a token program's `TransferChecked`), counted
  `dad_router_lost_writes_total{outcome="aged_mint"}`. No feed streams
  every mint, and a supply moves in transactions the feed does not stream
  (a holder's burn of its dust, a tool that burns and closes accounts):
  read once, a mint kept the supply of its first read. Where a market cap
  picks a pool's fees, a pool priced on a supply from before such a burn
  was quoted on a cheaper row than the program charged, 5 bps over at a
  row's edge.
- A mint read again for its age is wanted past the slot the store held it
  at, not at the slot of the transfer that named it, and a lost write read
  is progress for the repairs. Wanted at the transfer's slot, a mint read
  by a node a slot or two behind the feed waited 75 slots to be asked
  again; with one coming every second the backlog never emptied, and with
  no hole nor dead slot to read for five minutes the repairs read as
  stalled: every quote was refused `reread_stalled`.

### Self-check

- `selfcheck.kept_mib` (8 by default) sizes the memory the self-check keeps
  the states before trades in (`index.before`), until now a fixed 8 MiB.
  A router that keeps more pools (a lower `selfcheck.sample`) or sees many
  trades lost most of its fills to `not_kept` at that size.
- `SwapCalls` has a list `named` (`Named`: a call and where the amount it
  pins is), and `Abstain` a variant `Short`, counted `short`: a fill that
  moved less on the side its swap pins than the swap named is not judged.
  A swap stopped at its price limit, judged on the dust it took, read as a
  model over-quote of up to 79%; a trader paid part of its input back,
  as a host's share of the fee sent to its own account, as a model quote
  0.1 to 0.2% under its fill. A `SwapCalls` written field by field needs
  the new one (`named: &[]` keeps today's judgments).
- The self-check quotes a fill on the clock of the fill's own slot where
  the index found it since, not the one held at the fill's boundary: the
  feed can stream a transaction before its slot's clock, and a pool whose
  fee moves with the time, judged a second early, read as a model quote 2
  to 3% under its fill.
- The self-check no longer judges a fill whose state before lacks a write
  of the slot before that the feed streamed after the fill's transaction:
  where a publish of an earlier slot is kept after the fill's first, it
  counts the fill `other_writer`. Judged on that state, a pool that prices
  on its own account read as a model quote 1 to 2% off its fill.
- The self-check no longer judges a decoded swap after a call of the
  pool's program on the same pool earlier in its transaction (liquidity
  taken out, then a sale): it counts it `other_call`, as it did a fill read
  from the balances. Judged on the state from before the transaction, such
  a swap read as a model over-quote of several times its fill.
- The self-check does not judge a fill on a state that holds an account
  written past the fill's slot (`unproven`): a node ahead of a lagging
  writer read the pool's vaults, the trades that followed left balances
  older than the read, and their boundaries published the pool again on
  it. Their fills were judged on the read, a state of later trades, and
  read as model quotes up to 25% off.
- The self-check does not judge a fill on a state that holds a write of a
  slot the chain left, read again since or not.
- The states the self-check keeps before trades and lets go for room or
  age are dropped on the self-check's thread, at its next look, not on the
  writer's: the last reference to a pool's earlier state is often the one
  kept, and dropping it took a seventh of the writer's time on mainnet
  with every pool kept. Up to a sixteenth of `selfcheck.kept_mib` waits
  for the look; past that, or with no look, the writer drops it as before.

### What the router says of itself

- `/venues` says of a venue whose program is not read yet that it is not
  read yet, not that it runs a build it was not proved on. The log's
  `started` counts the modules that run, not the experimental ones left
  off.
- `/metrics` counts the calls made to the node, by lane and by how each ended
  (`dad_router_reader_calls_total`), the milliseconds it asked to wait, the
  blocks asked again in pieces, and the code of its last refusal.
- `dad_router_lost_writes_total` has an outcome `unchanged`: the reads of
  a lost write that found what the store held. A transaction passes many
  accounts writable that it leaves as they were (the arrays of ticks or
  bins a swap does not cross, a bitmap of arrays), and no feed streams
  those; on mainnet they were nearly all of `missed`, about a tenth of the
  writes expected, and read as writes the feed lost. `missed` less
  `unchanged` is what the feed lost.

### For whoever builds on the crates, or proves them

- `dad_num::sqrt_floor`: the 256-bit root one module had.
- `dad_token::account::requires_memo`: the one two modules each had.
- A plain `cargo test` in `conformance/` passes after the fetch alone: the
  nine proofs that call the test-only venue, which is not on chain and
  only `program/build.sh` builds, are `ignored` there and say why. The
  gate runs them all.

### The crates on crates.io

Each crate has a version of its own:

- **0.2.0**, with an interface that changed, or that shows the types of one
  that did: `dad-api`, `dad-assembler`, `dad-cold`, `dad-index`,
  `dad-ingest`, `dad-modules`, `dad-router`, `dad-search`, `dad-selfcheck`,
  `dad-service`, `dad-source`, `dad-source-jsonrpc`, `dad-source-replay`,
  `dad-source-yellowstone`, `dad-store`, `dad-verify`, `dad-venue-byreal`,
  `dad-venue-raydium-clmm`.
- **0.1.1**: `dad-num`, `dad-token`, `dad-venue`, `dad-venue-deriverse`,
  `dad-venue-meteora-damm-v2`, `dad-venue-meteora-dlmm`,
  `dad-venue-orca-whirlpool`, `dad-venue-raydium-launchlab`.
- **0.1.0**, new: `dad-venue-dlmm-pro`, `dad-venue-juplend`,
  `dad-venue-pancakeswap`.
- The other crates did not change since 0.1.0 and stay there.

## 0.1.0

The first public release: the eighteen protocol modules of `venues/`, the
router (`bin/router`) and its crates, the trade decoder, the `swap`
program's source, the conformance proofs, the `dad` tool, `perf/`,
`replay/` and `seam/`, as the README describes them.

- `dad_assembler::encode_swap`: the one `swap` program instruction of a
  route whose legs and transaction the caller builds, written by the code
  `build` writes its own with and held to the same rules; `SwapConfig`
  reads a deploy's config as the program does (pause, rows, fee and slack
  ceilings, refused Token-2022 extensions). `encode_swap_in` takes the
  caller's memory of the associated accounts derived, for a hot path.
- A quote is split over up to four routes where that pays a basis point
  more than one, by default (`allowSplit` says `false` to keep one route),
  with an integrator's fee taken route by route; a pool that cannot take
  the whole amount takes the share it fills. `route.split = off` serves
  no split.
- A module is experimental or stable (`Module::experimental`): an
  experimental one is off unless `profile.experimental` names it. Every
  module of `dad_modules::public()` is stable.
- `perf`'s `versus`: our quotes against a reference's (Jupiter's public
  quote API by default), pair by pair and size by size, run by hand.
