# Metrics

The service exports what the router counts on its second port
(`listen.metrics`, `127.0.0.1:9104` by default), at `GET /metrics`, in the
text a Prometheus scrape reads (`text/plain; version=0.0.4`). Every name
starts with `dad_router_`. Families are written in the order of their
names, each once with its help and its type, and the same figures always
give the same bytes. A label's values are a closed set, fixed when the
process starts (the parts of the ledger the router declares): no value is
made from a request, and none names a host, a key or a client. Nothing is
sent anywhere: a scrape reads them. A build may write a series again
under another name (`dad_service::Parts::aliases`): the same value and
the same labels, the repository's name beside the other. An alias that
is a name already written makes the scrape fail.

The request surface's own series are under
[the request surface](#the-request-surface).

## The memory

The ledger of bytes, one series a part (`part`, its name: `store.rows`,
`index.states`, `log.ring`, ...).

| Series | Type | What it is |
|---|---|---|
| `dad_router_part_entries{part}` | gauge | Entries the part holds. |
| `dad_router_part_bytes{part}` | gauge | Bytes the part holds, as counted. |
| `dad_router_part_bound_bytes{part}` | gauge | Bytes the part may hold; -1: no bound. |
| `dad_router_part_evicted_total{part}` | counter | Entries the part forgot to make room. |
| `dad_router_part_evicted_bytes_total{part}` | counter | Bytes the part forgot to make room. |
| `dad_router_part_refused_total{part}` | counter | Entries the part could not admit: readiness is red `cannot_admit:<part>` while one did. |
| `dad_router_part_oldest_slots{part}` | gauge | The age in slots of the part's least fresh entry; -1: never said. |
| `dad_router_memory_limit_bytes` | gauge | The limit set (`memory.max_gb`); 0: none. |
| `dad_router_memory_budget_bytes` | gauge | The bytes the parts share. |
| `dad_router_memory_held_bytes` | gauge | The bytes every part holds together, of the budget. |
| `dad_router_memory_state_bytes` | gauge | The bytes of the accounts and the pool states, a part of those. |

A thread that quotes or builds keeps the wallets' addresses it derived,
2,129,920 bytes once made (16,384 places of 130 bytes, [the
build](build.md)): the fixed part `addresses.threads`, a memory for each
worker of the serve runtime (the machine's cores less two, one at least)
and for each of the router's two background workers, whose tasks quote,
and one for the writer, which opens the pools again.
It is charged whole as the router starts, an entry a thread, whether the
thread answered yet or not: on 16 cores, 17 entries, 36,208,640 bytes.

## The places of the pools

The index numbers each pool it holds at a place; a pool that leaves
gives its place to the next. A place given sixteen times is spent: it
waits, counted in `index.pools`, until every request that began before
has ended, and is then given back. So the places stay as many as the
most pools held at once, however many come and go. A request that
never ends holds every place spent after it began: it reads as
`index_asks_running` at 1 or more with `index_asks_era` standing still,
while `index_places_spent` and `index_places_wait_slots` grow, until
the store refuses for the room those places take (`part_refused_total`).

| Series | Type | What it is |
|---|---|---|
| `dad_router_index_places` | gauge | Places the index numbers pools at: the most pools held at once, and the spent places waiting. |
| `dad_router_index_places_spent` | gauge | Places whose lives are spent, waiting for the requests that began before to end: each counted in `index.pools`. |
| `dad_router_index_places_bound` | gauge | The most places the index numbers pools at, 268,435,456: past them a new pool is not held, `index.pools` counts the refusal and readiness is red. |
| `dad_router_index_units_bound` | gauge | The store's units, 16,777,216: a pool at a place past them is no unit of the store. |
| `dad_router_index_places_past_units` | gauge | Places past the store's units: their pools are never forgotten whole. |
| `dad_router_index_asks_running` | gauge | Requests reading the index now, the ranker's pass among them. |
| `dad_router_index_asks_era` | gauge | The era of the requests: it moves on, twice for a spent place to be given back, only once every request that began before its last move has ended. |
| `dad_router_index_places_wait_slots` | gauge | Slots the era has stood still while a spent place waits for a request that began before its last move; 0 where none waits for one. A lower bound of how old that request is, not how long the place has waited: a place spent after a quiet time in which the era did not move reads all of that time at once. |

## Readiness

| Series | Type | What it is |
|---|---|---|
| `dad_router_ready` | gauge | 1 ready, 0 not: every quote and build is answered 503. |
| `dad_router_ready_checks_total` | counter | `/ready` probes, on either port. |
| `dad_router_ready_refused_total` | counter | `/ready` probes answered 503. |
| `dad_router_task_panics_total` | counter | Tasks of the router, and work given to its blocking threads, that panicked: readiness is red `internal` once one did. |

## The log

| Series | Type | What it is |
|---|---|---|
| `dad_router_log_records_total` | counter | Records the log wrote. |
| `dad_router_log_behind_total` | counter | Requests answered 503 `log_behind` because the log's ring stayed full for 2 ms: none was served without its record. |
| `dad_router_log_lost_total` | counter | Events of the process (not requests) the ring did not take within a second. |
| `dad_router_log_failed_total` | counter | Records whose line the output refused. |

The ring itself is the part `log.ring` above.

## Following the feed

What the router's own tasks count of the feed, its holes, the node's
reads and the snapshot, whatever the feed's kind.

| Series | Type | What it is |
|---|---|---|
| `dad_router_feed_slot_age_ms` | gauge | Milliseconds since the feed last pushed a slot; -1: none since the start. Over 60 s readiness is red `feed_silent`. |
| `dad_router_gaps_total{cause}` | counter | Holes in what the feed gave, by cause: `started`, `detached`, `announced`, `parent_missing`, `overflow`. |
| `dad_router_repairs_total{how}` | counter | Repairs of holes done, `blocks` (by the keys their blocks wrote) or `reread` (by reading again what is held). A short hole that comes during a reread is repaired within it, by its blocks, and is not counted apart. |
| `dad_router_repair_blocks_given_up_total` | counter | Repairs by blocks that read again instead: a block the node failed to give three times (where it refuses one for its size, its transactions too), or a second hole that made the whole too long. A reread whose later hole's block is not given counts here too: it begins again. |
| `dad_router_repair_blocks_read_total` | counter | Blocks read for a repair. |
| `dad_router_repair_start_above_total` | counter | Accounts a start from a snapshot held above the slot it resumes from, read again beside the start hole's blocks. |
| `dad_router_repair_start_reread_total` | counter | Starts from a snapshot whose hole was read again whole: its blocks (one weighing 16 calls) cost more than reading everything the store held. |
| `dad_router_repair_reads_total` | counter | Accounts read for a repair at or past the hole's end. |
| `dad_router_repair_reads_below_total` | counter | Accounts read for a repair below the hole's end: asked again. |
| `dad_router_repair_jobs_failed_total` | counter | Reads of a repair that failed: each asked again after a wait. |
| `dad_router_repair_jobs_returned_total` | counter | Reads of a repair dropped unanswered: asked again. |
| `dad_router_repair_backlog` | gauge | What waits to be read for a repair. |
| `dad_router_repair_stalled_seconds` | gauge | How long a repair with a backlog has made no progress; at 300 readiness is red `reread_stalled`. |
| `dad_router_quotes_gated_read_total` | counter | Reads made for a request of the pools behind the gate its search met (a hole in the feed being repaired, a slot the chain left not read again), 32 pools a read, two reads a request at most. |
| `dad_router_quotes_gated_refused_total` | counter | Requests refused (`reread_gate`) because a pool behind the gate their search met was still behind once read (a node behind the feed), or more were behind than two reads bring. |
| `dad_router_dead_slots_total` | counter | Slots the chain left (said dead, off the confirmed fork, or off the fork of the tip as soon as a slot processed shows it), their writes read again. |
| `dad_router_forks_at_tip_total` | counter | Slots left as soon as a slot processed showed them off the tip's fork (the highest slot processed and its ancestors), before any confirmation: the pools that read what they wrote are behind the gate (`reread_gate`) until it is read again or written over by the fork taken. |
| `dad_router_forks_alive_total` | counter | Slots left at the tip that a later tip was built on again: alive, what they wrote verified again. |
| `dad_router_fork_writes_taken_total` | counter | Writes and balances of the feed the store had refused (a fork's write held at a higher slot) or held back (of a slot left), put once the fork was seen. |
| `dad_router_fork_writes_late_total` | counter | Writes and balances of a slot settled as left (said dead, or off a confirmed slot's fork) that came after it was: a fork's writes come late, never put. Before, such a write was put and held until written over. |
| `dad_router_fork_gated_pools` | gauge | Pools behind the gate (`reread_gate`: their quotes refused, the venue's other pools served) for a write of a slot the chain left, not read again nor written over by the fork taken yet; counted each time the slots left change. |
| `dad_router_fork_writes_lost_total` | counter | Of those held back, the ones let go as the hold (16,384 writes, 64 slots) was full. |
| `dad_router_lost_writes_total{outcome}` | counter | Writes transactions made, by what the check found: `expected`, `forgotten`, `covered`, `missed`, `unjudged`, `asked`, `read`; and `aged_mint`, a mint whose tokens a transaction moved, held for longer than 750 slots, read again (a burn the feed does not stream moves its supply), none where the feed streams every mint ([the providers](providers.md)); and `unchanged`, the reads of a lost write that found what the store held: an account the transaction passed writable and left as it was, which no feed streams. `missed` less `unchanged` is what the feed lost. They are read together, one call at a time: one leaves once an account due has waited 8 slots for others, or when it is full, and what is judged while it is out goes in the next. |
| `dad_router_watched_reads_total{input}` | counter | The `Clock` and `Rent` sysvars (`clock`, `rent`) asked of the node. |
| `dad_router_watched_reads_failed_total` | counter | Reads of them the node did not answer. |
| `dad_router_reader_calls_total{lane,outcome}` | counter | Calls the reader made to the node (`rpc.url`), by lane (`immediate`: a request waits on it; `background`) and by how each ended: `answered`, `refused` (an error of the node's own, its code in `dad_router_reader_last_refusal_code`), `too_large` (refused or cut for the size of its answer: a block of accounts is then asked in pieces, a program's data in parts), `limited` (the node asked to wait), `timeout`, `failed` (the connection, a server's error, an answer that does not read), `busy` (an immediate call the pacer did not let go, never sent). A call asked again counts each time. A node that refuses or cuts every call shows here while readiness says only `programs_unread` or quotes are refused `reread_unanswered`. |
| `dad_router_reader_limited_wait_ms_total` | counter | Milliseconds the node's limited answers asked the reader to wait, all told. |
| `dad_router_reader_splits_total` | counter | Blocks of accounts the node refused whole for their size, or answered unread, asked again in pieces of 10 keys, then one. |
| `dad_router_reader_last_refusal_code` | gauge | The JSON-RPC code of the node's last refusal (`-32602`, a provider's own such as solana.dad's `-32054` for an answer past its size cap); 0: none since the start. |
| `dad_router_blockhash_age_ms` | gauge | Milliseconds since the blockhash held was taken; -1: none. |
| `dad_router_blockhash_blocks_left` | gauge | Blocks of the held blockhash's life left, at least: a block counted for each slot passed since it was taken, the more of the head's count and the time's (50 slots in 20 s); under 100 it is not served, and a build of its bytes is answered 503 `blockhash_unavailable`. -1: none. |
| `dad_router_blockhash_from{from}` | gauge | 1 for where the blockhash held came from: `feed` (its block meta) or `node`. |
| `dad_router_blockhash_blocks_total` | counter | Blockhashes taken from the feed's block meta. |
| `dad_router_blockhash_dead_total` | counter | Blockhashes dropped as the feed said their slot dead. |
| `dad_router_blockhash_reads_total` | counter | Blockhashes asked of the node: every 2 s while the feed brings no block meta. |
| `dad_router_blockhash_reads_failed_total` | counter | Blockhashes asked of the node that it did not answer. |
| `dad_router_priority_micro_lamports_per_cu` | gauge | Micro-lamports a compute unit a build that delegates its priority fee (`"auto"`) is made with now: the floor, 10,000, before a read and once the last is 300 s old. |
| `dad_router_priority_source{source}` | gauge | 1 for what that price is now: `chain`, `floor` or `ceiling`. |
| `dad_router_priority_read_from{from}` | gauge | 1 for what the chain's price last read was read from: `blocks` (the newest blocks' prices, `getBlockStats`) or `fees` (the recent fees of a few accounts); 0 for both before a read. |
| `dad_router_priority_age_ms` | gauge | Milliseconds since the chain's recent fees were last read; -1: never. Over 300 s the floor is served. |
| `dad_router_priority_reads_total` | counter | The chain's recent fees asked of the node, every 20 s. |
| `dad_router_priority_reads_failed_total` | counter | The chain's recent fees asked of the node that it did not answer. |
| `dad_router_snapshot_saves_total{outcome}` | counter | Snapshots saved, by where the file went: `current`, `suspect` (replaced nothing), `failed`. |
| `dad_router_snapshot_accounts` | gauge | Accounts the last snapshot wrote. |
| `dad_router_snapshot_left_out_records` | gauge | Records the last snapshot left out, at its bound or a full disk. |
| `dad_router_snapshot_load{outcome}` | gauge | 1 for how the snapshot loaded at the start: `whole`, `cut`, `bad`, `missing`, `unreadable`, `not_a_snapshot`, `version`, `foreign`. |
| `dad_router_snapshot_loaded_accounts` | gauge | Accounts the snapshot loaded at the start. |

## The feed

The subscription of the feed of record, where its kind reports one
(`yellowstone`).

| Series | Type | What it is |
|---|---|---|
| `dad_router_feed_sessions_total` | counter | Sessions the feed opened. |
| `dad_router_feed_keys` | gauge | Keys the last subscription named. |
| `dad_router_feed_owner_filters` | gauge | Owner filters the last subscription named. |
| `dad_router_feed_keys_left_out` | gauge | Keys asked for and left out of the subscription, over the provider's limit; readiness warns `keys_left_out`. |
| `dad_router_feed_too_large` | gauge | Accounts over the feed's message limit, never subscribed by key again. |
| `dad_router_feed_unreadable_total` | counter | Frames that did not read: each ended its session. |

## The light profile

Under `profile.kind = light` ([the profiles](profiles.md)). The coins not
chosen that requests brought are the part `profile.coins` of the memory
above: its entries, its bound (256 coins) and the coins it forgot to
make room for another (one let go for its age is not counted there).

| Series | Type | What it is |
|---|---|---|
| `dad_router_profile_keys{state}` | gauge | Accounts asked of the feed by address (`asked`), those the feed said it subscribed (`subscribed`), those of them its provider did not yet say it applied (`unanswered`; readiness warns `subscription_unanswered` after 10 s), and those followed (`followed`: subscribed, applied, read once more). |
| `dad_router_profile_chosen_keys` | gauge | Accounts of the chosen coins asked of the feed. |
| `dad_router_profile_chosen_keys_unfollowed` | gauge | Accounts of the chosen coins the feed did not subscribe; readiness warns `chosen_unfollowed`. |
| `dad_router_profile_pools{state}` | gauge | Pools of the coins asked of the feed (`held`), and those every account of which was followed when the keys were last worked out (`followed`). A quote judges the state it reads, not this count. |
| `dad_router_profile_coins_other` | gauge | Coins not chosen that are asked of the feed; 256 at most. |
| `dad_router_profile_quotes_gated_total` | counter | Quotes from memory refused (`reread_gate`) because every route left goes through a pool the feed does not follow whose state is older than 8 slots. |
| `dad_router_profile_pools_left_out_total` | counter | Pools the search of a quote from memory read and left out, counted once a quote: not followed by the feed and of a state older than 8 slots. A search reads a leg's pools only where the legs after it reach the other end: a pool on no route of the ask is not counted. Such a quote covers the pools the feed follows. |
| `dad_router_profile_quotes_reread_total` | counter | Reads made for a request of the pools of its pair that the feed does not follow: 32 pools a read, `profile.reread_limit` pools a request at most (64 by default, two reads). |
| `dad_router_profile_keys_brought_total` | counter | Accounts read with no request asking because a chosen coin's pool reads them and the store did not hold them. |
| `dad_router_profile_keys_stale_total` | counter | Accounts read not on chain below the slot a pool named them at, or below the end of the last hole in the feed where later: a node behind the feed, no absence; not landed. The profile's own reads read it again; a request's re-read does not, and the next request reads it. |
| `dad_router_profile_keys_repaired_total` | counter | Accounts whose second confirming read, 16 slots after the read that made them followed, found the node holding what the feed had not brought: landed from that read. A provider that loses writes when a subscription changes shows here. |
| `dad_router_profile_quotes_reread_limit_total` | counter | Requests refused (`reread_limit`) because their pair has more pools the feed does not follow, older than 8 slots, than a request reads (`profile.reread_limit`, 64 by default). What a request read is held: one within 8 slots reads the next ones. |

## The crew

The threads that run ahead of an ask (`route.helpers`, none unless
set). Their memory is the part `index.ahead` above: the table of prices
told and the buffers of each helper, about 4.5 MiB at most (512 KiB and
1 MiB a helper, of four at most), counted as the crew is made for the
helpers it has.
An ask is run ahead of while the router's own asks that run, the
helpers' among them, are no more than its cores less its helpers. In
`auto` there must also be enough idle CPU on the host for all helpers
and one more, sampled every 100 ms. When `auto` pauses the crew it
stops opening jobs; the helper threads are still counted.

| Series | Type | What it is |
|---|---|---|
| `dad_router_crew_helpers` | gauge | Threads that run ahead of an ask (`route.helpers`). |
| `dad_router_crew_asks_total` | counter | Jobs run ahead of, not asks: one a search of many pools, one at a time; an ask looked at again whole can be two. |
| `dad_router_crew_prices_total` | counter | Prices the helpers made and told. |
| `dad_router_crew_prices_taken_total` | counter | Prices told that an ask took: the rest were made twice, or for nothing. |
| `dad_router_crew_parks_total` | counter | Times a helper went to sleep. |
| `dad_router_crew_panics_total` | counter | Helpers' runs a panic ended. |

## The pools the router does not hold

The directory of pools and the cold path (`quote_cold`). Their memory is
the parts `cold.notes` (no folder), `cold.recent`, `cold.fences` and
`cold.merge` (on disk), `cold.absent`, `cold.flights` (at its bound it
forgets the oldest whole fetch, counted per mint), `cold.images`,
`cold.asked_flights` (64 places for the reader behind the requests,
which runs one round at a time), `cold.clean` (the coins whose
pools were last found refused for no account not on chain and naming
no account held absent, by their mints' epochs: 4,096 places of 8
bytes, fixed) and `cold.discovered` above.

| Series | Type | What it is |
|---|---|---|
| `dad_router_directory_notes` | gauge | Pools the directory notes (on disk, a pool in the base and the logs counted twice until the next merge). |
| `dad_router_directory_bytes` | gauge | Bytes the directory's notes take: on disk, its base's entries and its logs. |
| `dad_router_directory_bound_bytes` | gauge | Bytes the directory may take (`directory.max_gb` on disk); -1: no bound. |
| `dad_router_directory_evicted_total` | counter | Notes the directory let go to hold its bound. |
| `dad_router_directory_merges_total` | counter | Merges of the logs into the base (on disk only). |
| `dad_router_directory_merges_failed_total` | counter | Merges that failed: readiness warns `directory_unavailable`. |
| `dad_router_directory_failed_total` | counter | Notes and forgets whose record of the directory's log could not be written: readiness warns `directory_unavailable`, and no lookup is whole again until a restart. |
| `dad_router_directory_unread_total` | counter | Records of the directory that did not read: torn at a log's end, or in the base. |
| `dad_router_cold_requests_total{outcome}` | counter | Quotes that wanted a read, by how each was answered: `behind` (a quote with a route in memory, answered at once with nothing awaited, counted once its plan named something to read: what its coins miss is read behind it, and what a pool the search met misses, a coin looked for in full or not), `joined` (the same, a fetch of its coins already under way, another's), `empty` (the plan named nothing to read: memory's answer as it is), `waited` (no route in memory, or a build: for another's flight), `fetched` (for its own read), `failed`, `late` (past `request.cold_ms`), `busy` (every flight taken; for a fetch behind an answer, half of them: nothing fetched, and the next ask of the coin asks again). |
| `dad_router_cold_rounds_total` | counter | Rounds of reads, one call each. |
| `dad_router_cold_keys_total` | counter | Accounts the rounds read. |
| `dad_router_cold_absences_reused_total` | counter | Accounts not read again: their absence was kept. |
| `dad_router_cold_relisted_total` | counter | Mints listed again once the directory was read for them. |
| `dad_router_cold_asked_rounds_total{outcome}` | counter | Rounds of the reader behind the requests, which reads what the index asks (a pool's mint not held, what a pool a coin derives misses, the other pools of a coin whose pool stopped, what a pool its module could not open waits for) and the images a balance made of a token account, with no request, on the background lane, at most 64 accounts a round every 100 ms, after the requests' fetches (ten looks in a row at most): `read`, `failed` (asked again, each key with a backoff counted in takes: it is passed over the next 1, 3, 7, … times it is taken, 63 at most, before it is read again; a take is a look while 64 accounts or fewer wait, else one look in as many as rounds of 64 wait, so up to about 400 s with 4,096 waiting), `busy` (the fetches behind answers hold their half of the flights: asked again), `no_room` (a look that read nothing: the state tier holds 99 % of its bound or more, about to be swept back to 90 %; from 90 % on a look reads only the mints asked for, and what a pool whose account names no mint waits for to be opened). |
| `dad_router_cold_asked_keys_total{what}` | counter | Accounts it read: `asked` (by the index), `image` (an image of a balance, read in full). |
| `dad_router_cold_asked_waiting{what}` | gauge | Accounts waiting for it: `asked`, at most 4,096; `image`, at most 4,096 (`cold.images`). |
| `dad_router_cold_asked_dropped_total{what}` | counter | Accounts let go unread for room, the oldest first. |
| `dad_router_cold_stale_absences_total{by}` | counter | Accounts the node answered not on chain below the slot they were wanted at: the slot of the account of the pool that names them; for what a pool misses, the slot it began to miss it at, or the head the pool was opened at where it was not opened by the feed's write of its account, and none before the boundary that publishes a pool woken for a request; never below the end of the last hole in the feed, as that end is once the read is back (a making in a hole is not fed); for what a request's look asks, and for what the search found a pool misses that no pool's miss bounds (a far array of a pool narrowed), the head the request saw: a node behind the feed, no absence. Not kept; asked again of the reader behind the requests, except what a pool woken for a request misses, which is asked for once the boundary that publishes the pool comes. The writer also drops a `null` read below the end of the last hole as that end is when it applies the read, uncounted here. `request` (a request's read, of an account a held pool names: handed to the reader as an ask, with no backoff of its own; the reader's applies once it reads the account and fails), `reader` (the reader behind the requests: asked again with its backoff, in takes). A real absence is kept once the node answers at that slot or past it. |
| `dad_router_index_forgotten_pools` | gauge | Pools the store forgot whose addresses the index keeps. |
| `dad_router_index_forgotten_pools_bound` | gauge | The most it keeps: 65,536, or fewer where a sixteenth of the state tier holds fewer at 176 bytes an address (744 on a tier of 2 MiB), never under 64. |
| `dad_router_index_coins_left` | gauge | Coins marked left, unlisted until a whole read of the directory lists them again; each request for one reads it. After a note not written or a merge that left notes out, no read is whole and this only grows: the safe side's cost. |
| `dad_router_index_forgotten_pools_evicted_total` | counter | Such addresses let go past the bound, their mints marked left. |
| `dad_router_index_rates_work_total{what}` | counter | What the writer worked out again for the busy mints' rates (`route.between_busy`; all 0 off): `pools` (a pool of a busy mint read again, its spots, depths and ladders), `rates` (a neighbour's rate joined again from each of its pools), `middles` (the middles of two busy mints), `ladders` and `spots` (a state's ladders, and what it pays at most each way, worked out the first time the rates or a search read them). Each grows with the slots, not the feed's boundaries: a pool written at many boundaries of a slot is read once. |
| `dad_router_cold_unseen_total` | counter | Mints of a quote with no pool in the index, once the quote had no route: each is discovered, or found empty lately. |
| `dad_router_cold_discoveries_total{verdict}` | counter | Discoveries of a coin never seen, by how each ended: `found`, `empty` (remembered ten minutes, or one where a hole in the feed was repaired since), `failed` (a source failed and none found anything; remembered by no one). |
| `dad_router_cold_discovery_asks_total{answer}` | counter | Requests for a mint `discovering` (another request discovers it), `remembered` (found empty lately: no route), or `full` (every place running; a refusal of `cold.discovered` in the ledger). |
| `dad_router_cold_discovery_calls_total{call,answered}` | counter | Lookups (`lookup`) and scans (`scan`) a discovery asked, by whether each answered in time (`yes`, `no`). |
| `dad_router_cold_discovered_mints` | gauge | Mints being discovered, and found empty and remembered. |
| `dad_router_cold_discovered_evicted_total` | counter | Mints found empty let go before their ten minutes, for room. |
| `dad_router_cold_discovered_pools_total` | counter | Pools a discovery found and noted. |
| `dad_router_cold_scans_cut_total` | counter | Accounts a scan named past the 1,024 one is read for (a scan is waited for 60 s; the repository's JSON-RPC reader ends one at 30 s). |
| `dad_router_cold_unseen_absent_total` | counter | Mints of a quote with no route not discovered: known not on chain. |
| `dad_router_cold_scans_full_total` | counter | Discoveries that would scan with 256 already waiting for their scans: ended as failed, nothing remembered. |
| `dad_router_cold_answers_cut_total` | counter | Pools a lookup or a source of the build named past the 1,024 one answer is kept for. |
| `dad_router_cold_census_scans_total{answered}` | counter | Scans of a venue's pools a minute past the start, for the venues whose modules ask for a census, by whether each answered in time and read whole (`yes`, `no`). |
| `dad_router_cold_census_cut_total` | counter | Accounts a census scan named past the 8,192 one is read for. |
| `dad_router_cold_census_pools_total` | counter | Pools a census found, noted and handed to the writer. |
| `dad_router_cold_nothing_to_try_total` | counter | Mints never seen for which this build and its provider have nothing to ask (no lookup, no source of the build, no scan). |

## The calls

| Series | Type | What it is |
|---|---|---|
| `dad_router_quotes_answered_total` | counter | Quotes the router answered, served or refused by the search, each with its record kept in the build's journal. |
| `dad_router_quotes_log_behind_total` | counter | Quotes answered 503 `log_behind`: a journal did not take the record, and the quote was not served. |
| `dad_router_quotes_refused_unrecorded_total` | counter | Records of refused quotes dropped: the journal kept its room for served quotes. The refusals were answered. |
| `dad_router_requests_not_ready_total` | counter | Quotes and builds answered 503 `not_ready`. |
| `dad_router_stream_watches` | gauge | Live quotes watching the accounts their routes read. |
| `dad_router_stream_rings_total` | counter | Live quotes rung by a write of an account their routes read. |
| `dad_router_stream_refused_total` | counter | Live quotes refused past `stream.max`. |

## The self-check

What the chain trades against what the router can route, and the model
against real fills. Its memory is the parts `selfcheck.queue`,
`selfcheck.fills` and `selfcheck.ledger` above, and the index's
`index.before` and `index.before.waits` (fixed, 3 MiB: the publishes
waiting for their transaction's place in the slot, the writes refused
as older and the transactions told as taking a kept pool writable
whose publish was not kept yet, 4,096 of each at most, counted at what
their tables' room takes).

| Series | Type | What it is |
|---|---|---|
| `dad_router_selfcheck_trades_total{venue,outcome}` | counter | The trades of a venue in the sample (one transaction in `selfcheck.sample`, by its signature), each by its outcome, whatever answered it: a share taken on it is the chain's. `routable`; `not_held` (an account its quote reads is not held, the pool's own published state saying so for 150 slots or more since a trade first met it missing); `fetching` (the same, first met less than 150 slots before: the index asks for what a published pool misses, and a request waits for the read; no alarm counts it); `forgotten` (the pool is not held and the directory notes it under a mint of the trade that is no hub: the router let it go, or a discovery or the check noted it; a request reads it again, and no alarm counts it); `stopped` (the pool's own account says it does not trade, a curve complete, a pool migrated or disabled, and its quote is refused as inactive: nobody trades it now, and a trade of its last slots is looked at once it stopped; no alarm counts it); `emptied` (the pool is refused for want of depth, and the trade's own transaction left all the vaults its account names with nothing, and none was filled since: liquidity put in, traded on and taken out again at once; no alarm counts it); `missing` (the pool opens and no request for its coin finds it); `refused:<label>`; `unknown_pool` (no account of the swap is a pool its venue opens, nor a pool of another venue: a route of the venue's program through another venue's pool is that venue's trade, and is not counted here). |
| `dad_router_selfcheck_published_total{venue,outcome}` | counter | Every trade of a venue on a pool the router publishes, sampled or not, by what the pool's status says: `routable` (a pool behind the reread gate counts so: `reread_stalled` is red past 300 s), `not_held`, `refused:inactive`. Not a share: trades whose pool is not published are looked at in the sample only. |
| `dad_router_selfcheck_unroutable_share_bps{venue}` | gauge | Of a venue's last 1,000 trades in the sample (the forgotten, the fetching, the stopped and the emptied apart), the share the router cannot route, in basis points. |
| `dad_router_selfcheck_alarm{venue,alarm}` | gauge | 1 while an alarm is on for a venue: `unroutable` (more than ten of those 1,000), `blind` (its pools written by a transaction 1,024 slots past its last trade seen and no trade of it seen in the 64 slots of the head since, or of its last thousand trades on pools whose state before is kept, 64 at least, fewer than 64 judged against their fills, at a share that would leave fewer than 64 of a thousand, a fill not judged for what the chain did (`other_writer`, `no_fill`, `twice`, `unconfirmed`, `not_kept`, `other_call`, `unquoted_call`, `unquoted_route`, `short`, `unsaid`) not counted; either while the feed streams transactions: readiness' `selfcheck_blind`). |
| `dad_router_selfcheck_offered_total` | counter | Trades offered to the queue. |
| `dad_router_selfcheck_dropped_total` | counter | Trades the queue had no room for: past one in a hundred lately, readiness warns `selfcheck_dropping`. |
| `dad_router_selfcheck_unlooked_total` | counter | Trades with no outcome: out of the sample with no pool published, a read that failed, no clock held. |
| `dad_router_selfcheck_reads_total` | counter | Reads of the node the self-check made, one call each. |
| `dad_router_selfcheck_reads_failed_total` | counter | Those that failed: no answer, and the trade not looked at. |
| `dad_router_selfcheck_noted_total` | counter | Pools the chain traded that the self-check found by reading and noted (one a mint of the trade derives is handed to the writer, not noted). |
| `dad_router_selfcheck_named_total` | counter | Pools the router did not hold that the self-check noted as a trade names them, with no read: those of a venue whose swaps do not write the pool's account, from every trade, sampled or not. |
| `dad_router_selfcheck_fills_total{venue,outcome}` | counter | Trades of a venue on pools whose state before is kept (one pool in `selfcheck.sample`, by its address), and builds joined, by what the check made of them: `exact` (the module quoted the fill to the atom on the state its transaction found), `within` (not to the atom, within the bars and the floor of four base units), `breach` (past the model's bar); for a build joined, `wire` and `drift` where its leg passed those bars; else why it was not judged: `no_fill`, `twice` (the pool traded twice in the transaction), `not_kept` (no state before kept at that boundary: a pool not kept, not published there, as a launch curve the index opens only once a request names its coin, or let go), `unfollowed` (light profile: the feed did not follow an account the state before reads, as of a pool of a coin not chosen, so a write of it may never have come), `late` (the feed told the transaction when the head was already two slots past it, as where its transactions stop for a while and its accounts do not: another trade of the slot, told later still, may have moved the pool before it), `no_cause`, `other_writer` (another transaction published the pool in the slot, and the trade's own balances before do not stand for what the slot moved: more than the pool's two vaults, as its module names them, or a vault whose balance is not its account's, or of Token-2022 withholding a transfer fee; and the order within the slot is not proven by the transactions' places in it: a publish of the slot whose transaction was not told, places that do not rise in the order the publishes came, a publish of the slot let go, or balances before that are not the state before's vaults; or, on every path, a write of an account the state holds refused in the slot as older than one held (a vault the balances shown prove aside), a transaction told as handing the pool's own account, writable, to the program that owns it, not failed, from the slot the state before was published at (the slot the slot's chain of publishes started on) to the fill's, whose publish of it in its slot was not kept, or a hole in the feed ending past that slot, as the fill's boundary knew it or as the index knows it at the look; or a publish of an earlier slot kept after the fill's first, a write of a transaction before the fill's come after the fill's transaction was told), `live_written` (an account the state reads live, a config, whose bytes moved in the fill's slot, before the trade or after it, or since, or not held at the look: forgotten and read again, it keeps no slot of what was written; a mint of the pool's pair, or one its module says many pools share, as a vault every pool of a mint reads, judged as it was before the trade's boundary: moved in the fill's slot by another transaction, or not held at the look, or forgotten and read again since), `unproven`, `first` (the state before not proven), `no_clock` (the trade's slot has no clock found, and the one held at its boundary is of a later slot, as where the feed tells trades late after a session lost), `refused:<label>` (the module answered no number on the state before, by its refusal), `panicked` (a call of the module panicked on what the chain wrote, its decoder, its reading of the pool's account, its derivation of a pool or opening of one, its pair, its quote: caught, the venue's verdict not moved, the check running on; each such panic also writes its line on standard error, through the process's panic hook, which the router does not replace), `mode` (an output pinned that the module does not price), `read_outside` (the quote read an account the state before does not hold), `not_the_pool`, `unquoted_call` (a swap the module's quote does not price, as a hop of another program's route, or one that pays a cut of its own on top of the venue's fees, as a sharer's rate a front end sets on a launch curve, or one that names a partner whose rates it is charged at, or one that sent a share of the venue's fee to another account than the one it pays, as a referrer's, or one paid out of the account of the venue's fees, which is charged none), `unquoted_route` (a swap a program the module names calls on a rule of its own), `unconfirmed` (the fill's slot, or the slot that published its state before (where an earlier trade of the slot published it, the slot the slot's chain of publishes started on), not said confirmed by the feed of record, said dead, or passed by a higher slot said confirmed), `other_call` (a fill read from the balances where the pool's program was called on the pool again in the transaction, liquidity added or taken or fees claimed, or where a call outside the swap's own, neither one it ran under nor one it made, names a token account of the pool, as a transfer straight into a vault: the net is not the swap's alone; and a decoded swap after a call of the pool's program on the pool earlier in its transaction, neither the swap nor one it ran under, as liquidity taken out before a sale: the state the transaction found is not the one the swap found; and any swap after an account the pool reads was handed, writable, to the program that owns it earlier in the transaction, as a price the trader posts first), `short` (the fill moved less on the side its swap pins than the amount the swap names, where the module says where the amount is: the program stopped short of it at the swap's price limit, or paid part of it back to the trader, as a host's share of the fee sent to the trader's own account; or the swap may have ended before the amount it names on an input that does not show it, as a curve's last buy or one that names a price limit, and what it paid is off the quote by no more than the input's last atom buys), `caller` (the pool's program prices the transaction that calls it, and the fill's transaction is not known as the program read it: its signers not said by the feed, or a trade a provider decoded; the fill of a transaction known is quoted as that transaction calls the pool, on the sysvar of its top-level instructions), `unsaid` (the swap paid a Token-2022 account the transaction closed and had not opened, where what came in is not what went out: the feed says the balances a transaction left, so not what that account held before it, nor how much of what reached it the mint withheld). The module is quoted on the clock of the fill's slot, where the index found it at a boundary since the fill, else on the clock held at the fill's boundary. Where the instruction pins a side (a call of the venue's program its module names, or a leg of the router's own exact-in route), that side alone is judged; elsewhere, the side the fill matches best. A side said in a byte past the call's first ones is read where the module says where the byte is (a swap's mode, or its input flag); a value of neither side (a partial fill), or a swap whose byte the module does not say, is judged on the side the fill matches. |
| `dad_router_selfcheck_fill_sources_total{venue,source}` | counter | Fills judged on the model, by where the fill was read: `decoder` (the module's), `provider` (a trade a provider decoded), `balances` (the payer's of a one-instruction swap between two tokens), `transfers` (what the swap's own call moved: a leg of a route, a side minted or burnt). |
| `dad_router_selfcheck_exact_share_bps{venue}` | gauge | Of a venue's fills judged on the model, the share quoted to the atom, in basis points. |
| `dad_router_selfcheck_fill_bps{venue}` | histogram | Of a venue's fills judged on the model and past the floor of four base units, the difference in basis points (bounds 0 to 10,000). |
| `dad_router_oracle_verdict{venue,verdict}` | gauge | 1 at what a venue's fills say of its quotes: `nodata`, `green`, `probation`, `red`; 0 at the others. |
| `dad_router_oracle_fills_total{venue}` | counter | Fills of a venue judged on one axis at least: the model, a build's input, its drift. |
| `dad_router_oracle_red_venues` | gauge | Venues whose fills say red now. |
| `dad_router_oracle_breaches_total` | counter | Bars passed by a fill, every axis and venue: a drift's included, which turns no venue red. |
| `dad_router_selfcheck_fills_offered_total` | counter | Transactions handed to the check for their fills. |
| `dad_router_selfcheck_fills_dropped_total` | counter | Those its queue had no room for. |
| `dad_router_selfcheck_befores_kept_total` | counter | Publishes of pools whose state before the index keeps. |
| `dad_router_selfcheck_befores_evicted_total` | counter | States before let go, past `index.before`'s bound or 150 slots. |
| `dad_router_selfcheck_befores_tracked` | gauge | Pools whose last publish the writer remembers, to tell the next one's state before: one entry of about 32 bytes each, as many as the pools kept the index holds. |
| `dad_router_ledger_authored_total` | counter | Builds the router answered, kept 450 slots by the hash of their instructions that are not the chain's own. |
| `dad_router_ledger_landed_total` | counter | Transactions of the `swap` program that landed, whoever's. |
| `dad_router_ledger_joined_total` | counter | Transactions that joined a build the router answered. |
| `dad_router_ledger_evicted_total` | counter | Builds let go unjoined, for room or age. |
| `dad_router_ledger_queued` | gauge | Entries of the queue the oldest builds are let go in: one a build answered within its 450 slots. |
| `dad_router_selfcheck_opened_total` | counter | Pools whose state before is kept, that a coin of their trade derives and no request had opened, looked at as a request would (what the look asks read from the node in one call), so that the index opens them and their next trades are judged. |
| `dad_router_selfcheck_rent_declines_total` | counter | Builds refused for the rent: the router holds no rate of it. |

## The request surface

What the service counts of the requests it answers. A series a client
reads by its exact line keeps it: `dad_router_quotes_total` with no label,
`dad_router_declines_total` with `reason` alone.

| Series | Type | What it is |
|---|---|---|
| `dad_router_quotes_total` | counter | Quote requests: every `/quote` read as a request, whatever its answer (a 400 of a field, 503 not ready included), and every quote of a stream; not a build's quote of its pair. |
| `dad_router_declines_total{reason}` | counter | Quotes declined, by the `reason` the answer says (`stale`, `no_route`, `no_depth`, `cold_unresolved`, ...): one value a reason word of a declined answer. |
| `dad_router_build_declines_total{reason}` | counter | Builds declined, by the same words. |
| `dad_router_builds_total` | counter | Builds answered with a transaction. |
| `dad_router_requests_in_flight` | gauge | Requests of the request surface being answered. |
| `dad_router_requests_overloaded_total` | counter | Requests answered 503 `overloaded`: `request.in_flight` were being answered. |
| `dad_router_connections_refused_total` | counter | Connections closed at once, unread, by `port` (`api`, `events`, `metrics`): `listen.max_connections` were open on it. |
| `dad_router_requests_deadline_total{path}` | counter | Quotes (`quote`) and builds (`build`) answered 503 `request_deadline`: not answered within `request.quote_ms` or `request.build_ms`. |
| `dad_router_quote_latency_us` | histogram | The time of a `/quote` request, every answer, in microseconds (bounds 50 to 1,000,000). |
| `dad_router_build_latency_us` | histogram | The time of a `/swap-instructions` or `/swap` request, every answer, in microseconds. |

## The router's own proof of a build

Of the venues whose program runs a build no list names
(`verify.own_proof`, [upgrades](upgrade.md)).

| Metric | Type | What it says |
|---|---|---|
| `dad_router_verify_own_proof_pools{venue}` | gauge | The pools that showed they trade on the venue's new build: those served, once its prices are shown too. |
| `dad_router_verify_builds_refused` | gauge | The venues held out for a build this router's own proof refused. |
