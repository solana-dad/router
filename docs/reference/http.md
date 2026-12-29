# HTTP reference

Generated from `crates/api/openapi.yaml` by `crates/api/tests/openapi.rs`; written again with `DAD_WRITE_REFERENCE=1 cargo test -p dad-api --test openapi`. Do not edit it by hand.

The router's HTTP interface: quotes, swap instructions, the caller's own instructions in an unsigned transaction, the venues, readiness and metrics. Two ports: the request port (listen.api, 127.0.0.1:4700 by default) and the metrics port (listen.metrics, 127.0.0.1:9104). Nothing is signed and nothing is sent. Amounts are strings of atoms; a request reads a number as a number or as text, a list as an array or as comma text, a switch as true, false, 1, 0, yes or no; a field it does not know is ignored. Every error is English, with a stable code.

## Paths

| Method | Path | Port | What it is |
|---|---|---|---|
| `GET` | [`/health`](#get-health) | api | The process serves. |
| `GET` | [`/metrics`](#get-metrics) | metrics | Every series, in the text a Prometheus scrape reads (see docs/metrics.md). |
| `GET` | [`/quote`](#get-quote) | api | A quote, asked in the query. |
| `POST` | [`/quote`](#post-quote) | api | A quote, asked in a JSON body. |
| `GET` | [`/quote/stream`](#get-quotestream) | api | Quotes pushed as they change. |
| `GET` | [`/ready`](#get-ready) | api, metrics | Whether the router answers quotes and builds. |
| `POST` | [`/swap`](#post-swap) | api | The same as /swap-instructions. |
| `POST` | [`/swap-instructions`](#post-swap-instructions) | api | The instructions of a swap, unsigned. |
| `POST` | [`/tx/v1`](#post-txv1) | api | The caller's own instructions in one unsigned version 1 transaction. |
| `GET` | [`/venues`](#get-venues) | api | Every venue the router has, and what it knows of each now. |

### GET /health

The process serves.

| Status | What it is | Body |
|---|---|---|
| 200 | The text ok. | `text/plain` string |
| 400 | The request does not read: error bad_request (or quote_mismatch, invalid_route_ticket, route_ticket_mismatch, bad_recipient, bad_address, no_instructions, bad_data, missing_budget, invalid_message), reason a sentence. | `application/json` [ErrorBody](#errorbody) |
| 405 | The path does not take the method: no body, and Allow says the methods it takes (GET,HEAD,POST). |  |
| 413 | A body past 256 KiB. | `text/plain` string |
| 431 | A head past 16 KiB, its connection closed. |  |

### GET /metrics

Every series, in the text a Prometheus scrape reads (see docs/metrics.md).

| Status | What it is | Body |
|---|---|---|
| 200 | The series. | `text/plain` string |
| 400 | The request does not read: error bad_request (or quote_mismatch, invalid_route_ticket, route_ticket_mismatch, bad_recipient, bad_address, no_instructions, bad_data, missing_budget, invalid_message), reason a sentence. | `application/json` [ErrorBody](#errorbody) |
| 405 | The path does not take the method: no body, and Allow says the methods it takes (GET,HEAD,POST). |  |
| 413 | A body past 256 KiB. | `text/plain` string |
| 431 | A head past 16 KiB, its connection closed. |  |
| 500 | What should not happen: error internal. | `application/json` [ErrorBody](#errorbody) |

### GET /quote

A quote, asked in the query.

The best route the router holds for the pair at the amount, priced on the pools' latest states and held to the trade's limits. The query's fields are those of QuoteRequest; a list is repeated, or comma text. Every answer carries Server-Timing: each stage that ran (read, quote, build, write) with its milliseconds, then total.

| Parameter | In | Required | Type | What it is |
|---|---|---|---|---|
| `inputMint` | query | yes | string |  |
| `outputMint` | query | yes | string | The input mint again asks for a cycle. |
| `amount` | query | yes | string | Atoms of the input (ExactIn) or of the output (ExactOut). |
| `swapMode` | query | no | string | ExactIn (where it is not named), exactIn, ExactOut or exactOut. |
| `slippageBps` | query | no | integer | 50 where it is not named; over 10000 a 400. |
| `minProfit` | query | no | string | Minimum profit in atoms of an ExactIn cycle; the threshold is then at least inAmount plus it, and 0 asks for a cycle that cannot lose. Without it the threshold is the slippage's alone. |
| `maxAmount` | query | no | string | The top of an ExactIn cycle's size range, from amount: the router answers the input in the range that pays most (inAmount), found by a golden section of quotes, profit being concave in size. Below amount, or on anything but an ExactIn cycle, a 400. |
| `middleMints` | query | no | string | A cycle's stream: the middle mints (at most 8) whose pools with the mint, and among them, ring the subscription; a list, or comma text. On anything but a cycle a 400. |
| `maxHops` | query | no | integer | The most steps a route may take, 1 to 4; it only tightens. |
| `onlyDirectRoutes` | query | no | boolean |  |
| `includeDex` | query | no | string | Venues a route may cross, by label or alias, without case or punctuation (alias dexes); an unknown name is a 400, as is a list of more than 256 names. |
| `excludeDex` | query | no | string | Venues a route may not cross (alias excludeDexes); 256 names at most. |
| `platformFeeBps` | query | no | integer | The integrator's fee, priced into the amounts. |
| `feeOnInput` | query | no | boolean |  |
| `asLegacyTransaction` | query | no | boolean | true is a 400. |
| `allowSplit` | query | no | boolean | Whether the amount may be served over several routes, at most four, where that pays at least a basis point more than one: yes unless false. A split takes an integrator's fee route by route: on the input, each route's deposit is the least that leaves its first step what it takes, so inAmount can be a few atoms under the amount asked. |
| `reserveKeys` | query | no | integer | Keys of the transaction kept for the caller's own accounts. |
| `forJitoBundle` | query | no | boolean | The route is sent in a bundle with a tip; venues not safe in one are left out. |
| `maxFeeBps` | query | no | integer | The most the venues of the trade may keep of it, in bps: 1000 (a tenth) unless set. |
| `maxImpactBps` | query | no | integer | The most the trade may lose against a reference outside its route, in bps: 1000 (a tenth) unless set. Over it, 422 impact_over_limit with the measure. |
| `acceptUnknownImpact` | query | no | boolean |  |
| `next` | query | no | string | The amounts of the swaps of the same pair that follow this one in a bundle, in their order, exact in, at most 31: each is quoted on the pools as the swaps before it leave them, in next of the answer. One route serves them all (no split); a route through a pool whose module does not say the pool a swap leaves is unsupported. Not with userPublicKey. Repeated, or with commas. |
| `userPublicKey` | query | no | string | The wallet (alias wallet): the quote is answered with its build in build, and the fields of BuildRequest are read as a build of the pair reads them. |

| Status | What it is | Body |
|---|---|---|
| 200 | A route. | `application/json` [QuoteResponse](#quoteresponse) |
| 400 | The request does not read: error bad_request (or quote_mismatch, invalid_route_ticket, route_ticket_mismatch, bad_recipient, bad_address, no_instructions, bad_data, missing_budget, invalid_message), reason a sentence. | `application/json` [ErrorBody](#errorbody) |
| 404 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 405 | The path does not take the method: no body, and Allow says the methods it takes (GET,HEAD,POST). |  |
| 409 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 413 | A body past 256 KiB. | `text/plain` string |
| 422 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 431 | A head past 16 KiB, its connection closed. |  |
| 500 | What should not happen: error internal. | `application/json` [ErrorBody](#errorbody) |
| 503 | The router is not ready, or cannot answer now: error not_ready, one sentence and one code a red (overloaded, request_deadline, log_behind among them); or stream_capacity, rpc. | `application/json` [NotReadyBody](#notreadybody) or [ErrorBody](#errorbody) |

### POST /quote

A quote, asked in a JSON body.

The same quote as GET, its fields in a body. With userPublicKey (alias wallet) it is a quote and its build in one call: the body is read as QuoteRequest and as a BuildRequest of the pair (quoteResponse and routeTicket are not read; platformFeeBps is feeBps where none is named, and needs feeAccount), the pair is quoted and built once, and the answer is the quote with what /swap-instructions answers for it in build, built on the state the quote was priced on.

Body: `application/json`, [QuoteRequest](#quoterequest).

| Status | What it is | Body |
|---|---|---|
| 200 | A route. | `application/json` [QuoteResponse](#quoteresponse) |
| 400 | The request does not read: error bad_request (or quote_mismatch, invalid_route_ticket, route_ticket_mismatch, bad_recipient, bad_address, no_instructions, bad_data, missing_budget, invalid_message), reason a sentence. | `application/json` [ErrorBody](#errorbody) |
| 404 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 405 | The path does not take the method: no body, and Allow says the methods it takes (GET,HEAD,POST). |  |
| 409 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 413 | A body past 256 KiB. | `text/plain` string |
| 422 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 431 | A head past 16 KiB, its connection closed. |  |
| 500 | What should not happen: error internal. | `application/json` [ErrorBody](#errorbody) |
| 503 | The router is not ready, or cannot answer now: error not_ready, one sentence and one code a red (overloaded, request_deadline, log_behind among them); or stream_capacity, rpc. | `application/json` [NotReadyBody](#notreadybody) or [ErrorBody](#errorbody) |

### GET /quote/stream

Quotes pushed as they change.

Over a WebSocket (several subscriptions, messages of StreamMessage) or as server-sent events (one subscription, from the query, read as GET /quote reads it, with minIntervalMs). A subscription is quoted at once, then again when a pool of its route is written, at least every second, never sooner than its step (150 ms at the least, 5 s at the most); a quote is pushed when what a client sees of it changed, and at least every 5 s. A cycle (the input mint again) is also rung by a write of a pool around its mint (at most 256, on the venues it asks for: with middleMints, the pools between the mint and each and among them; without, those the mint's own list holds, none for a hub such as SOL or a busy mint), with a route or none, so a write that makes it pay pushes it. A subscription with userPublicKey (alias wallet) is answered as /quote with its wallet: each quote with its build in build, ready to sign. At most 16 subscriptions a connection and 1,024 in all.

| Parameter | In | Required | Type | What it is |
|---|---|---|---|---|
| `minIntervalMs` | query | no | integer | The least time between two quotes of the SSE subscription. |

| Status | What it is | Body |
|---|---|---|
| 101 | A WebSocket: the client sends StreamAsk messages, the router StreamMessage ones. |  |
| 200 | Server-sent events, each named by its frame's op, the frame as its data. | `text/event-stream` [StreamMessage](#streammessage) |
| 400 | The request does not read: error bad_request (or quote_mismatch, invalid_route_ticket, route_ticket_mismatch, bad_recipient, bad_address, no_instructions, bad_data, missing_budget, invalid_message), reason a sentence. | `application/json` [ErrorBody](#errorbody) |
| 405 | The path does not take the method: no body, and Allow says the methods it takes (GET,HEAD,POST). |  |
| 413 | A body past 256 KiB. | `text/plain` string |
| 426 | A WebSocket of another version than 13: Sec-WebSocket-Version says 13. |  |
| 431 | A head past 16 KiB, its connection closed. |  |
| 503 | The router is not ready, or cannot answer now: error not_ready, one sentence and one code a red (overloaded, request_deadline, log_behind among them); or stream_capacity, rpc. | `application/json` [NotReadyBody](#notreadybody) or [ErrorBody](#errorbody) |

### GET /ready

Whether the router answers quotes and builds.

200 when nothing is red, 503 when anything is: then every quote and build is answered 503 with the reds. On both ports.

| Status | What it is | Body |
|---|---|---|
| 200 | Ready. | `application/json` [ReadyBody](#readybody) |
| 400 | The request does not read: error bad_request (or quote_mismatch, invalid_route_ticket, route_ticket_mismatch, bad_recipient, bad_address, no_instructions, bad_data, missing_budget, invalid_message), reason a sentence. | `application/json` [ErrorBody](#errorbody) |
| 405 | The path does not take the method: no body, and Allow says the methods it takes (GET,HEAD,POST). |  |
| 413 | A body past 256 KiB. | `text/plain` string |
| 431 | A head past 16 KiB, its connection closed. |  |
| 503 | Not ready, and why. | `application/json` [ReadyBody](#readybody) |

### POST /swap

The same as /swap-instructions.

Body: `application/json`, [BuildRequest](#buildrequest).

| Status | What it is | Body |
|---|---|---|
| 200 | The instructions. | `application/json` [BuildResponse](#buildresponse) |
| 400 | The request does not read: error bad_request (or quote_mismatch, invalid_route_ticket, route_ticket_mismatch, bad_recipient, bad_address, no_instructions, bad_data, missing_budget, invalid_message), reason a sentence. | `application/json` [ErrorBody](#errorbody) |
| 404 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 405 | The path does not take the method: no body, and Allow says the methods it takes (GET,HEAD,POST). |  |
| 409 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 413 | A body past 256 KiB. | `text/plain` string |
| 422 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 431 | A head past 16 KiB, its connection closed. |  |
| 500 | What should not happen: error internal. | `application/json` [ErrorBody](#errorbody) |
| 503 | The router is not ready, or cannot answer now: error not_ready, one sentence and one code a red (overloaded, request_deadline, log_behind among them); or stream_capacity, rpc. | `application/json` [NotReadyBody](#notreadybody) or [ErrorBody](#errorbody) |

### POST /swap-instructions

The instructions of a swap, unsigned.

Builds a quote sent back (quoteResponse), a route ticket (routeTicket), or else the pair quoted now with the request's fields, for the wallet userPublicKey. A route flagged by the quote is built only where acknowledge names every flag. Nothing is signed or sent. Every answer carries Server-Timing: each stage that ran (read, quote where the pair is quoted, build, write) with its milliseconds, then total.

Body: `application/json`, [BuildRequest](#buildrequest).

| Status | What it is | Body |
|---|---|---|
| 200 | The instructions, in the buckets clients assemble them from. | `application/json` [BuildResponse](#buildresponse) |
| 400 | The request does not read: error bad_request (or quote_mismatch, invalid_route_ticket, route_ticket_mismatch, bad_recipient, bad_address, no_instructions, bad_data, missing_budget, invalid_message), reason a sentence. | `application/json` [ErrorBody](#errorbody) |
| 404 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 405 | The path does not take the method: no body, and Allow says the methods it takes (GET,HEAD,POST). |  |
| 409 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 413 | A body past 256 KiB. | `text/plain` string |
| 422 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 431 | A head past 16 KiB, its connection closed. |  |
| 500 | What should not happen: error internal. | `application/json` [ErrorBody](#errorbody) |
| 503 | The router is not ready, or cannot answer now: error not_ready, one sentence and one code a red (overloaded, request_deadline, log_behind among them); or stream_capacity, rpc. | `application/json` [NotReadyBody](#notreadybody) or [ErrorBody](#errorbody) |

### POST /tx/v1

The caller's own instructions in one unsigned version 1 transaction.

Nothing is looked into, reordered, added or cut, and no state of the router is read: answered whether or not it is ready. Both limits are required; past 64 instructions, 64 keys or 4,096 bytes it is refused.

Body: `application/json`, [TxV1Request](#txv1request).

| Status | What it is | Body |
|---|---|---|
| 200 | The transaction. | `application/json` [TxV1Response](#txv1response) |
| 400 | The request does not read: error bad_request (or quote_mismatch, invalid_route_ticket, route_ticket_mismatch, bad_recipient, bad_address, no_instructions, bad_data, missing_budget, invalid_message), reason a sentence. | `application/json` [ErrorBody](#errorbody) |
| 405 | The path does not take the method: no body, and Allow says the methods it takes (GET,HEAD,POST). |  |
| 413 | No route, or no build: error declined (or the word itself), reason the word clients branch on, code the cause. | `application/json` [ErrorBody](#errorbody) or [LowLiquidityBody](#lowliquiditybody) |
| 431 | A head past 16 KiB, its connection closed. |  |
| 503 | The router is not ready, or cannot answer now: error not_ready, one sentence and one code a red (overloaded, request_deadline, log_behind among them); or stream_capacity, rpc. | `application/json` [NotReadyBody](#notreadybody) or [ErrorBody](#errorbody) |

### GET /venues

Every venue the router has, and what it knows of each now.

One row a venue, in the order of their identifiers; always answered, before the router has started too, as a router not ready has always answered: what each module states (buildable and servable, wireSafe where it states a row of the swap program's config), no pool and no verdict yet.

| Status | What it is | Body |
|---|---|---|
| 200 | The venues. | `application/json` [VenuesBody](#venuesbody) |
| 400 | The request does not read: error bad_request (or quote_mismatch, invalid_route_ticket, route_ticket_mismatch, bad_recipient, bad_address, no_instructions, bad_data, missing_budget, invalid_message), reason a sentence. | `application/json` [ErrorBody](#errorbody) |
| 405 | The path does not take the method: no body, and Allow says the methods it takes (GET,HEAD,POST). |  |
| 413 | A body past 256 KiB. | `text/plain` string |
| 431 | A head past 16 KiB, its connection closed. |  |

## Schemas

### AccountMeta

| Field | Type | Required | What it is |
|---|---|---|---|
| `isSigner` | boolean | no |  |
| `isWritable` | boolean | no |  |
| `pubkey` | string | no |  |

### BuildRequest

| Field | Type | Required | What it is |
|---|---|---|---|
| `acceptUnknownImpact` | boolean | no |  |
| `acknowledge` | list of string | no | The flags the client accepts. |
| `allowSplit` | boolean | no | Whether the pair's quote may be served over several routes, at most four: yes unless false. |
| `amount` | string | no |  |
| `asLegacyTransaction` | boolean | no |  |
| `computeUnitPriceMicroLamports` | integer | no |  |
| `destinationTokenAccount` | string | no | The wallet the output goes to (alias recipient), paid into its associated token account; the trader where it is not named. A token account or a mint here is 400 bad_recipient: the output would land in an associated account it owns, out of the wallet's reach. |
| `dexes` | list of string | no |  |
| `excludeDex` | list of string | no |  |
| `excludeDexes` | list of string | no |  |
| `feeAccount` | string | no | The integrator's wallet (alias feeWallet): a token fee goes to its associated token account of the fee's mint, a SOL fee to the wallet. Where the build reads the wallet, a token account here is declined platform_fee. |
| `feeBps` | integer | no |  |
| `feeOnInput` | boolean | no |  |
| `feeWallet` | string | no |  |
| `forJitoBundle` | boolean | no |  |
| `includeDex` | list of string | no |  |
| `inputMint` | string | no |  |
| `maxAmount` | string | no | A pair's size range, from amount, for an ExactIn cycle only, as /quote reads it; beside quoteResponse or routeTicket a 400. |
| `maxFeeBps` | integer | no |  |
| `maxHops` | integer | no |  |
| `maxImpactBps` | integer | no |  |
| `minProfit` | string | no | A pair's minimum profit, as atoms in a number or text, for an ExactIn cycle only, as /quote reads it; beside quoteResponse or routeTicket a 400 (they carry their own). |
| `onlyDirectRoutes` | boolean | no |  |
| `outputMint` | string | no |  |
| `prioritizationFeeLamports` | any | no | Lamports, auto, {priorityLevelWithMaxLamports: {maxLamports}}, {jitoTipLamports} or {jitoTipLamportsWithPayer: {lamports}}. |
| `quoteResponse` | [QuoteResponse](#quoteresponse) | no |  |
| `recipient` | string | no |  |
| `reserveKeys` | integer | no |  |
| `routeTicket` | string | no |  |
| `serialize` | boolean | no | Answer the unsigned transaction too. |
| `slippageBps` | integer | no |  |
| `swapMode` | string | no |  |
| `tipLamports` | integer | no |  |
| `tipWallet` | string | no |  |
| `transactionsFeeLamports` | integer | no |  |
| `txVersion` | integer | no | 1, or nothing; 0 is not served. |
| `unwrapSol` | boolean | no |  |
| `userAccounts` | object | no | What the client knows of its own accounts, by address: then nothing is read for the wallet, but an account a venue of the route must know to say whether it serves it. |
| `userPublicKey` | string | yes | The wallet that trades and pays (alias wallet). |
| `wallet` | string | no |  |
| `wrapAndUnwrapSol` | boolean | no | On where it is not named (alias unwrapSol). |

### BuildResponse

| Field | Type | Required | What it is |
|---|---|---|---|
| `addressLookupTableAddresses` | list of string | no |  |
| `buildId` | string | no |  |
| `cleanupInstruction` | [Instruction](#instruction) | no |  |
| `computeBudgetInstructions` | list of [Instruction](#instruction) | no |  |
| `computeUnits` | integer | no |  |
| `costs` | [Costs](#costs) | no |  |
| `flags` | list of string | no |  |
| `inAmount` | string | no |  |
| `lastValidBlockHeight` | integer | no |  |
| `loadedAccountsDataSize` | integer | no |  |
| `maxAmountIn` | integer | no |  |
| `minReturn` | integer | no |  |
| `otherAmountThreshold` | string | no |  |
| `otherInstructions` | list of [Instruction](#instruction) | no |  |
| `outAmount` | string | no |  |
| `partialFill` | boolean | no |  |
| `quoteId` | string | no |  |
| `requestedAmount` | string | no |  |
| `routePlan` | list of [RoutePlanStep](#routeplanstep) | no |  |
| `setupInstructions` | list of [Instruction](#instruction) | no |  |
| `shape` | string | no |  |
| `spendsThreshold` | boolean | no |  |
| `swapInstruction` | [Instruction](#instruction) | no |  |
| `swapInstructions` | list of [Instruction](#instruction) | no |  |
| `swapMode` | string | no |  |
| `swapTransaction` | string | no | The unsigned transaction, standard base64, where serialize was asked. |
| `transactionConfig` | [TransactionConfig](#transactionconfig) | no |  |
| `txVersion` | string | no |  |

### Code

Every code an answer can carry: one word a cause, beside the reason clients have always read.

`bad_request`, `quote_mismatch`, `invalid_route_ticket`, `route_ticket_mismatch`, `bad_recipient`, `zero_amount`, `platform_fee`, `bad_address`, `no_instructions`, `bad_data`, `missing_budget`, `invalid_message`, `no_pool`, `nothing_to_sell`, `no_cycle`, `not_found`, `method_not_allowed`, `route_expired`, `venue_red`, `venue_unverified`, `pool_missing`, `satellite`, `layout`, `token_program`, `shared_account`, `body_too_large`, `message_too_large`, `fetching`, `discovering`, `reread_gate`, `not_held`, `absent`, `no_depth`, `inactive`, `unsupported`, `degenerate`, `approx`, `unservable`, `incoherent`, `unbuildable`, `filtered_out`, `transfer_guard`, `low_liquidity`, `exact_out_shape`, `wire_limit`, `wire`, `recipient`, `program_hop_limit`, `compute_budget`, `venue_not_allowed`, `dark_trader`, `fee_over_limit`, `impact_over_limit`, `impact_unknown`, `migrating`, `work_spent`, `not_acknowledged`, `store_cold`, `feed_silent`, `feed_refused`, `clock_missing`, `rent_unreadable`, `swap_config_unusable`, `swap_paused`, `swap_program_unverified`, `programs_unread`, `reread_stalled`, `memory_cap_too_small`, `cannot_admit`, `overloaded`, `request_deadline`, `log_behind`, `blockhash_unavailable`, `cold_path_busy`, `cold_path_budget`, `directory_busy`, `stream_capacity`, `rpc`, `read_failed`, `router_config`, `internal`, `reread_limit`, `token_program_unverified`, `store_unread`, `store_behind`, `chosen_unread`, `reread_busy`, `reread_unanswered`, `venue_unavailable`, `trader_unread`

### Costs

| Field | Type | Required | What it is |
|---|---|---|---|
| `baseFeeLamports` | string | no |  |
| `priorityFeeLamports` | string | no |  |
| `priorityFeeMicroLamportsPerCu` | string | no |  |
| `priorityFeeSource` | string | no |  |
| `rentExact` | boolean | no |  |
| `rentLamports` | string | no |  |
| `rentRefundedLamports` | string | no |  |
| `tipLamports` | string | no |  |
| `totalLamports` | string | no |  |

### DeclinedRoute

| Field | Type | Required | What it is |
|---|---|---|---|
| `against` | string | no |  |
| `code` | string | no |  |
| `feeBps` | integer | no |  |
| `inAmount` | string | no |  |
| `limit` | integer | no |  |
| `measure` | integer | no |  |
| `outAmount` | string | no |  |
| `routePlan` | list of [RoutePlanStep](#routeplanstep) | no |  |

### ErrorBody

| Field | Type | Required | What it is |
|---|---|---|---|
| `account` | string | no |  |
| `accounts` | list of string | no |  |
| `against` | string | no |  |
| `code` | [Code](#code) | no |  |
| `error` | string | no |  |
| `limit` | integer | no |  |
| `measure` | integer | no |  |
| `quoteId` | string | no | The request's own id. On a venue_unavailable or trader_unread refusal of a build of a quoteResponse or a routeTicket, that quote's id, as the build's 200 has it. |
| `reason` | string | no | The word or sentence clients branch on; it does not change. |
| `venue` | string | no | The venue a venue_unavailable or trader_unread decline is about: its label, as excludeDex takes it. |

### Fetching

| Field | Type | Required | What it is |
|---|---|---|---|
| `accounts` | list of string | no |  |
| `discovering` | boolean | no |  |

### Instruction

| Field | Type | Required | What it is |
|---|---|---|---|
| `accounts` | list of [AccountMeta](#accountmeta) | no |  |
| `data` | string | no | Standard base64. |
| `programId` | string | no |  |

### Liquidity

| Field | Type | Required | What it is |
|---|---|---|---|
| `hubAmount` | string | no |  |
| `hubMint` | string | no |  |
| `venue` | string | no |  |

### LowLiquidityBody

| Field | Type | Required | What it is |
|---|---|---|---|
| `code` | [Code](#code) | no |  |
| `error` | string | no |  |
| `liquidity` | [Liquidity](#liquidity) | no |  |
| `quoteId` | string | no |  |
| `reason` | string | no |  |

### Memory

| Field | Type | Required | What it is |
|---|---|---|---|
| `budget_bytes` | integer | no |  |
| `cut_bytes` | integer | no |  |
| `limit_bytes` | integer | no |  |
| `resident_bytes` | integer | no |  |
| `state_bound_bytes` | integer | no |  |
| `state_bytes` | integer | no |  |

### NotReadyBody

| Field | Type | Required | What it is |
|---|---|---|---|
| `codes` | list of [Code](#code) | no |  |
| `error` | string | no |  |
| `quoteId` | string | no |  |
| `reasons` | list of string | no |  |

### Oracle

| Field | Type | Required | What it is |
|---|---|---|---|
| `barsSince` | string | no |  |
| `breach` | string | no |  |
| `driftAbsMaxBps` | integer | no |  |
| `driftBarBps` | integer | no |  |
| `fills` | integer | no |  |
| `modelAbsMaxBps` | integer | no |  |
| `modelBarBps` | integer | no |  |
| `modelFloorUnits` | integer | no |  |
| `modelN` | integer | no |  |
| `modelOverMaxBps` | integer | no |  |
| `overBarBps` | integer | no |  |
| `verdict` | string | no | nodata, green or red. |
| `violations` | list of [OracleViolation](#oracleviolation) | no | The last fills (at most 3, oldest first) that passed a bar the router acts on. |
| `wireBreaches` | integer | no |  |

### OracleViolation

| Field | Type | Required | What it is |
|---|---|---|---|
| `axis` | string | no | model (the module's quote against what the chain did) or wire (what the build named against what the program took). |
| `bps` | integer | no |  |
| `pool` | string | no |  |
| `quoted` | string | no | Base units: the module's quote, or what the build named. |
| `real` | string | no | Base units: what the chain did, or what the program took. |
| `signature` | string | no | The transaction's signature in base58, or the first bytes of it in hex and an ellipsis where a provider gave only those. |
| `slot` | integer | no |  |

### PlatformFee

| Field | Type | Required | What it is |
|---|---|---|---|
| `amount` | string | no |  |
| `feeBps` | integer | no |  |
| `feeMint` | string | no |  |

### PriceImpact

| Field | Type | Required | What it is |
|---|---|---|---|
| `against` | string | no | own, stopped, pair or stated. |
| `bps` | integer | no |  |

### QuoteRequest

| Field | Type | Required | What it is |
|---|---|---|---|
| `acceptUnknownImpact` | boolean | no |  |
| `allowSplit` | boolean | no | Whether the amount may be served over several routes, at most four, where that pays at least a basis point more than one: yes unless false. A split takes an integrator's fee route by route: on the input, each route's deposit is the least that leaves its first step what it takes, so inAmount can be a few atoms under the amount asked. |
| `amount` | string | yes | Atoms, as a number or text. |
| `asLegacyTransaction` | boolean | no |  |
| `dexes` | list of string | no |  |
| `excludeDex` | list of string | no | Also excludeDexes; 256 names at most. |
| `excludeDexes` | list of string | no |  |
| `feeOnInput` | boolean | no |  |
| `forJitoBundle` | boolean | no |  |
| `includeDex` | list of string | no | Also dexes; an array, comma text, or repeated in a query; 256 names at most. |
| `inputMint` | string | yes |  |
| `maxAmount` | string | no | The top of an ExactIn cycle's size range, from amount: the input in the range that pays most is answered. |
| `maxFeeBps` | integer | no |  |
| `maxHops` | integer | no |  |
| `maxImpactBps` | integer | no |  |
| `middleMints` | list of string | no | A cycle's stream: the middle mints (at most 8) whose pools with the mint, and among them, ring it; an array or comma text. |
| `minProfit` | string | no | Minimum profit, as atoms in a number or text. Only for an ExactIn cycle; 0 asks for a cycle that cannot lose. |
| `next` | list of string | no | The amounts of the swaps of the same pair that follow this one in a bundle, in their order, exact in, at most 31: each is quoted on the pools as the swaps before it leave them, in next of the answer. One route serves them all (no split); a route through a pool whose module does not say the pool a swap leaves is unsupported. Not with userPublicKey. |
| `onlyDirectRoutes` | boolean | no |  |
| `outputMint` | string | yes |  |
| `platformFeeBps` | integer | no |  |
| `reserveKeys` | integer | no |  |
| `slippageBps` | integer | no |  |
| `swapMode` | string | no |  |
| `userPublicKey` | string | no | The wallet (alias wallet): the quote is answered with its build in build, and the fields of BuildRequest are read as a build of the pair reads them. |
| `wallet` | string | no |  |

### QuoteResponse

What /quote answers, and the quoteResponse a build is sent back.

| Field | Type | Required | What it is |
|---|---|---|---|
| `build` | [BuildResponse](#buildresponse) | no |  |
| `contextSlot` | integer | no |  |
| `declinedRoutes` | list of [DeclinedRoute](#declinedroute) | no |  |
| `feeBps` | integer | no | What the venues of the trade keep of it. |
| `fetching` | [Fetching](#fetching) | no |  |
| `flags` | list of string | no | What a build must acknowledge: fee_over_limit, impact_over_limit, impact_unknown, migrating. |
| `inAmount` | string | no | What leaves the wallet. |
| `inputMint` | string | no |  |
| `migrating` | boolean | no |  |
| `minProfit` | string | no | Requested profit in atoms, if specified. Send it back in quoteResponse to keep the floor. |
| `next` | list of [QuoteResponse](#quoteresponse) | no | Where the request named next: a quote for each swap that follows, in its order, on the pools as the swaps before it leave them, with the quote's id and no routeTicket. Each is the quoteResponse its own build is sent, so that its otherAmountThreshold is the floor of its place in the bundle. |
| `otherAmountThreshold` | string | no | The least out (ExactIn) or the most in (ExactOut) the slippage accepts. In an ExactIn cycle asked with minProfit, also at least inAmount plus minProfit; a cycle below that floor is no_cycle. |
| `outAmount` | string | no | What reaches the wallet. |
| `outputMint` | string | no |  |
| `partialFill` | boolean | no | The route fills only part of the amount asked. |
| `platformFee` | [PlatformFee](#platformfee) | no |  |
| `priceImpact` | [PriceImpact](#priceimpact) | no |  |
| `priceImpactPct` | string | no | A fraction, as text; 0 where nothing measured it. |
| `quoteId` | string | no | Sixteen hexadecimal digits. |
| `refusals` | list of [RefusedPool](#refusedpool) | no |  |
| `requestedAmount` | string | no |  |
| `routePlan` | list of [RoutePlanStep](#routeplanstep) | no |  |
| `routeTicket` | string | no | The route, signed: a build of it builds exactly that route. |
| `slippageBps` | integer | no |  |
| `spendsThreshold` | boolean | no |  |
| `swapMode` | string | no |  |
| `timeTaken` | number | no |  |

### ReadyBody

| Field | Type | Required | What it is |
|---|---|---|---|
| `codes` | list of string | no |  |
| `memory` | [Memory](#memory) | no |  |
| `probation` | list of string | no |  |
| `ready` | boolean | no |  |
| `reasons` | list of string | no |  |
| `red_pass` | list of string | no |  |
| `warming` | [Warming](#warming) | no |  |
| `warning_codes` | list of string | no |  |
| `warnings` | list of string | no |  |

### RefusedPool

| Field | Type | Required | What it is |
|---|---|---|---|
| `ammKey` | string | no |  |
| `code` | string | no |  |
| `detail` | string | no |  |
| `label` | string | no |  |

### RoutePlanStep

| Field | Type | Required | What it is |
|---|---|---|---|
| `bps` | integer | no |  |
| `percent` | integer | no |  |
| `swapInfo` | [SwapInfo](#swapinfo) | no |  |

### StreamAsk

What a stream's client sends: op subscribe (id, minIntervalMs, every field of QuoteRequest; a live id is replaced), unsubscribe (id), ping.

| Field | Type | Required | What it is |
|---|---|---|---|
| `id` | string | no |  |
| `minIntervalMs` | integer | no |  |
| `op` | string | no |  |

### StreamMessage

What the stream sends: op subscribed, quote (seq, slot, data the body /quote answers), no_quote (seq, slot, status, data the error body), unsubscribed, pong, error (id, message).

| Field | Type | Required | What it is |
|---|---|---|---|
| `data` | object | no |  |
| `id` | string | no |  |
| `message` | string | no |  |
| `op` | string | no |  |
| `seq` | integer | no |  |
| `slot` | integer | no |  |
| `status` | integer | no |  |

### SwapInfo

| Field | Type | Required | What it is |
|---|---|---|---|
| `ammKey` | string | no |  |
| `feeAmount` | string | no |  |
| `feeMint` | string | no |  |
| `inAmount` | string | no |  |
| `inputMint` | string | no |  |
| `label` | string | no | The venue, as /venues names it (dex). |
| `outAmount` | string | no |  |
| `outputMint` | string | no |  |
| `stateSlot` | integer | no | The slot of the pool's state the step was priced on. |
| `unverified` | boolean | no |  |
| `walkSteps` | integer | no |  |

### TransactionConfig

| Field | Type | Required | What it is |
|---|---|---|---|
| `computeUnitLimit` | integer | no |  |
| `heapSize` | integer | no |  |
| `loadedAccountsDataSizeLimit` | integer | no |  |
| `priorityFeeLamports` | integer | no |  |

### TxV1Request

| Field | Type | Required | What it is |
|---|---|---|---|
| `blockhash` | string | yes |  |
| `config` | [TransactionConfig](#transactionconfig) | yes |  |
| `instructions` | list of [Instruction](#instruction) | yes |  |
| `payer` | string | yes |  |

### TxV1Response

| Field | Type | Required | What it is |
|---|---|---|---|
| `bytes` | integer | no |  |
| `instructions` | integer | no |  |
| `swapTransaction` | string | no |  |
| `txVersion` | string | no |  |

### VenueRow

| Field | Type | Required | What it is |
|---|---|---|---|
| `aliases` | list of string | no |  |
| `build` | string | no | route (its steps go inside a route) or alone. |
| `buildable` | boolean | no |  |
| `declined` | string | no |  |
| `depth` | string | no |  |
| `dex` | string | no | The label routes carry and includeDex takes. |
| `exactOut` | string | no |  |
| `indexedPools` | integer | no |  |
| `maxAgeSlots` | integer | no |  |
| `onchainExactOut` | string | no |  |
| `oracle` | [Oracle](#oracle) | no |  |
| `pools` | integer | no |  |
| `pricing` | string | no |  |
| `programId` | string | no |  |
| `provedBuilds` | list of string | no |  |
| `routable` | string | no |  |
| `servable` | boolean | no |  |
| `split` | string | no |  |
| `verified` | boolean | no |  |
| `wireSafe` | boolean | no |  |

### VenuesBody

| Field | Type | Required | What it is |
|---|---|---|---|
| `venues` | list of [VenueRow](#venuerow) | no |  |

### Warming

| Field | Type | Required | What it is |
|---|---|---|---|
| `covered_since` | integer | no |  |
| `reread_done_to` | integer | no |  |
