# Readiness

`/ready` is a gate. **Red means every quote and every build is answered
503**; green means they are answered. Its status is all a watchdog, a
deploy's check or a load balancer needs: **200 green, 503 red**, on both of
the service's ports. Its body says why, as stable codes a program branches
on, each beside the sentence a person reads:

- `codes[]` and `reasons[]`: each red, its code and its sentence, in the
  same order;
- `warning_codes[]` and `warnings[]`: what is worth knowing and does not
  stop anything;
- beside them: the warm-up (`warming`), the venues red for their fills
  (`red_pass`, held out of routes under `selfcheck.stop_on_red`) and those
  let back in and not proved again (`probation`), each the bar it passed,
  and the memory as the ledger of bytes counts it (`memory`).

A code that names a part of the ledger or a venue is written with it:
`cannot_admit:store.rows`, `unclaimed:<venue>`. The sentences are a build's
dialect: a build may write them in other words, never other codes. A
request that does not read is answered 400 before readiness is read.

One task of the router keeps the verdict, every 250 ms and at once when
something it reads changes (the feed's first write); a request reads the
last verdict with no lock. A router returns from its start with its first
verdict, never a green it did not look at. A verdict older than a second
(four of its turns) stands, with the warning `verdict_late`: on a busy
machine the task waits a moment, and the router can quote. One older than
5 s is not believed: it reads red, `internal`, since the task that keeps it
is not running. A task that panicked reads red at once.

## Reds

| Code | Red while |
|---|---|
| `store_cold` | no account the feed pushed was applied to the store since the start. A read from the node or a snapshot's record does not count: a store warmed by a file alone is not ready. |
| `feed_silent` | no slot from the feed for 60 s. |
| `store_behind` | the feed pushed no slot for a second and the node, asked for the `Clock` once a second meanwhile, answers at a slot more than 8 past the store's head; or neither the feed nor the node stated a slot for 3.2 s; or slots still come but late: the node, asked for its slot every 2 s whatever the feed does, answers more than 25 slots past the store's head (a writer that cannot keep up, a provider that sends late). No quote is answered on prices more than a few slots old: a feed cut is red within about 3 s, not at `feed_silent`'s minute. Green at the feed's next slot, once the head is within 25 of the node's; what the chain wrote meanwhile is a hole, repaired from the node as every hole is, its pools refused by name until read. A chain that stops leaves the node at the store's head: green. |
| `feed_refused` | the provider refused the subscription, even narrowed once, and no session held since. The feed asks again after each wait (1 s doubling to 30 s), and the red ends at the first session that holds 10 s. A stream closed because its reader was too slow (`RESOURCE_EXHAUSTED` saying "too slow", "lagged" or "slow consumer") is not a refusal: it is asked again as it was, neither narrowed nor red. |
| `clock_missing` | no `Clock` sysvar held, or one 256 slots behind the head: nothing that needs the time is quoted. |
| `rent_unreadable` | the `Rent` sysvar gives no rate (unreadable, or above the most mainnet has charged): legs that pay rent decline. |
| `swap_config_unusable` | the config of the `swap` deploy cannot be read: builds through it are answered 503. |
| `swap_program_unverified` | the `swap` deploy's program data is not read yet, not on chain or holds no executable; or it runs a build no list accepts, where `swap.on_unverified = stop`. |
| `programs_unread` | a program a venue runs was never read, and 60 s have not passed since the start; or, under `verify.on_unverified = stop`, every venue is held out with none of its programs read, or every token program was never read: a router does not say ready on venues or token programs it knows nothing of. A known upgrade is not that. |
| `store_unread` | what the store held at the start, a snapshot's records (a cold start holds none), is not read again yet: the repair of the feed's first hole is not done. Until it is, every pool loaded is behind the gate and a quote would be refused `reread_gate` or priced on the few pools the feed wrote since, so the router does not say ready. A hole later on, once a repair was done, is not red by itself: a request whose search meets a pool behind the gate reads it first, and is refused (`reread_gate`) where it is still behind once read; the others are served. **It is red where holes keep that from working**: fewer than one pool in 20 is served and no read lifts the gate (the node is below the last hole's end, and answered the repair nothing past it), for 15 s more than the router served. So holes that come one after another, each moving the end the repair is to reach, are red, though the repair never stands still (`reread_stalled`); one hole soon repaired, holes each repaired before the next, a few pools or one pair behind the gate are not. **It is red too where a repair that reads again everything held** (the provider serves no blocks, or the hole is too long for them) **keeps more than half of the pools behind the gate, or one that a quote between the first two hubs looks at, for those 15 s**, the node past the hole's end or not: a request reads 64 pools at most, and one that goes through a coin of more, as wrapped SOL or USDC, is refused for as long as the repair lasts, minutes where much is held. There it ends once half of the pools are served and a quote of the first hub for the second (`route.hubs`: wrapped SOL for USDC by default) meets none behind the gate, on a router that holds a pool of the two; the router refuses every quote until then, those it could have answered on the pools read too, so that whoever chooses between routers sends them elsewhere. Otherwise it ends at the first verdict that finds a pool in 20 served or the repair done; where the node is past the hole's end again and no pool is read yet, 15 s later at the latest, so that it does not come and go with each hole. 15 s is more than one hole takes on a node that keeps up: a node 25 slots behind the feed is past the hole's end within 10 s, and its slot is asked every 2 s. How long it lasts is the repair's: the keys its blocks wrote where the node serves blocks (`rpc.blocks`) and the hole is short, else everything held read again at `rpc.calls_per_second`. |
| `chosen_unread` | light profile: the chosen coins' pools, and those between the core hubs, are not all read since the start, and 120 s have not passed. A quote before that is refused, or pays less than one a few seconds later. |
| `reread_stalled` | a repair after a hole in the feed made no progress for 300 s. |
| `memory_cap_too_small` | to stay under `memory.max_gb` the router forgets accounts written or used in the last 150 slots. |
| `cannot_admit:<part>` | a part of the ledger of bytes could not admit an entry. No part refuses one by design (each forgets what is least fresh first): a refusal is a fault, and stays red until a restart. A module's own part (its tap) counts. |
| `internal` | a task of the router, or work it gave a blocking thread, panicked (a fault: red until a restart, and counted in `dad_router_task_panics_total`); or the last verdict is over 5 s old. |

Each red is turned on by the part of the router that sees its cause, and
proved both ways where that part is written. This router has every red; the
two of the `swap` deploy ([the deploy](deploy.md)) and `programs_unread`
([when a venue upgrades its program](upgrade.md)) come with its guard. The
feed's are read as the feed pushes: no slot for 60 s counts from the start
where none came yet, and a feed that speaks again is green at once.
`clock_missing` and `rent_unreadable` are read from the store's own copies
of the two sysvars, which the router subscribes to and reads from the node
at the start until each is held; after that it asks the node for the
`Clock` only while the slot its copy states is more than 8 slots behind the
head, once a second at most.
While a repair runs, `warming` says how far it went: `covered_since`, the
end of the latest hole, and `reread_done_to`, the end of the latest one
repaired.

## Warnings

The service logs a line each time the verdict or its warnings change.
The self-check's alarms (`unroutable:<venue>`, `selfcheck_blind:<venue>`,
`selfcheck_dropping`) also get a line at `warn` when one turns on and when
it turns off (`selfcheck_alarm`, with `alarm` and `on`), never one for each
trade. Each fill that passes a bar the router acts on (model or wire) gets
one line at `warn`, `oracle_violation`, with `venue`, `pool`, `signature`,
`slot`, `axis`, `quoted`, `real` and `bps`; the last three of a venue are
also in `/venues`, under its `oracle.violations`. A venue whose module never routes it by design (`Module::declined`:
a program that refuses the `swap` program as its caller, a swap that
carries a handle issued off chain) raises neither `unroutable` nor
`selfcheck_blind`; its trades are counted all the same.

| Code | Said while |
|---|---|
| `memory_unlimited` | no `memory.max_gb` is set: the router holds what the feed brings. |
| `memory_accounted_only` | no figure of the kernel's has been read (it is read once a second where the kernel gives one, `/proc/self/status`): the limit is held on what the router counts alone. |
| `subscription_narrowed` | the provider took the subscription only narrowed. |
| `keys_left_out` | more accounts are asked for by address than a subscription names: the feed streams the first by its rank and leaves the rest out, which nothing follows. Under the light profile their pools are read at each request ([the profiles](profiles.md)). |
| `chosen_unfollowed` | light profile: accounts of the chosen coins are not in the feed's subscription 10 s after they were asked for, with how many of how many and how many keys the feed took. Their pools are not quoted from memory past 8 slots: each request reads them. |
| `subscription_unanswered` | light profile: keys the feed subscribed that its provider did not say it applied 10 s after, with how many of how many. Until it says so none of them is followed: their pools are quoted from memory only within 8 slots of a read, and each request that may read reads them. |
| `transactions_unseen` | `feed.transactions = true` is stated, and the feed pushed accounts of the venues' programs for 60 s and no transaction, with how many accounts: the feed streams none, and the full profile's vaults are followed by nothing. The node's reads are not counted, only what the feed pushed, each account once however often the full queue made the feed push it again. Run a feed that streams transactions, or `profile.kind = light`. |
| `accept_unread` | the file `verify.accept_file` names did not read when it was read again, or a line of it is no SHA-256: the builds it accepted when it last read are kept, and the detail says why. |
| `verdict_late` | the last verdict is over a second old, and not yet 5 s: the task that keeps it waits for its turn, and the verdict stands. |
| `forks_unseen` | the feed does not say which slots died: a dead fork's write stays until read again. |
| `feed_without_transactions` | the feed streams no transaction: vaults are followed by address and the checks that read trades are off. Said under the light profile: the full profile refuses to start on such a feed. |
| `feed_on_standby` | the feed of record is silent and the standby is followed. |
| `node_failing` | reads of a repair failed, as many in a row as it says. |
| `partial_vaults` | a vault known from a balance alone waits for its full read. |
| `snapshot_left_out` | the last snapshot left out what did not fit. |
| `snapshot_failing` | the last snapshot could not be written, or held under a tenth of the one before it and replaced nothing (`snapshot.suspect`). |
| `directory_unavailable` | the directory of pools on disk set aside a base file that did not read (its notes are found again as pools never seen are), a note could not be written (no coin is listed again from it until a restart), or a merge of its logs failed. |
| `directory_in_memory` | the pools the router does not hold are noted in memory, a part of the ledger, and are lost at a restart: set `state.dir`. |
| `unclaimed:<venue>` | writes of accounts owned by a venue's program that no watch claims and the store did not hold; the detail counts drops since startup. |
| `outgrown:<venue>` | an account a pool of the venue reads changed length, and no watch of its module claims it as it is: the program changed its layout. A module that reads one exact length refuses the pool, which leaves the routes; one that reads longer accounts prices it on the new bytes. The detail names the first such account, its pool, how long it is, how long the module reads it, and how many more there are (64 are kept at most). It clears once the module claims the account again, or the router no longer holds it. An account with no leading bytes of its own is asked of the feed by its length, so its growth is seen at its next read from the node and not at its write, unless another watch of its venue follows the program at any length. Update the module. |
| `unverified:<venue>` | a venue's program runs a build its module was not proved on; or, named `SplToken` or `Token2022`, a token program runs a build other than the one the repository holds it to (`dad_verify::TOKEN_BUILDS`). No list accepts it. |
| `own_proof:<venue>` | a venue runs a build no list names and is served on this router's own proof of it (`verify.own_proof`), with the pools that showed they trade and no other; the detail counts them and says why others stay out. Prove the build and name it: until then the rest of the venue waits. |
| `build_refused:<venue>` | a venue is held out for a build this router's own proof refused: a fill is not what the module quotes, its quotes are further off on the whole than on the build before, no price is read of more of its trades than before, or its swaps fail; the detail names which. It stays out until a list names the build or another replaces it; also until the venue's other pools show their prices again, on ten times the trades (a hundred once a second pool priced wrong); and where our swaps failed, until one runs. |
| `unroutable:<venue>` | more than ten of the last thousand trades of a venue in the self-check's sample (the forgotten, the fetching, the stopped and the emptied apart) are on pools the router cannot route; the detail counts them by outcome. |
| `held_out:<venue>` | a venue is held out of routes: unverified under `verify.on_unverified = stop`, or red for its fills under `selfcheck.stop_on_red`; the detail names why, or the bar it passed; for a build no list names, also what this router's own proof of it (`verify.own_proof`) still lacks: the fills priced of those asked for, the swap of ours that fails and why, or that the node simulates none. A plan pinned through it is answered 409 `venue_unverified`, or `venue_red` with the bar it passed. A request that loses its every candidate to a venue red only for fills whose state a hole in the feed may have left short is refused 422 `stale`, until a fill shows the module right or wrong on a whole state, the repair shows that the hole lost nothing of the state judged, or no fill was judged for 150 slots after it. Named `SplToken` or `Token2022`, a token program unverified under `stop`: every route that moves a token of it is held out, a quote or a build of one answered 409 `token_program_unverified`. Never red: an upgrade of SPL Token holds out nearly every route, for wrapped SOL and USDC are its tokens, and the warnings say so. |
| `probation:<venue>` | a venue red for its fills is let back in and not proved again yet: it went unjudged while the check judged four fills elsewhere (eight requests refused no route while it was held out, each of a mint one of its pools trades: requests the hold cost), doubled after each probation that failed; or it was red only for fills whose state a hole in the feed may have left short, and a fill since showed it right on a whole one. Twenty clean fills turn it green. The detail names the bar it passed. |
| `selfcheck_blind:<venue>` | a transaction writes a venue's pools (as the feed says: a read of them, at the start or by a repair, is none) and no trade of it has reached the self-check for 1,024 slots; or, of its last thousand trades on pools whose state before is kept (64 at least), fewer than 64 were judged against their fills, at a share that would leave fewer than 64 of a thousand; a fill not judged for what the chain did (another writer of the pool in the slot, no fill, the pool traded twice, the slot unconfirmed, no state kept, another call on the pool, a swap its module does not price by design) is not counted among them. A venue whose every trade is told `late` is not judged, and this warning is what says so, once 64 of its trades on the pools sampled were told: one pool in 16 is by default (`selfcheck.sample`), so about 1,024 trades of the venue where they are spread over many pools. Until then only the count `late` of `dad_router_selfcheck_fills_total` shows it. Not said while `selfcheck_off` is. |
| `selfcheck_unconfirmed` | the feed of record streamed 150 slots or more and said none confirmed: the self-check judges a fill only on slots the feed said confirmed, so it judges none. The detail counts the slots. |
| `selfcheck_dropping` | the self-check dropped more than one trade in a hundred offered lately, for want of room. |
| `selfcheck_off` | the feed of record streams no transaction, or the router has no feed: the self-check sees no trade. With a feed, the light profile alone runs so: the full profile refuses to start on a feed that streams none. |
| `rent_declines` | a build was refused for want of a rate of the rent within the last 1,024 slots; the detail counts them since the start. |
| `log_behind` | the log's ring is near full. |
| `bound_near:<part>` | a fixed part that holds work (a queue, the cold path's flights, the log's ring) holds at least 90% of its byte bound. `bound_near:state` uses total state bytes against the shared state bound. A memo sits at its share by design, and so do `store.shards`, `addresses.threads`, `store.balances`, `cold.clean` and `index.before`: none of them is warned. The warning clears when occupancy falls below the threshold. |
| `join_stalled` | 32 builds or more answered and none joined to a transaction that landed, while transactions of the `swap` program land: the builds' identifier no longer matches what lands. |
| `row_misnumbered:<venue>` | the row of a venue's program in the deploy's config carries another number than the venue's module: the row is not the venue's, and the venue is served on its own single steps, as one with no row; the detail says both numbers. |
