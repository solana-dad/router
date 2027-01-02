# Settings

The router reads **one file** of settings, named by the variable
`DAD_ROUTER_SETTINGS` (unset: no file), and the environment over it. With
neither, every key has its default, and the router reads the chain from
one public provider: its reads from **https://solana.dad**, which needs
no token at one call a second, and its feed from
**https://grpc.solana.dad**, which needs one (`feed.token`). Any other
provider is two settings away ([what a provider says](providers.md)).

```text
# A comment: a line that starts with `#`.
[feed]
url = https://grpc.solana.dad

[memory]
max_gb = 8
```

- A section is `[name]` on a line of its own; a setting is `key = value`,
  its value the text after the first `=` with the white space around it
  taken off.
- Each key is overridden by the variable `DAD_ROUTER_<SECTION>_<KEY>`, in
  capitals, which wins over the file: `DAD_ROUTER_MEMORY_MAX_GB` for
  `max_gb` of `[memory]`.
- **What does not read stops the start, named**: a key that is no key, a
  section that is no section, a key set twice in the file, a variable
  `DAD_ROUTER_*` that names no key, and a value that does not read, in the
  file or in a variable. Nothing falls back to its default in silence; the
  error names the line or the variable, the key and the value (a secret's
  never).
- A number is decimal digits alone: no sign, no separator, no unit. A
  switch is `on` or `off` (`true`/`false`, `yes`/`no`, `1`/`0` also read).
  A list is words separated by commas. `none`, or nothing after the `=`,
  leaves a key that may be unset unset; `memory.max_gb` alone refuses an
  empty value, which is more likely a template left unfilled than a
  choice. An amount of memory is a decimal number of GiB (`8`, `4.5`), at
  least 1.
- At its start the router prints every key with the value it runs with,
  `section.key = value`, in the order of this page: a token or a secret as
  `***`; of an address, a user and password before the host as `***@` and
  anything after the host as `/***`, where a provider may hold a key. An
  error shows a value masked the same way, and never one that is not
  text. The service's log names no host at all: it prints a provider's
  address as its scheme and `***`, an address it listens on as `***:` and
  its port; of settings that do not read it prints the line's number or
  the variable, the key, and why with nothing of the value or the line
  (an address may be pasted anywhere); and a provider's failure as a word
  of what kind it was, never what the provider wrote.

The commitment the router reads at is not a setting: it reads at
`processed`. Nothing is reported to anyone. The constants that are not
settings are on their crate's page.

## Memory

`memory.max_gb` (`DAD_ROUTER_MEMORY_MAX_GB`) is the most memory the process
holds, in GiB. The router keeps every structure under it by forgetting what
is least fresh before it admits something new; a value that does not read,
0, or under 1 stops the start, and so does one that leaves the accounts
and pools less than 8 MiB beside every other part (the store's own fixed
part, its shards' first tables and chunks, 6,356,992 bytes, among them):
the most the store's ring of ages can take, to reach a write a window of
slots behind the head, and a mebibyte beside it. Unset, the router holds what the feed brings,
and readiness warns `memory_unlimited`. An empty value stops the start
too: leave the key out, or write `none`, for no limit.

What is least fresh: a pool is as fresh as the last write the chain made to
one of its own accounts, or the last quote served through it; an account no
pool reads, as its last write. The router forgets the oldest first, a pool
whole, once what it holds is over the limit's share for accounts and pools,
down to 90 % of it; the arrays of a pool that walks, past the three nearest
its price each way, age eight times as fast. Where that may take what was
written or quoted in the last 150 slots, the limit is too small for the
pools followed, and readiness is red, `memory_cap_too_small`. The kernel's own figure of what the process
holds is read once a second: from 90 % of the limit on, the router may
hold only what fits the room that figure leaves under 95 % of the limit, and
over 95 % it forgets a byte for each byte over. What the process holds so
settles at 95 % of the limit, however much more it holds than the router
counts. The router's own memory beside what it counts (its code, its
threads' stacks, the buffers of its sockets, and its threads' search
buffers below) is in the 5 % of the limit nothing counts, and must fit
there: read on a machine of 16 cores, the router started and idle, its
feed not answering, it holds 16 MiB, and the search buffers of its 16
threads that answer hold 16 MiB at most between their requests, where 5 %
of the least limit, 1 GiB, is 51 MiB.

A thread that answers keeps two sets of buffers between its requests.
They are not the market's, which the router can forget to make room:
each is a thread's own, bounded, and in the kernel's figure the limit is
held on. The search's, which the ledger does not count, are the lists
and the prices of the asks the thread searched, 1 MiB at most at their
capacities: a thread whose buffers hold more when a request ends, after
an ask on a pair of thousands of pools, lets them go, and the next
request grows its own. After every ask of the perf workspace's market of
real size they hold 172,968 bytes, by their capacities and by the
allocator's count alike (`perf/tests/router_market.rs`). The assembler's
hold the wallets' addresses a thread derived, 2,129,920 bytes once made
([the build](build.md)), and the ledger counts them: the fixed part
`addresses.threads`, charged as the router starts for every thread that
may answer and for the writer, 36,208,640 bytes on 16 cores ([the
metrics](metrics.md#the-memory)).

The limit is held inside the process. **Do not set a cgroup soft limit
(`MemoryHigh`) on the router's service**: the kernel would reclaim and
throttle the process under it while the router still counts what it holds
as allowed, and its answers would slow down for no reason it can see. A
hard limit above `max_gb` (`MemoryMax`) is a safety net, not a way to set
the size.

## Every key

| Key | Variable | Default | What it is |
|---|---|---|---|
| `feed.kind` | `DAD_ROUTER_FEED_KIND` | `yellowstone` | The source the feed is read with: one of those the service is built with (`yellowstone`, any Yellowstone gRPC endpoint), which it checks. |
| `feed.url` | `DAD_ROUTER_FEED_URL` | `https://grpc.solana.dad` | The feed's endpoint, `http://` or `https://`. |
| `feed.token` | `DAD_ROUTER_FEED_TOKEN` | `none` | The feed's token, sent as the provider asks; a gRPC feed asks for one. A secret. |
| `feed.standby_url` | `DAD_ROUTER_FEED_STANDBY_URL` | `none` | A second feed, followed for its slots alone, which takes over when the first is silent. |
| `feed.standby_token` | `DAD_ROUTER_FEED_STANDBY_TOKEN` | `none` | The second feed's token. A secret. |
| `feed.max_keys` | `DAD_ROUTER_FEED_MAX_KEYS` | `none` | The most accounts one subscription names by address; unset, what the provider says, else 1,000. |
| `feed.transactions` | `DAD_ROUTER_FEED_TRANSACTIONS` | `none` | Whether the feed of record streams transactions, stated for an endpoint that does not say (`on` or `off`); unset, what the provider says, and none where it says nothing. The full profile starts only on a feed that streams them ([what a provider says](providers.md)); where `on` is stated and none comes while the venues' accounts do, readiness warns `transactions_unseen` after 60 s. |
| `feed.zstd` | `DAD_ROUTER_FEED_ZSTD` | `off` | Ask the feeds to compress what they stream with zstd (`on` or `off`). Less than half the bytes come, for a few hundredths of a core more: worth it where the traffic is paid for or the line is narrow. An endpoint that does not compress streams as before. |
| `rpc.url` | `DAD_ROUTER_RPC_URL` | `https://solana.dad` | The node the router reads from, `http://` or `https://`. |
| `rpc.token` | `DAD_ROUTER_RPC_TOKEN` | `none` | The node's token. A secret. |
| `rpc.token_in` | `DAD_ROUTER_RPC_TOKEN_IN` | `path` | Where the token goes: `path` (the address's last segment), `header` or `query`. The service's reader puts it in the path alone: with a token, `header` or `query` stops its start, named; a provider that wants its key in a query has it written in `rpc.url`. |
| `rpc.calls_per_second` | `DAD_ROUTER_RPC_CALLS_PER_SECOND` | `1` | The calls a second the router makes to the node, all callers together: 1, what the public endpoint answers with no token (one call a second); with a token, what its provider allows. |
| `rpc.first_byte_ms` | `DAD_ROUTER_RPC_FIRST_BYTE_MS` | `6000` | How long a call waits for the first byte of its answer. |
| `rpc.body_ms` | `DAD_ROUTER_RPC_BODY_MS` | `12000` | How long a call waits for the whole answer. |
| `rpc.market_lookup` | `DAD_ROUTER_RPC_MARKET_LOOKUP` | `none` | Enable (`true`) or disable (`false`) `getMarket` pool hints explicitly. `none` asks `rpc.discover`. |
| `rpc.blocks` | `DAD_ROUTER_RPC_BLOCKS` | `none` | State (`true`) or deny (`false`) that the node serves `getBlock`. `none` asks `rpc.discover`, and where it does not name `getBlock`, one block (of the first slot, with no transaction): a block, or the node's word that it has no such block, is a yes. With blocks, a hole in the feed of 600 slots at most is repaired by reading the keys its blocks wrote; without, everything held is read again, and its pools are refused `reread_gate` until it is. The hole of a start from a snapshot read whole begins 64 slots below the slot the store was settled at when it was saved (confirmed, no write it missed waiting to be read, no repair running), and is read by its blocks where it is 1,500 slots at most and they cost less than reading everything again (a block weighs 16 calls of 100 accounts), what the store holds above that slot read again too; a cold start, a file cut short or bad, or one saved mid-repair, is read again whole. |
| `rpc.block_stats` | `DAD_ROUTER_RPC_BLOCK_STATS` | `none` | State (`true`) or deny (`false`) that the node serves `getBlockStats`. `none` asks `rpc.discover`. With it, the price a build that delegates its priority fee (`"auto"`) is made with is the middle of the newest 150 blocks' 90th percentiles of what their transactions paid a compute unit; without, or where that read has no answer, the 75th percentile of the recent prioritization fees of three accounts. |
| `rpc.program_scan` | `DAD_ROUTER_RPC_PROGRAM_SCAN` | `none` | State (`true`) or deny (`false`) that the node serves `getProgramAccounts`. `none` asks `rpc.discover`. With it, a coin never seen is looked for by a scan of each venue's program, and the venues whose modules ask for a census have every pool listed once, a minute past the start, so that a pool that trades seldom is quoted before its next trade. |
| `profile.kind` | `DAD_ROUTER_PROFILE_KIND` | `full` | `full`: every venue of the build, every pool the feed brings; it refuses to start on a feed of record that did not say it streams transactions (`feed.transactions` states it). `light`: the coins `profile.mints` names and nothing else, by address, for a small machine. See [the profiles](profiles.md). |
| `profile.venues` | `DAD_ROUTER_PROFILE_VENUES` | `all` | The venues of the build the router runs, by any spelling of each, under either profile: a venue left out is not asked of the feed and none of its pools is held. A name of no venue stops the start. |
| `profile.exclude_venues` | `DAD_ROUTER_PROFILE_EXCLUDE_VENUES` | `none` | Venues left out of those `profile.venues` keeps, by any spelling of each. A name of no venue, or a choice that leaves none, stops the start. |
| `profile.experimental` | `DAD_ROUTER_PROFILE_EXPERIMENTAL` | `none` | The experimental modules of the build turned on, by any spelling of each venue: a module merged is experimental, off by default, until the maintainers make it stable ([from merged to live](add-a-protocol.md#9-from-merged-to-live)). An experimental venue not named here is not in the router, as if left out; `profile.venues` and `profile.exclude_venues` then choose among the stable ones and these. A name of no venue stops the start, and so does an experimental venue `profile.venues` names that is not named here; a stable venue named here is on anyway. |
| `profile.mints` | `DAD_ROUTER_PROFILE_MINTS` | `none` | Under `light`, its coins, by address: 1 to 64, no hub among them. Under `full`, an allowlist: a pool is followed only where both its mints are listed, and the feed is asked for the venues' pools of those mints alone ([the profiles](profiles.md)). |
| `profile.pools` | `DAD_ROUTER_PROFILE_POOLS` | `none` | Under `full`, an allowlist of pools by address: only those are followed, and the feed is asked for them by address in place of the venues' pools by owner. Under `light` it stops the start. |
| `profile.reread_limit` | `DAD_ROUTER_PROFILE_REREAD_LIMIT` | `64` | Under `light`, the most pools the feed does not follow, older than 8 slots, one request reads before it is answered, 1 to 1024, in reads of 32 pools; a pair with more is refused `reread_limit` ([the profiles](profiles.md)). Raising it answers pairs of more such pools at the cost of more accounts read a request. Under `full` it is not read. |
| `memory.max_gb` | `DAD_ROUTER_MEMORY_MAX_GB` | `none` | The most memory the process holds, in GiB (see above). |
| `state.dir` | `DAD_ROUTER_STATE_DIR` | `none` | The folder the snapshot and the directory of pools are kept in; unset, nothing is kept on disk and the pools noted are held in memory, which readiness warns of. |
| `snapshot.every_s` | `DAD_ROUTER_SNAPSHOT_EVERY_S` | `300` | Seconds between two snapshots of the store; 0: only the one at shutdown. |
| `snapshot.max_gb` | `DAD_ROUTER_SNAPSHOT_MAX_GB` | `none` | The most a snapshot writes, in GiB; it then says what it left out. |
| `directory.max_gb` | `DAD_ROUTER_DIRECTORY_MAX_GB` | `2` | The most the directory of pools keeps in its base on disk, in GiB: a merge past it leaves out the notes seen least lately. Beside the base it keeps its newest log (closed past 4 MiB) and the runs closed logs are folded into, up to 128 MiB or 16 runs before a merge, 17 at most (what one merge streams, the oldest; a folder left by merges that failed holds more until they are merged that many at a time); a merge writes a second base before it renames it, and the work of a run or a merge is the fixed part `cold.merge` (17.6 MiB). |
| `listen.api` | `DAD_ROUTER_LISTEN_API` | `127.0.0.1:4700` | Where the service answers quotes and builds. |
| `listen.metrics` | `DAD_ROUTER_LISTEN_METRICS` | `127.0.0.1:9104` | Where the service answers `/metrics`. |
| `listen.events` | `DAD_ROUTER_LISTEN_EVENTS` | `none` | Where the service streams what it did, one JSON object a line (`GET /events`), for a program beside it that keeps or shows it: quotes with their steps and refusals, builds, the trades the self-check judged, readiness, the requests turned away before a search, holes of the feed, venues, their programs, and the metrics. Unset: no port, no buffer, no task, no cost. Set, it keeps the last 8 MiB of events, a part of the ledger (`events.ring`); a reader that is slow or gone loses events and is told which, and no quote waits for it. It asks for no token: an address only its readers reach, as `listen.metrics`; they name it by that address, or by a name with no dot. |
| `listen.max_connections` | `DAD_ROUTER_LISTEN_MAX_CONNECTIONS` | `4096` | The most connections open at once on each port, 1 at least: one accepted past it is closed at once, unread, and counted (`dad_router_connections_refused_total{port}`). As many as `request.in_flight`, so that every request in flight has its connection. Each connection is a descriptor: the process's limit (`ulimit -n`, systemd's `LimitNOFILE`) wants room for both ports' connections and the rest, 16384 for the default; under it, the port stops accepting until a descriptor is free. |
| `swap.program` | `DAD_ROUTER_SWAP_PROGRAM` | `DADMMjfNnY6z8H9h9RfHZ9tfarBySsj4Yb65qLyKJDAD` | The deploy of the `swap` program routes are built through: the reference deploy by default. |
| `swap.accept_builds` | `DAD_ROUTER_SWAP_ACCEPT_BUILDS` | `repository` | The builds of that program accepted: those the repository lists, and, where a list of SHA-256 of executables in hexadecimal is given, those too. |
| `swap.on_unverified` | `DAD_ROUTER_SWAP_ON_UNVERIFIED` | `stop` | What a build of the deploy no list accepts does: `stop` builds through it, or `warn`. |
| `route.max_steps` | `DAD_ROUTER_ROUTE_MAX_STEPS` | `4` | The most steps a route takes, 1 to 4. |
| `route.hubs` | `DAD_ROUTER_ROUTE_HUBS` | `So11111111111111111111111111111111111111112,EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v,Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB,J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn,mSoLzYCxHdYgdzU2g81QPfoGhUqx6sxu7vmfRBs4WmY` | The mints most routes cross, the first three the core ones: wrapped SOL, USDC, USDT, then two staked SOL mints. |
| `route.split` | `DAD_ROUTER_ROUTE_SPLIT` | `on` | Whether an amount may be split over up to four routes, where the request does not say `allowSplit=false`. |
| `route.max_routes` | `DAD_ROUTER_ROUTE_MAX_ROUTES` | `5` | The most routes an answer offers, the one served first. |
| `route.work` | `DAD_ROUTER_ROUTE_WORK` | `1024` | The most pool quotes one ask may spend. |
| `route.between_busy` | `DAD_ROUTER_ROUTE_BETWEEN_BUSY` | `on` | Whether the look at every middle reads every middle between two busy mints (256 pools or more each), from what the index keeps of each busy mint's pools with each neighbour; `off`: the hubs there. On, the index works those out once a slot, at its first boundary, for the pools that changed, and each pool's spot and ladder (what it pays at most, and with impact at amounts in powers of two, a few quotes a state, worked out the first time the rates or a search read them), and a search between two busy mints prices more routes, three steps through two plain mints among them. |
| `route.helpers` | `DAD_ROUTER_ROUTE_HELPERS` | `0` | The threads that run ahead of an ask of many pools, 0 to 4 or `auto`. `0`: none. A fixed count does not check host load. `auto`: 3 from 8 cores, 2 from 6, 1 from 4, none under 4. Every 100 ms it checks for at least one idle core per helper plus one, counting the router’s CPU time back as available. Without usable host and process CPU readings from `/proc`, `auto` stays off. |
| `guard.fee_bps` | `DAD_ROUTER_GUARD_FEE_BPS` | `1000` | The most a trade's venues may keep as fees, in basis points, unless the request says otherwise. |
| `guard.impact_bps` | `DAD_ROUTER_GUARD_IMPACT_BPS` | `1000` | The most a trade may pay against the pair's price, in basis points, unless the request says otherwise. |
| `guard.unknown_impact` | `DAD_ROUTER_GUARD_UNKNOWN_IMPACT` | `decline` | What a route whose impact nothing measures does: `decline` or `serve`, unless the request says otherwise (`acceptUnknownImpact`). These three are the limits of every quote, build and subscription that names none (`maxFeeBps`, `maxImpactBps`). A route served over the built-in limits (1000 and 1000) still carries `fee_over_limit` or `impact_over_limit` for its build to acknowledge, and the built-in impact limit decides which other route of a pair is a reference. |
| `guard.stopped_slots` | `DAD_ROUTER_GUARD_STOPPED_SLOTS` | `1500` | How many slots a stopped pool's last state is a price to hold trades to. |
| `build.read_wallet` | `DAD_ROUTER_BUILD_READ_WALLET` | `on` | Whether a build reads the wallet's accounts the request does not state. One a venue of the route must know to say whether it serves the wallet is read either way. |
| `build.jit_routing` | `DAD_ROUTER_BUILD_JIT_ROUTING` | `off` | `off`, `auto` or `on`: whether a split is sent as one `JIT` group, priced by the swap program when it runs, where a request does not say (`jitRouting`). `off` refuses no request and folds none: leave it off until the deploy runs a build with `JIT` ([Building a route](build.md)). |
| `build.jit_bins` | `DAD_ROUTER_BUILD_JIT_BINS` | `on` | `on` lets a `JIT` group hold a pair of liquidity bins (kernel 4, a build after `f0f88aed`) where the config's row admits `HOP_MIN_OUT` for it; `off` folds no split that names one. |
| `build.tip_account` | `DAD_ROUTER_BUILD_TIP_ACCOUNT` | `96gYZGLnJYVFmbjzopPSU6QiEV5fGqZNyN9nmNhvrZU5` | The account a tip is paid to where a request asks for one by its lamports alone (`jitoTipLamports`): by default the first of the block engine's public tip accounts, as the router has always tipped; `none`: such a request is a 400. |
| `ticket.secret` | `DAD_ROUTER_TICKET_SECRET` | `none` | The secret route tickets are signed with, 32 characters at least; none: no tickets. A secret. |
| `ticket.ttl_s` | `DAD_ROUTER_TICKET_TTL_S` | `60` | Seconds a ticket is good for. |
| `request.quote_ms` | `DAD_ROUTER_REQUEST_QUOTE_MS` | `2000` | A quote's deadline: past it the answer is 503 `request_deadline`; a live quote of the stream is held to it too. |
| `request.build_ms` | `DAD_ROUTER_REQUEST_BUILD_MS` | `5000` | A build's deadline: past it the answer is 503 `request_deadline`. |
| `request.cold_ms` | `DAD_ROUTER_REQUEST_COLD_MS` | `500` | How long a request that has no route in memory, or a build, waits for the pools the router does not hold to be read. A quote the router can answer from memory never waits for a read: it is answered at once, and what its coins miss is read behind its answer, so its first answer can pay less than the next. The one exception is a pool behind the gate (a hole in the feed being repaired): a request whose search meets one reads it within this, and is refused where it cannot, never answered on the pools left. A build never takes that answer: the build of a pair waits for the read and is quoted on what it brought; a ticket, or a quote sent back, whose pair has a coin not looked for in full waits for the read and is then held to the guard on what it brought. A build that stops waiting before its read lands is answered `discovering`, never built. A request that stops waiting before its read lands is answered `discovering` where memory would decline, never told no. |
| `request.in_flight` | `DAD_ROUTER_REQUEST_IN_FLIGHT` | `4096` | The most requests answered at once: past it one more is 503 `overloaded`. |
| `stream.max` | `DAD_ROUTER_STREAM_MAX` | `1024` | The most live quote streams. |
| `stream.per_connection` | `DAD_ROUTER_STREAM_PER_CONNECTION` | `16` | The most live quote streams of one connection. |
| `selfcheck.sample` | `DAD_ROUTER_SELFCHECK_SAMPLE` | `16` | The self-check looks at one trade in this many, by its signature, and keeps the state before each publish of one pool in this many, by its address, to judge its fills. |
| `selfcheck.kept_mib` | `DAD_ROUTER_SELFCHECK_KEPT_MIB` | `8` | The memory, in MiB, the states kept before the trades of the pools sampled take (the ledger's part `index.before`, out of `memory.max_gb`), 1 to 65536. Past it the oldest go first, and a fill whose state before went is not judged (`not_kept`): with a lower `sample`, more pools are kept and more memory holds them as long. |
| `selfcheck.stop_on_red` | `DAD_ROUTER_SELFCHECK_STOP_ON_RED` | `on` | Whether a venue the self-check finds red, its quotes against its fills, is held out of routes; a plan pinned through it is then answered 409 `venue_red`. |
| `verify.on_unverified` | `DAD_ROUTER_VERIFY_ON_UNVERIFIED` | `stop` | What a venue whose program runs a build its module was not proved on, and no operator accepts, does: `stop` leaves it out of every route, quote and build, and a plan pinned through it is answered 409 `venue_unverified`; `warn` quotes and builds through it all the same, on a program the router has not proved, each of its steps said `unverified`. |
| `verify.accept` | `DAD_ROUTER_VERIFY_ACCEPT` | `none` | More builds of venues' programs accepted, by the SHA-256 of their executable, in hexadecimal. |
| `verify.accept_file` | `DAD_ROUTER_VERIFY_ACCEPT_FILE` | `none` | A file of more builds of venues' programs accepted: one SHA-256 of an executable a line, in hexadecimal; an empty line, or one that starts with `#`, says nothing. It is read at the start, where a line that does not read stops the start, and read again every 2 s while the router runs: a build it lists is accepted, and one it no longer lists is not, within seconds and without a restart. A file that does not read then keeps the builds it last listed, with the warning `accept_unread`. The builds of `verify.accept` are accepted beside it. |
| `verify.own_proof` | `DAD_ROUTER_VERIFY_OWN_PROOF` | `on` | Whether a venue held out for a build no list names comes back by itself, with the pools the router has seen trade on it: others' fills quoted as well as on the build before, and its own swaps run by the node without being sent. Under `verify.on_unverified = stop` alone. |
| `log.level` | `DAD_ROUTER_LOG_LEVEL` | `info` | `error`, `warn`, `info` or `debug`: the events of the process the log keeps. |
| `log.quotes` | `DAD_ROUTER_LOG_QUOTES` | `none` | Which requests the log keeps a record of, whatever `log.level` says: `all` or `none`. A record is about 580 bytes, so at a thousand quotes a second `all` writes about 50 GB a day, and a quote waits for room in the log's ring: one that finds it full is answered 503 `log_behind`. |
| `log.format` | `DAD_ROUTER_LOG_FORMAT` | `json` | One JSON object a line (`json`), or text for a person (`text`). |

[`router.example.conf`](router.example.conf) is a file to start from: it
sets a limit of 8 GiB and a folder for the router's state.
