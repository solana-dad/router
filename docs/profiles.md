# Profiles: what a router follows

`profile.kind` says how much of the chain a router follows. Both
profiles are the same router: the same store, index, search and builds,
on any feed and any reader ([what a provider says](providers.md)).

## The full profile

`profile.kind = full`, the default. Every venue of the build and every
pool the feed brings: accounts by owner, each venue's with the leading
bytes its module reads (and the length, where they have no leading bytes of
their own: an account its program makes longer is then still written, and
`/ready` names it, `outgrown:<venue>`), and the successful transactions
that name a venue's program, which carry the balances of the vaults. It
is what a service that answers for any coin runs, under the limit of
`memory.max_gb`.

The full profile needs a feed that streams transactions: vaults are token
accounts, which no venue owns, and their balances reach it through the
transactions alone. On a feed of record that did not say it streams them
it refuses to start, and the error names the setting, `profile.kind`. A
feed says what it streams in its endpoint's version; an endpoint that
answers none says nothing, and the router cannot tell that from one that
streams none. Where the endpoint does stream transactions, state it with
`feed.transactions = true` ([what a provider says](providers.md)); where
it does not, run the light profile, which follows vaults by address.

A reconnect of the feed is a hole: until its repair is done, a pool that
holds an account written before the hole's end is behind the gate and
priced on nothing. The repair reads the keys the hole's blocks wrote
where the node serves blocks (`rpc.blocks`) and the hole is 600 slots at
most, 1,500 for a start from [the snapshot](snapshot.md) (of holes one
after another, the slots they lack and no block read yet gave), else
everything held again. A block the node refuses for the
size of its answer is read by its transactions, a call each, within a
minute of `rpc.calls_per_second` in ten. Reading everything takes what the
feed leaves of the writer: longer the busier the feed. Meanwhile **a request that may read
(`/quote`, a build of a pair) reads the pools behind the gate its search
meets** (each pool's accounts and its two mints, 32 pools a read, two
reads at most, within `request.cold_ms`) and is answered on what it read.
It is never answered on the pools left alone: where a read fails or is
late it is refused `reread_busy` or `reread_unanswered`, and where a pool
is still behind once read (a node behind the feed) or more pools are
behind than two reads bring, `reread_gate`.

### Venues, mints and pools of an instance

An instance that follows a set of pairs need not follow the chain:

```
[profile]
kind = full
exclude_venues = <a venue>
mints = So11111111111111111111111111111111111111112,<a coin>,<another>
```

- **`profile.venues` and `profile.exclude_venues`** (either profile)
  choose the venues the router runs, by any spelling of each: a venue
  left out is not in the build, so its program is asked of the feed
  neither by owner nor in transactions, and none of its pools is held.
  An experimental module (merged, not yet stable) is left out unless
  **`profile.experimental`** names it.
- **`profile.mints`** under `full` is an allowlist: a pool is followed
  only where both its mints are listed. No venue derives, scans or opens
  another pool, whoever reads it, so none is held, quoted or built
  through. The feed is asked for each venue's pools by owner and, where
  the venue scans for a mint, by that mint's bytes in the pool's account
  (one filter a venue, mint and place), and for the pools a listed mint
  derives by address: a provider streams the pools of those mints
  alone. A provider that takes fewer owner filters than that merges
  them into one an owner, which streams every pool again; the pools
  outside the list are still refused when they come.
- **`profile.pools`** under `full` is an allowlist of pools by address:
  the feed is asked for those pools by address in place of every
  venue's pools by owner, and no other pool is opened.

What a venue claims that is no pool (a config, an array a price walks)
is asked as before; the venues' transactions are asked as before, for
the vaults' balances.

## The light profile

`profile.kind = light` with `profile.mints`, one to 64 coins by address:
the router follows those coins and nothing else. It is for a small
machine and a small subscription.

```
[profile]
kind = light
mints = <a coin's mint>,<another>
```

- **The chosen coins' pools are found at the start**, with no request
  asking, as a request for a coin the router never saw finds them: the
  pools each coin derives on the venues of the build, those the directory
  notes, and what the provider finds where it can look a coin up. The
  second-tier addresses a curve can migrate into are read when the first
  look finds no trading pool, or when the curve stops. A coin not looked
  at in full is looked for again every second, and again whenever the
  store lets one of its pools go.
- **The feed is asked for accounts by address only**, in this order:
  the sysvars and what the router's own tasks follow; then the accounts
  of the chosen coins, coin by coin (the coin's mint, its derived pools
  and successors that exist, and each listed pool and what it reads:
  vaults, mints, arrays, configs); then the same for the coins a request
  brought that are not chosen, the one asked for last first. An absent
  candidate is subscribed only while a stopped curve is waiting for its
  replacement, so the new pool can be discovered even if the first read
  came before it was created. No account is asked for by owner. The order
  is worked out again when an account comes to the store, when a new
  coin is asked for, when a pool's state reads other accounts than it
  did (looked at four times a second) and every 5 s.
- **What a chosen coin's pool reads is brought.** A pool whose price
  walks reads other arrays as it moves. An account a state of a chosen
  coin's pool starts to read is asked of the feed within a quarter of a
  second, held or not, and one the store does not hold is read from the
  node with no request asking, again every 5 s while a read does not
  bring it (`profile_keys_brought_total`): the pool is whole in memory
  as soon as the node answers, whether the feed took the account or not.
- **Transactions**, where the feed streams them, are asked for the pools
  of the chosen coins alone, never for a venue's program: vault
  balances, the lost-write check and the self-check read them. On a feed
  that streams none the profile runs all the same, vaults followed by
  address, and readiness warns `feed_without_transactions`.

### What is followed, and what is not

A subscription by address follows only what the provider took. A feed
keeps as many addresses as its provider takes (`max_keys`, 1,000 unless
the provider says more, fewer after the provider refused a subscription
and the feed halved it), ranks them its own way, and leaves the rest
out. So the router does not assume: **the feed says which addresses of
each subscription it sent, and when its provider applied it**, and an
account is followed only from then on.

- **An account the feed took** is read once more from the node as soon
  as the provider applied the subscription. On a gRPC stream that is
  said by the subscription itself and costs no command: the filter of
  accounts by address is named with the subscription's number, a
  provider writes on each update the names of the filters that matched
  it, and the first account update that carries the name (the clock
  sysvar's, every slot) was made by that subscription and no earlier
  one. The read must be of a slot past the head as it was then, and is
  made again every second until one is: what the chain wrote between
  the read that first brought the account and the moment the provider
  applied the subscription was streamed to nobody, and this read brings
  it. Only then is the account followed. A source that cannot tell when
  its subscription is taken is given 5 s instead, which is a guess and
  the only one. **A provider that never says so** (one that sends no
  filter names) leaves every account unfollowed: readiness warns
  `subscription_unanswered` with the counts after 10 s, and the pools
  are served as pools that are not followed (below).
- **What the name proves, and what it does not.** An update that
  carries the new filter's name proves that the provider's session
  applies that filter: nothing sent under an earlier subscription can
  carry it. It does not prove that the provider itself already receives
  every newly asked account: one that opens an account on its own
  upstream only when a client asks for it may name the clock under the
  new filter a moment before that upstream carries the account, and a
  write in between is told to nobody. So **every followed account is
  read a second time, 16 slots after the read that made it followed**,
  whatever the provider. The account is judged followed on the first
  read; the second is compared with the store once the feed's head is
  two slots past the slot read, and where the store holds the account
  as of an earlier slot and not as the node read it, the read is landed
  and counted (`profile_keys_repaired_total`). A provider that loses
  writes when a subscription changes shows in that number. Those 16
  slots and the two of the compare, about seven seconds, are the least
  a lost write stays quoted, not the most: second reads are made a
  batch of 100 accounts at a time, one read at a time, a batch every
  250 ms; the next batch is asked for as soon as the node answered the
  one before, while that one waits for its compare, with at most 400
  accounts waiting. Accounts followed many at once (a router that
  starts on sixty coins follows some thousands within seconds of each
  other) get their second reads at about 400 accounts a second, the
  last of them seconds after its 16 slots, and later on a node that
  answers slowly.
- **The accounts followed never outlive the feed's word.** The feed
  says what it subscribes before it sends the subscription. A quote
  compares the number of the feed's word with the one the accounts
  followed were worked out from, and where the feed spoke since, an
  account is followed only if the feed's present word names it too: an
  account that lost its place (the provider's limit binds and an
  account ranked ahead of it appears) is followed no more from that
  word on, before the provider stops streaming it. What is asked of the
  feed and the feed's word are taken every quarter of a second by a
  task that waits for nothing; the reads of the node are another's.
- **An account that leaves the subscription and returns is read again
  before it is followed again**, however close together the feed's two
  subscriptions are. The feed numbers its subscriptions, and each of
  its words says which one it is of. Where the feed's present word is
  more than one subscription past the one the accounts followed were
  worked out from, a subscription was sent that the router never
  looked at, and any account may have been left out of it: a quote
  follows no account, and the profile's next look puts every account
  back to asked. Each is followed again only once the provider
  answered the present subscription and the account was read past that
  moment, and is read a second time 16 slots on, as an account newly
  taken is; until then its pools are served as pools that are not
  followed (below). Nothing rests on how long a feed waits between two
  subscriptions, or on how often the router looks.
- **A state is followed when every account it reads is, and it is
  judged when it is quoted.** A pool's state lists the accounts it
  reads at its price, and the list changes with the price. Each state a
  search reads is judged there and then on its own list and its pool's
  two mints, against the accounts followed: there is no list of
  followed pools worked out beforehand that a state could outrun. A
  state that starts to read an account the feed does not follow (an
  array the price walks back onto, which left the subscription when the
  price left it) is not followed from its first quote. A followed state
  is quoted from memory, as under the full profile.
- **A state that is not followed is never quoted as if it were.** That
  is one with an account the feed left out, one the provider has not
  answered for yet, or one of a coin that was let go. It is served only
  while at most 8 slots old; past that it is behind the gate: a search
  prices nothing on it and refuses nothing on its word, whatever it
  would have answered.
- **A quote from memory covers the pools the feed follows**, and those
  read within 8 slots. The others are left out of its search, and those
  the search reads are counted (`profile_pools_left_out_total`): the
  route served is the best among the pools covered, which may not be
  the best there is; where no route is left the answer is
  `reread_gate`. A leg of a pair of many pools is priced on the pools
  its ranks hold; where they hold one behind the gate the leg is
  priced on every pool of the pair, so that ranks of old pools hide no
  pool the feed follows below them.
- **A request that may read (`/quote`, a build of a pair) covers every
  pool a route of its ask can cross.** Before it is answered, each such
  pool that is behind the gate is read from the node, whichever route
  would have won: the pools of its two coins (each coin's own and those
  with each hub), of the pair itself, and those its search reads
  between them; then the search runs again on what was read, at the
  slot read. One read brings 32 pools at most and a request reads
  `profile.reread_limit` pools at most (64 by default, two reads), the
  pools the search read first, then the pair's, then each
  coin's. The answer is the one worked out after the pools were brought
  up to date, never one from before. A pool whose price moved into
  another array than the one read has that one read next, for the same
  request. A request is never answered on a search that left out a pool
  of its coins; where it cannot be answered, the code says why, and what
  to do:

  | Code | Why | Then |
  |---|---|---|
  | `reread_busy` | the calls the router may ask the node a second (`rpc.calls_per_second`) are spent | ask again in a second; a provider that allows more, and the setting raised, ends it |
  | `reread_unanswered` | the node failed, or did not answer within `request.cold_ms` | ask again: the read goes on, and serves what is asked within 8 slots of it |
  | `reread_gate` | every account was read, and the node answers more than 8 slots behind the feed | a node nearer the head of the chain |

- **Requests share their reads.** One whose pools another request is
  reading waits for that read and asks the node nothing; and what a
  request read serves any that comes within 8 slots of it, about three
  seconds. So a pair asked for several times a second costs the node one
  read every three seconds.
- **A build of a pinned plan or of a ticket** (routes no quote of the
  same request read) reads each pool of its routes that is behind the
  gate, with the accounts its state reads and its two mints, before it
  prices and builds them; where the read fails or is late, or the pool
  is still behind after it, the build is refused by the same codes. No
  swap names the accounts of a state the gate would not serve.
- **A search reads a leg's pools only where the legs after it reach the
  other end.** A stale pool of another coin, on a leg no route of the
  ask can end on, is not read for the request, is not counted, and does
  not refuse it: SOL for a coin whose only pool is with SOL is answered
  through that pool while another chosen coin's pool with SOL is behind
  the gate and the node fails every read. The same pool on a leg a
  route can end on, the pair's own for one, is read, and refuses the
  request where the read fails. An ask that ends in a refusal no route
  explains is searched again with every first leg priced, for the
  words of the refusal, and the pools behind the gate that search
  reads are read too.
- **A pair with more pools behind the gate than `profile.reread_limit`**
  (64 by default) is not answered by one request, and says so: the
  request is refused `reread_limit` (`measure`, the pools still behind;
  `limit`, the pools it read), counted
  (`profile_quotes_reread_limit_total`). What a request read is held
  and is fresh for 8 slots, so **a request within 8 slots reads the
  next ones**, and the pair is answered by the request that reads the
  last of them within 8 slots of the first. Asked once a second that is
  about 190 pools at the default; a pair with more pools the feed does
  not follow than that is refused at every request, and a quote from
  memory covers its followed pools alone. Such a pair is one to choose
  fewer coins for, a larger subscription, or a higher
  `profile.reread_limit` (1 to 1024 pools, read 32 at a time): two
  reads of 32 pools are already about two hundred accounts a request,
  and each 32 more add about a hundred.
- **Chosen coins first.** A coin that is not chosen is asked of the feed
  after every account of every chosen coin, so no request for another
  coin can take a chosen coin's place in the subscription. Where the
  chosen coins' own accounts do not all fit, readiness warns
  `chosen_unfollowed` with the counts, 10 s after they were asked for:
  those pools are then read at each request that may read, which is
  correct and slow, and left out of a quote from memory once 8 slots
  old.
- **Coins that are not chosen are bounded.** A request for one is
  answered as for any coin the router does not hold, and the coin is
  asked of the feed from then on, at most 256 of them (the part
  `profile.coins` of [the memory](metrics.md)): one more lets go of the
  coin asked for longest ago, and a coin not asked for in ten minutes is
  let go. A coin let go leaves the subscription at once, and its pools
  are from then on pools that are not followed (above): the store
  reclaims their accounts as it reclaims any, by age, and nothing is
  quoted from them in between without a read. Nothing is refused because
  the list is full.

### What the 8 slots are counted on

- **The slot of a state is the oldest among the accounts it holds by
  value**: the pool's own account, its vaults, its arrays. The accounts
  a state reads live, because many pools read them (the pair's two
  mints, a venue's config, a vault a program keeps for every pool of a
  mint, an account every pool pays its fees into, a program's switch),
  are not in that slot. They are in the judgement of "followed": a state
  with one of them the feed does not follow is not followed. But a state
  that is not followed and whose by-value accounts are all of the last 8
  slots, read or told of by the feed, is served on the others as the
  store holds them, however old: a request that may read does not read
  them again while the state is that fresh. What that can hide, on a
  pool the feed does not follow whole, is a mint's transfer fee or a
  config's fee rate changed on chain since the store's read, what a
  shared vault's shares are worth (its yield) and how much of it is lent
  out, or that a program, a vault or a fee account was paused or frozen:
  for the 8 slots after a read of the pool, and for as long as the feed
  tells of its own accounts and not of those.
- **The age is counted against the feed's head**, the newest slot the
  feed told of. A read from a node ahead of a late feed is "0 slots
  old" until the head passes it: 8 slots are then 8 plus the feed's
  lag. A feed that goes silent ages nothing; after 60 s of it
  (`feed_silent`) every quote is refused.
- **A node that reads more than 8 slots behind the feed** makes every
  read for a request too old: such requests are refused, never served.

### What repairs a write that was missed

- **A write lost when the subscription changed** is found by the second
  read of each newly followed account, 16 slots after the first
  (above), and counted.
- **A reconnect** is a hole, as under the full profile: every account
  held below the hole's end is read again, by address, and its pools are
  behind the gate until it was, or until a request reads them.
- **A notification the provider drops** on a followed account is
  repaired where the feed streams transactions and the account is a
  chosen coin's: a vault's balance comes with the transaction that moved
  it, and the lost-write check reads a venue's own account again when a
  transaction named its pool and no write came.
- **It is not repaired** on a feed with no transactions, nor for a coin
  that is not chosen (no transaction is asked for its pools): there a
  dropped notification is not seen, and the account stays as it was
  until the chain writes it again or the session reconnects. A provider
  that drops notifications is not one to run a feed without
  transactions on.

### A pool made after the start

A chosen coin's pool that is made later is found where its address is
one the coin derives on a venue of the build: the router holds that
address as "not on chain", asks the feed for it, and the write that
creates the pool arrives (where the feed took the address). A pool whose
address no venue derives from the coin is found by its account alone,
which a subscription by owner would bring and the light profile does not
have: it is found by the next lookup of the coin, every ten minutes,
where that names it, or when a trade of a pool followed names it too.
That is liquidity missing from a quote, not a wrong price.

**A coin's concentrated pools** are, on the venues that say so, at
addresses of both mints and a fee tier, which a provider's lookup may
leave out. With each lookup of a chosen coin the router reads those
addresses for the coin with each core hub, and keeps the 4 pools that
hold the most of the coin, none of less than a hundredth of the deepest.
Other concentrated pools (under a config that is not the program's own,
or of a venue that derives none) are found as any pool no venue derives.

A route between two chosen coins goes through their pools against a hub
(the two pools of `coin → SOL → coin`). **The pools between the core
hubs** (the first three of `route.hubs`: SOL, USDC and USDT against each
other) are looked for at the start, as a coin never seen is: the
directory's notes of each pair of them, the provider's lookup of each
core hub's pools (`rpc.market_lookup`) and the build's sources, those
between two core hubs kept; with them, of each hub with the others, the
deepest pool at the venues' fee tiers (above) whose quotes read 16
accounts at most. What they find is read once, and read again
where the store lets it go; it is never asked of the feed. Such a pool is
served from memory while its read is at most 8 slots old, and after that
it is behind the gate like any pool the feed does not follow: a request
that may read reads the ones its search reaches, so a route
`coin → SOL → USDC` finds them. Of two core hubs a search under `light`
reads the 8 deepest pools, by what each held when last read, and leaves
the others out: the chain has dozens of them, a few hold nearly
everything, and reading them all would be more than a request reads. A
look that fails is made again each second until one answers. A hub
cannot be chosen: its pools are by the million and are never found from
the hub.

What stops the start, named: `light` with no coin, with more than 64,
with a hub among them, or with `profile.pools`; a venue named in
`profile.venues`, `profile.exclude_venues` or `profile.experimental`
that is no venue of the build, an experimental venue `profile.venues`
names and `profile.experimental` does not, or a choice that leaves none.

### What it costs

One coin with one pool of two vaults is five accounts by address (the
pool, two vaults, two mints) beside the addresses its other venues
derive; a pool that walks arrays adds those it holds. The baseline's
1,000 addresses a subscription hold some tens of coins. Past them the
chosen coins' pools that did not fit cost one read of the node at each
request, and readiness says so.

## No WebSocket feed

The standard WebSocket subscriptions of a JSON-RPC node (`accountSubscribe`
for each address, `slotSubscribe`) would let a first try run with no gRPC
endpoint. They are not a feed the router can follow, and it links none:
`feed.kind` is `yellowstone`.

- **A dropped notification looks like an account at rest.** Nothing in
  the stream tells a write the endpoint did not notify from no write, so
  every account would have to be read again on a timer, and a quote in
  between would be priced on a state the chain has left.
- **Public endpoints cap them.** An endpoint takes a limited number of
  subscriptions on one connection and closes it past them, where the
  light profile follows a few hundred accounts.

The light profile on a gRPC endpoint asks for a few hundred accounts by
address, which is the smallest subscription a gRPC provider sells.
