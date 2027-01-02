# A build of your own

The router is a library first. A program that routes swaps links the
public crates as they are, lists the modules it is built with, and hands
them to the service with the extras it adds. Nothing registers itself,
nothing is loaded at run time, and no file of the public crates changes:
a build that needs a venue this repository does not have, or a
behaviour of its own, writes it beside them, in its own repository.

```rust
use dad_router::{Extras, Module, Settings};
use dad_service::{Fatal, Parts};

fn main() -> Result<(), Fatal> {
    let modules: Vec<Module> = dad_modules::public().into_iter().chain(my_modules()).collect();
    let settings = Settings::load().expect("the settings read");
    dad_service::run(Parts::with_extras(modules, my_extras()), settings)
}

fn my_modules() -> Vec<Module> { /* the build's own */ Vec::new() }
fn my_extras() -> Extras { /* the build's own */ Extras::default() }
```

`seam/` is such a build, made up so that it can be public: its module and
extras are written outside the crates, and its tests are the proof that
everything below holds with no patch (see [what the seam
holds](#what-the-seam-holds)).

## A module of your own

A module is one venue: a crate that implements `dad_venue::Venue` and
meets [the module contract](module-contract.md), registered as
`dad_router::Module::new(&MY_VENUE)`, the venue living as long as the
process. What it supplies:

| What | Where |
|---|---|
| Its descriptor: number, names, programs and their images, kind, what its program pins and whom it pays | `Info` |
| The accounts it follows, another program's included (a rate, a config another program writes) | `Info::watch` |
| Its pools found from a coin, named from their bytes, stopped by their bytes, found by a scan | `derive`, `names`, `trading`, `scan` |
| Its pools opened, quoted, measured at their spot rate, and their legs | `open` and `Pool` |
| Its row in the `swap` program's config | `row` |
| The instructions of its program that are swaps, and where one that does not write its pool names it | `swaps` or `is_swap`, `unwritten` |
| The builds of its program it was proved on, and its proofs, in its own repository | `Info::proved` |

And what the build says of it:

| What | How |
|---|---|
| A watcher of its own on the writer's thread: the transactions that name its program, the writes of its accounts | `Module::tap`, an `Arc<dyn dad_router::Tap>` |
| Whether its swap may sit in a bundle of transactions | `Module::bundle_safe` |

A venue's price may live where no account a quote reads holds it (its
kind is then `Kind::Observed`): the module keeps what it needs by means
of its own, and its tap is how it is told of the venue's transactions as
they land. What a tap keeps is a part of the router's one ledger of
bytes:

- **its bound is read once**, from its first report, at the start: that
  report carries the bound even when the tap holds nothing, and a bound
  it reports later is not read;
- **its tier is `Fixed`**, whatever its report says;
- **a refusal is red**: any `refused` it reports turns readiness red
  `cannot_admit`, naming its part, so a tap that cannot keep something
  forgets something older instead;
- **it shrinks at each readiness pass**, every 250 ms (`ready::EVERY`)
  and sooner when readiness is woken, where the ledger is told what its report
  changed and, if it holds more than its bound, it is told to shrink to
  it; between two passes it holds what it was told, and one that must
  never pass its bound bounds itself.

**A tap is one router's.** `Module::tap` takes an `Arc`, and a router
reports and shrinks only the taps its own modules were given. A process
that runs several routers (a test binary, a harness) makes a tap for
each, and the venue with it where the venue reads what the tap keeps;
`seam/` makes both once a router (`Thirteen::made`). A `static` tap is
still a tap (`&'static T` is one wherever `T` is: `Arc::new(&TAP)`), and
then every router it is handed to shares it.

**Numbers.** `0..=12` are the first public modules', `128..` public
modules added later; `13..=127` (`VenueId::PRIVATE`) are kept for modules
outside this repository, and the gate holds that no file of it writes
one but the contract's and `seam/`. Two modules of one build never share
a number, a program or a spelling: the router does not start, and says
which two (`StartError::Registry`). The number is the venue's `venue_id`
in the `swap` program's config, where a slot is never reused: a build's
module has its row in the config of the deploy the build routes through.
A row is the venue's only where it carries the venue's number: the
program tags each step it runs with the row's number. A route through a
venue with no row there, or whose program's row carries another number,
is not served, and readiness warns `row_misnumbered:<venue>` of the
second; a direct swap on it, its own instruction alone, is. A module
outside this repository therefore registers at the number its row
already carries in the deploy it routes through; any other number is
the second case.

## Extras of your own

`dad_router::Extras`, made from `Extras::default()` with what the build
adds, so that an extra added later changes no build:

| Extra | What it does |
|---|---|
| `cold` | `dad_cold::ColdSource`s, asked for the pools of a coin never seen once derivation and the directory found none, after the provider's lookup, in their order; what they name is noted in the directory and read |
| `observers` | `dad_router::Observer`s, told off the threads that answer: `quoted` of each quote a request or a build was answered, `recorded` of the record of every quote (its id, its call, its slot, its time), a live one priced again too, `built` of every build, made or refused, `judged` of every trade the self-check looked at and what it said of the router's quote: a build's records, its billing |
| `policy` | one `dad_router::Policy`, the one hook on a request's path: the fee of a request that names none |
| `dialect` | one `dad_api::Dialect`: the label a venue is written with and the sentences answers and readiness are written in; the codes, the statuses and the words clients match do not change. A label that a request reads as another venue, or as no venue, stops the start (`StartError::Label`) |
| `journal` | one `dad_router::Journal`, where the record of every quote is kept before it is answered. The service chains its log's ring with the one a build sets: the record is offered to the build's first and the line is written only once the build has taken it, each once. A quote that would be served is answered 503 `log_behind` if either journal cannot take the record. An already refused quote keeps its refusal, and an unrecorded refusal is counted. With no build journal, the log's ring is the journal alone. `log.quotes = none` turns off just the log's quote lines |
| `parts` | the parts of the ledger the build's own structures are; `dad_service` adds its log's ring |

Its settings are the router's ([settings](settings.md)), and its scripts
are its own.

## The profile of a release

The release profile of this repository is its own workspace's: `dad-router`
is built with one codegen unit a crate and thin link-time optimization. A
build in another workspace takes none of it from the crates it links, and
needs the same lines in its own root `Cargo.toml`, or its quotes cost more:

```toml
[profile.release]
codegen-units = 1
lto = "thin"
```

## Hooks a build sets

`dad_service::Parts` is the build's modules and extras, and what the
service uses when the build sets it:

- **a log layer** (`Parts::layer`): told of each record the log writes,
  on the log's thread, by its event code, before the line is written.
  The log still writes its own line. A layer writes to its own output:
  it does not call the log (it runs on the thread that frees the ring)
  and it does not panic. The record's fields are not formatted; use
  `log::json` or `log::text` with `log::Scrub` to write masked fields;
- **its name** (`Parts::build`): a commit, a release, said in the table
  `runs` of the events (`listen.events`), so that what a router said can be
  told from what another build of it did;
- **metric aliases** (`Parts::aliases`): a series written again under
  another name, the same value and the same labels, the repository's
  name beside the build's ([metrics](metrics.md)). An alias that is a
  name already written makes the scrape fail rather than write one
  series twice.

A module's trade decoder is `Module::decoder`: the self-check judges
the module's quotes against it, and the router does not start where it
reads another program than the venue's. There is no second decoder hook.

## When a hook is missing

If a module of a build needs something the contract cannot say, or the
build a hook the extras do not have, the contract grows: in this
repository, in general terms, with a test on made-up venues, never with
the build's venue named. A build never patches the public crates, and
nothing of a build's appears here.

## What the seam holds

`seam/` registers venue number 13, a made-up venue priced at a rate an
account of another made-up program holds, with a tap, a row, and not
safe in a bundle; and a made-up source of cold pools, observer, policy
and dialect. It runs them through `dad_service` (the service on sources
made already, the kit's feed and a node of a made-up chain) twice: beside
every public module and the kit's (`tests/with_public.rs`), and with no
public module at all, the kit's alone (`tests/alone.rs`). In both:

- the module at a number another module of the build has is refused, the
  two named; at its own, the service starts;
- the feed is asked for the venue's pools, the other program's rates and
  the transactions of the venue's program;
- the rate, an account no node holds, is admitted from the feed, and the
  pool is opened, indexed and routed in two steps with a pool of the kit,
  paid to the atom what the module says;
- the route is built through the `swap` program with the venue's leg
  inside it; with the venue's row taken out of the config, or registered
  at 14 while its program's row carries 13, the route is refused as one
  that does not build, quoted or built, a direct swap on the venue is
  still built as its own instruction, `/venues` says so, and readiness
  warns `row_misnumbered` of the second alone;
- the tap, made for its router, is told of the transaction of the
  venue's program and of no other and of the writes of its accounts, and
  the ledger reports what it keeps under its name and bound; two routers
  of the build alive in one process each report their own tap;
- `/venues` lists the venue, by the dialect's label;
- a request keeps it alone by any of its spellings and leaves it out by
  another; a quote asked for a bundle does not cross it;
- the source of cold pools is asked of a coin never seen, once, and the
  quote is routed on the pool it names; it is asked of no coin whose
  pools the router found itself;
- the observer is told of a quote;
- the policy's fee is priced into a quote of the coin it names and taken
  in its build, to the policy's wallet, a fee the request names is kept,
  and other quotes carry none;
- the dialect writes the venue's label and a sentence of a request that
  does not read its own way; the codes, the words clients match and the
  other sentences are the repository's;
- the build's journal is offered each quote, the log's layer is told of
  the quote's record by its event code, and the tap's entries are written
  again under the build's other name.

`tests/contract.rs` holds the module to the contract's own checks
(`check::descriptor`, `check::spot`) from outside its crate, and its tap
past its bound: the newest kept in order, the oldest forgotten, said in
its report and let go of.

What it does not prove: a module's arithmetic against its program, which
its own repository proves on the program, as the public modules are
proved by `conformance/`.
