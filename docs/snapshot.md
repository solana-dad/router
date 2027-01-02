# The snapshot

A router that restarts holds nothing until its feed has written every
account again. The snapshot is what the store held, written to one file
in the background and loaded at the start, so that a restarted router is
warm before the chain has written everything again. It is
`dad_store::snapshot`, the store's only I/O. The router's task saves it
every `snapshot.every_s` and at the stop, into `state.dir`, and loads it
at the start (see [the settings](settings.md)); this page says what a
save and a load do.

The router's file is `snapshot` in `state.dir`. It loads it on the
writer's thread before the writer's loop, so before its feed starts and
before its start returns (a path that is not a plain file, a pipe or a
device, is not read, as a read of it could wait for ever; otherwise the
start waits for the load with no bound, since a bound would start the
feed into a queue the writer, still loading, takes nothing from, which
cuts after 2 s with a hole); it saves it on a blocking thread, one save at a
time, and at the stop first, before any thread is told to stop, waiting
for it 15 s at most (one that takes longer goes on by itself, and the file
it would replace stays until it is whole).

`SIGUSR1` has it saved at once, whatever `snapshot.every_s` is
(`Router::save_snapshot` in a program that embeds the router). The log's
`signal` line says `asked`, `no_state_dir` or `not_started`, and
`dad_router_snapshot_saves_total` goes up when the save is done. It is for a
second router started beside the first from a copy of its file: a start's
hole of 1,500 slots at most is repaired by its blocks, and an older file has
everything read again. A build before this one ends on that signal: ask
only a router that has it.

The fingerprint a router gives
names each of its modules by number, name and program, in order, and
mainnet's genesis hash: a provider is not asked which chain it serves.

A snapshot is a starting point, never a source of truth: what it loads is
as old as when it was saved, unverified until a repair has read it
again, and never replaces what the chain wrote since.

## What is saved

- every account the store holds, with its owner, its lamports, its slot
  and its bytes, and whether a pool wanted it; and the absence of one an
  open pool reads, at its slot;
- the pools the index hands the save: those it found from a mint by
  derivation and had open, with how fresh each was, and those that
  stopped, with the bytes they last traded on.

Not saved: where a coin's pools could be and are not. Each coin a request
names is looked for at the addresses its venues derive, some twenty-five,
and most of them are not on chain: the coin's first request after a start
reads them again, in one call. Nor the watched inputs (the `Clock` and
`Rent` sysvars are read from the chain at every start), an image a token
balance made of a vault not read yet, a row awaiting its bytes, the
stream's order of the writes, and whatever the store and the index derive
again (states, routes, caches).

## How a save is written

- **Freshest first.** The pools come first, then the accounts by bands of
  age: younger than an hour (9,000 slots), than six hours, than a day,
  then the rest; one pass over the store a band. An account is as fresh
  as the store forgets by: its write, or, for a pool's own account, the
  later of its write and the last quote served through the pool. That
  quote is not saved: a loaded pool is as fresh as its writes until it is
  quoted again. The pools the index hands come before any account, in the
  order it hands them: a bound smaller than they are leaves every account
  out. A pass also takes an
  account it finds fresher than its band and not taken yet (one the chain
  wrote since an earlier pass went by it): each account held through the
  save is in the file once, as its pass read it. A place is taken for the
  key it held (four bytes a place say which): an account forgotten and
  admitted again while the save runs is taken in its new place, and where
  a pass had taken it before, the file holds it twice, the later copy of
  a higher slot, which the load keeps. A save is not of one moment; each
  account is of its own.
- **The writer is not held up.** Each shard of the store is read 256
  places a lock: the accounts are cloned, their bytes shared, not copied,
  and the lock let go before a byte of them is written.
- **A bound, and what it left out.** `snapshot.max_gb`, or a full disk,
  ends the save early: what was not written is counted, and the footer
  says how many records and bytes were left out. A full disk cuts away the
  block it was writing, and the blocks before it while the footer does not
  fit: the file always ends with a footer that counts what it holds, or
  the save fails.
- **Beside the old.** The file is written as `snapshot.new`, made durable,
  then renamed over `snapshot`, the one it replaced kept as
  `snapshot.prev`.
- **A store that lost what it held does not overwrite what was good.** A
  save holding under a tenth of the records of the snapshot it would
  replace, from a store holding under a tenth of its bound, is written as
  `snapshot.suspect` and replaces nothing. A store at a bound lowered
  since the last snapshot holds a share of its bound, and replaces it. A
  save weighs itself only against a snapshot this router would load: of
  its version, registry and chain, its headers named by its digest; any
  other file, foreign or damaged, it replaces.

## How a load reads it

A router loads its snapshot with `snapshot::load` on its writer before
it hands the writer to its loop (`dad_ingest::run`) and before it
listens; the loop's inbox takes no snapshot's records. The load tells no
follower of what it puts. The router then tells its index alone of each
account loaded, in the order of the addresses, as the loop would tell a
write, before its feed starts, so that every loaded pool is open and
behind the gate until the repair reads it again; a stop cuts that pass
short. No module's tap and no task is told of a loaded account as a
write. A load never stops the start:

- a file missing, of another layout, or written by a router of another
  registry of modules or on another chain is not read (the fingerprint a
  router gives names its registry and its chain's genesis hash): the
  router starts cold and says why, once `snapshot.prev` was tried;
- a block that does not read (its CRC-32C, a record that runs past it, a
  count or a bound that is not its own) ends the load there, what was
  before it loaded; a file cut short loads its whole blocks.

**Nothing is sized from what a file says.** A block's header is believed
only within what a block can be (one account of the most bytes the chain
allows, 10 MiB); its bytes are read into one buffer and checked whole
before a record of them is used; every account goes through the store's
admission as any write does, and only while what it adds leaves the
store under 90 % of its bound: from the first that would not, the rest
are counted, not loaded. A file of more than the store may hold leaves
the store with room, and the next pool the chain brings is admitted at
once. The pools are handed back one by one, for the index to admit as it
admits any.

**What is loaded is not fresh.** An account keeps the slot it was saved
at: it is the first to go when the feed brings what is fresher. What the
store forgot before the save is not in the file, and does not come back.
The store's head is never the file's: a router that loaded a snapshot is
not ready until its feed speaks. Where accounts were loaded, the store's
coverage begins after the freshest account of the blocks it read, each
checked against its records, so that every one of them, one the writer
wrote while the save ran among them, is unverified, and not served, until
a repair is done. A file read whole also names the slot the store
followed the chain whole to when its save began (confirmed, no write it
missed waiting to be read, no repair running; none otherwise): the start's
hole begins 64 slots below it, and is read by its blocks where they cost
less than reading everything again (`rpc.blocks` in
[the settings](settings.md)), what the store holds above that slot read
again with them.

**An absence loaded is believed by the same rule.** An account an open
pool reads that is not on chain is saved and loaded as that, at the slot
it was read. Loaded, it is below the hole a restart is: a request reads
it again while the repair runs, and once the repair is done it is known
again, read again past the hole's end or shown not written by the hole's
blocks. A write of the account lets it go, as in memory. The absences the store let go for room
and only the cold path's memo remembers (`cold.absent`) are not in the
file: no repair covers them, and one believed across a restart would
hide a pool created while the router was down.

**Nothing a load uses is unchecked.** Each block is checked before it is
used; the header and the footer are checked by the file's digest, and
what only they say (the slot settled when the save began, when it was written,
what it left out) is told only where the digest checks.

## The file

```text
header  "DADSNAP1" | version u16 | flags u16 | settled slot u64 | written unix s u64 | fingerprint [32]
block*  kind u8 | codec u8 | reserved u16 | records u32 | raw u32 | stored u32 | crc32c u32
        | freshest u64 | least fresh u64 | its records
kinds   1 account: key [32] | owner [32] | lamports u64 | slot u64 | flags u16 | len u32 | data
        2 open pool: address [32] | venue u16 | mint [32] | freshness u64
        3 stopped pool: address [32] | slot u64 | len u32 | bytes
footer  "END1" | blocks u32 | records u64 | bytes u64 | left out records u64, bytes u64
        | least slot kept u64 | sha256 [32]
```

Little-endian; version 1, flags 0. A block holds records of one kind, up
to 4 MiB of them, or one account of more alone. Its CRC-32C is of its
header but the CRC itself, then its bytes. Codec 0, the bytes as they
are, is the only one. An account's flag 1 says a pool wanted it; an
account with no lamports and no bytes is its absence at its slot. The
footer's `bytes` are its blocks', headers with them; its digest is the
SHA-256 of the header, every block's header in order and the footer's
first 48 bytes: the file's headers as they were written, which a load
checks, the blocks' bytes held by their CRC-32C. The fingerprint is the
SHA-256 of the router's registry, as its caller says it, and of its
chain's genesis hash.

## What it costs

Measured on made-up accounts (300,000 of a mix of 165-byte vaults, pools,
configs and 10 KiB arrays, 300 MB written; optimized; a machine of 16
cores running other builds, its load 14 to 18), with
`cargo test --release -p dad-store snapshot::tests::measure -- --ignored --nocapture`:

| | |
|---|---|
| a save, to the disk and made durable | 1.00 s, 299 MB/s; 1.76 s when the machine was busiest |
| of which the work of the save alone (written to memory) | 0.69 to 0.96 s |
| a load into an empty store, its digest checked | 1.06 s, 284 MB/s; 2.09 s when busiest |
| CRC-32C; SHA-256 | 1.5 GB/s; 104 to 106 MB/s |
| the writer's puts during a save, putting as fast as it can | median 1.4 µs, 99 % 15 µs, 99.9 % 30 µs |
| a lock held by a save | 113 µs to 4 ms at the longest of a save |

For a file of 1.4 GB, a save takes some 4.7 s of a background thread and
a load some 5 s at the start. Beside the store, a save holds one block
(at most 10 MiB) and four bytes a place of the store's shards, a load one
block and the headers of the blocks it read, 36 bytes each, up to 65,536
of them (2.25 MiB), with which it checks the file's digest: a file of
more blocks is not believed whole, nor weighed by a save. None of these
is a part of the ledger of bytes. A digest of every byte would add some
13 s to each save: the footer's names the file from its headers, and
each block's bytes are held by its CRC-32C. The file is written as it
is: no compressor is linked.

What the writer can wait for during a save is one hold of a shard's
lock: a clone of at most 256 places, never a write, which the store's
tests hold. Its time is measured, not held by a test: the longest holds
above are of a saving thread put off its core while it held a lock, on
a busy machine (4 ms is a scheduler's tick). `DAD_SNAPSHOT_MEASURE_ACCOUNTS`
sets how many accounts the measurement makes.
