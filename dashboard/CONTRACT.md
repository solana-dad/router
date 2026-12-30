# The dashboard's contract

What the parts of the dashboard say to one another. Each part may be
written, changed and tested without the others, as long as what is on this
page holds. The same contract is in types in `crates/model` and
`crates/visual`; where the two differ, the types are right and this page is
a defect.

```text
router ── GET /events ──> store ── SQL ──> server ── /api ──> pages ──> visuals
         (lines of JSON)    │   (Arrow)          (Arrow IPC)       (Frame)
                            └─ Parquet files, for any other program too
```

| Folder | What it is | May depend on |
|---|---|---|
| `crates/model` | tables, events, boards, queries, as types and one file, `tables.json` | nothing of ours |
| `crates/store` | sources of rows, the rows kept, read-only SQL | `model` |
| `crates/server` | the program: HTTP, the WebSocket, the boards, the pages' files | `model`, `store` |
| `crates/visual` | what a visual is, the result it is handed, how a value is written | `model` |
| `crates/render` | the visuals that are drawn | `visual` |
| `crates/ui` | the pages, and the visuals that are plain page elements | `model`, `visual`, `render` |
| `app`, `web` | the public build: its program, its browser half | `server`; `ui` |
| `site` | makes a browser half and puts it in a program | nothing of ours |
| `seam` | a made-up build of one's own, and the proof that it needs no patch | all |

Nothing here is linked by the router, and nothing here links it.

## 1. The router's events

Set `listen.events` in the router's settings and it answers `GET /events`
there with `application/x-ndjson`: one JSON object a line, until the reader
goes. Unset, the default, the router has no port, buffer, thread or
observer for it.

| Line | When |
|---|---|
| `{"hello":{"format":1,"version":"0.3.0","run":"66375…","tables":[…]}}` | first, once |
| `{"n":12,"at":1766666666123456,"rows":{"quotes":[{…}],"steps":[{…},{…}]}}` | an event |
| `{"lost":{"from":3,"to":11}}` | events 3 to 11 were let go before this reader took them |
| `{"beat":{"n":12,"at":1766666667123456}}` | nothing new for a second; 12 is the last event |

- **The router announces its tables** in the hello: name, columns, each
  column's type and unit. The dashboard keeps no list of what a router can
  say, so a new table, a new column, a new venue or a new metric shows up
  with no change to it.
- **An event is whole**: the rows it adds to one table or to several, all
  or none. `n` counts from 1 in a `run`; `run` changes at every start.
  (router, run, n) names one event for good. `at` is the router's clock, in
  Unix microseconds.
- **A column with no value is left out** of its row. Numbers are JSON
  numbers, up to the whole of a `u64`.
- **Nothing waits for a reader.** The router keeps the newest events in a
  buffer of a fixed size, a part of its ledger of memory. A reader that
  falls behind is told which events it lost, and goes on; one that takes
  nothing for 30 s is let go.
- **A reader is written to ten times a second at most**, with all there is by
  then: each line sent alone would wake both programs for every quote.
- It is asked by its address, or by a name with no dot (`router:9105`): any
  other is refused (403), as a page open in a browser may have it.
- `GET /events?after=<run>:<n>` goes on after event `n` of that run; of
  another run, or with no `after`, it begins at the oldest event held.
- **What counts as gone**: rows kept = rows of the events sent, less those
  of the events said lost. As `n` counts from 1, a reader that comes to a run
  late, or finds a gap in its numbers, knows how many it missed, said or not:
  the dashboard writes them in `losses` too. Of a run that ended while nobody
  read it, the events not yet read are gone and nobody can count them.
- No key, no provider's address, no whole wallet is in an event.
- A reader passes over a line, a table or a column it does not know. What
  changes the meaning of a line that exists is another `format`.

## 2. The tables

`crates/model/tables.json` lists the public ones, each with its columns,
their types, their units and a sentence. The router's tests hold what it
announces to that file. A table there that no router announces yet is empty,
and may be asked: a board can be written before its rows exist.

- **Every table begins with the same four columns**, which nobody
  announces: `at` (time), `router` (its name in the dashboard), `run`,
  `event`. Two rows of one event have the same `router`, `run` and `event`,
  and are joined on them.
- **What a router is, is said again** every five minutes (`runs`,
  `readiness`, `venues`, `programs`, `metrics`), changed or not, so that a
  reader that comes late, or lost events, knows it: between two of these a
  row is a change. `metrics` says a series only when its value moved: its
  value at a time is its last row's.
- `runs` says which router the events are of: its version, and what whoever
  built it calls the build. Every row of a run joins to it on `run`.
- `trades` has the trades the self-check looks at: of the pools in
  `selfcheck.sample`, a row a pool of a transaction.
- `pools` is announced by no router yet: it follows many thousands, and all
  of them at a start would push out every other event. Pools are named in
  `steps`, `refusals` and `trades`, and counted by venue in `venues`.
- `quotes` has every quote the router answered, asked, of a build or live
  (`kind`). The amounts are those the route moves: a fee of the integrator's
  own is not in them.
- `turned_away` counts, by why, the requests answered 503 that are in no
  `quotes`: the router was not ready, had too much to do, or did not answer a
  quote in its time. **What says how well a router serves counts both**, or
  an outage looks like a quiet hour. In neither is a request that does not
  read (400), nor a build past its time, whose quote may be in `quotes`:
  `metrics` counts them.
- Types: `text`, `u64`, `i64`, `f64`, `bool`, `time` (Unix microseconds). A
  type a reader does not know is kept as its JSON text.
- Units: `atoms`, `bps`, `%`, `us`, `ms`, `bytes`, `slot`, `mint` (a token's
  address, read as its symbol), `venue` (the router's word for one, read as the
  `label` of its table), `address`, `signature`, `code` (one of the router's
  codes), `id`, or none. The unit goes with the column through a query,
  under another name too; a column the query works out has none, and the
  panel says it (`units`).
- An amount is in atoms, with the mint's decimals beside it where the
  router knows them: `amount_in / power(10, input_decimals)`.
- A table or a column is only ever added. One whose meaning would change
  takes another name.
- `tokens` has a row for each token the other tables name: its symbol and
  its name, read once from the chain by `--rpc`. Whoever makes a token
  writes them, so a visual shows the address beside a symbol that two tokens
  have, beside one that is SOL's, USDC's or USDT's and is another's, and
  beside one with a letter past the plain ones, which may look like another.
  There may be tens of thousands: a page asks for the names of those it
  writes, and of every venue.
- `crates/model/codes.json` says of every code of the router what it means
  and what to do of it; the router's tests hold that none is missing. In
  SQL: `code_means(code)` and `code_next(code)`.

## 3. The store

`dash_store::Store` is the one place rows are. Its public face and its files
are the contract; the rest is its own.

- **A `Source`** brings rows: `announce(table)`, then `put(router, run,
  event)`. `Router` is one; a build adds its own.
- `query(ask)` answers read-only SQL (DataFusion's) over every table, in
  memory and in files alike, in the program's own process: for the program's
  own questions. No file of another's, no statement that changes a thing.
- `moment(sql)` is what a query of anybody else's reads, to be run in a
  process of its own (`Engine`), as the server does: every table, the rows
  that are in no file yet, and the names of the files of the others.
- What a query and the writing of a file take of the processor, they take
  when nothing else on the machine wants it: none delays the rows that come
  in, nor a router beside them.
- `version(tables)` grows when one of them takes a row: what tells the
  server that a live query is due.

**The limits**, each said when it is met:

| What | Unless said | Past it |
|---|---|---|
| the rows that are in no file | an eighth of `--memory`, 128 MiB | the oldest go, and are counted |
| a query's process: its memory | three eighths of `--memory`, 384 MiB | the query ends, and says so |
| a query's time | 15 s | its process is ended, and it says so |
| a query's cores | `--cpu`, 1 | it takes longer |
| the queries at once | two: one of each open page, and one of those sent alone | they wait their turn |
| the queries that open pages keep, together | a sixteenth of `--memory`, 64 MiB of text | the next is refused, and says so |
| the pages open | 256, of 100 queries each | the next is answered 503 |
| a query's variables | 100, each word of a list counted | it is refused, and says so |
| the connections open | 512, each asking something within 30 s, its head 128 KiB at most | the next is closed at once |
| the queries sent alone, and the boards sent | 64 that wait, of 256 KiB each, sent in 30 s | the next is answered 503 |
| an answer's rows | 100,000, or what the ask's `rows` says | it is cut, and says so (`cut`) |
| an answer's bytes | a sixteenth of `--memory`, 64 MiB | it is refused, and says so |
| the answers not read yet, together | an eighth of `--memory`, 128 MiB | the next is refused, and says so |
| the time to read one | 30 s, and a second more for each 256 KiB | it is cut off |
| the files | `--disk`, 10 GiB | the oldest rows go |
| the boards saved | 200, each of 256 KiB | the next is refused, and says so |

**The files.** Rows are closed in a part each minute, or each 4 MiB:

```text
<data>/rows/<first>-<last>/part.json        its tables, and where each router's stream was
<data>/rows/<first>-<last>/<table>.parquet  a file for each table with rows
```

- A part appears whole or not at all, and is never changed. Sixteen
  neighbours are made one, in a part whose numbers cover theirs, and go.
- A part holds its rows and the place of each router's stream together. A
  dashboard that dies asks the router again for what was in no part
  (`?after=`), and for nothing else: every event is kept once, or is a row
  of `losses`. The first event of a stream new to it closes a part at once,
  so that this holds in the first minute too.
- Any program may read them, while the dashboard runs too:
  `<data>/rows/*/quotes.parquet` is the whole of `quotes`, but for the last
  minute. A column that is not in an older file has no value there.
- One dashboard has the folder: a second one says so and does not start.
- The last `Store` to be dropped waits until the parts already closed are
  written and gives up one being made of others, which stay as they are:
  its folder can then be opened again at once, in the same process too. The
  drop blocks the thread it is on, with no timeout: a slow or stuck disk, or
  an archive thread that is held up, can keep it waiting without bound. Rows
  in no closed part are not written: `flush()` before it does that.
- Files past the disk's ceiling go with the last `Moment` that reads them.
  One that outlives its `Store` deletes nothing: they stay in the folder, and
  the next `Store` has their rows and holds them to its own ceiling.

**A query's `$` words** are values, never text put in the SQL:

| Word | What it is |
|---|---|
| `$from`, `$to` | the ends of the range, times: `where at between $from and $to` |
| `$step` | an interval that cuts the range in at most the ask's `points` (a board asks 25 for each column of the grid a panel is wide): `date_bin($step, at)`. `$from` is where a step begins; the last step is not over yet, and a rate leaves it out: `at < date_bin($step, $to)` |
| `$<name>` | the board's variable: a word, a number, a switch, a list of words (`array_has($venues, venue)`), or null for all: `($router is null or router = $router)` |

## 4. The server

**A query runs in a process of its own.** The server starts its own program
with `--queries`, two of them at most, and keeps them between queries. Each
holds itself to its memory and has none of the dashboard's environment, where
a key may be. Whatever a query does, a value of 2 GB, a sum ten thousand
terms deep, a join that never ends, it ends that process, and the next query
has a new one.

| Path | Answers |
|---|---|
| `GET /api/status` | each router: connected or why not, events taken, events lost |
| `GET /api/storage` | the rows of each table and since when, the memory and the disk they take and may take, and why some are not in files |
| `GET /api/tables` | each table and its columns, the common four among them |
| `GET /api/boards`, `GET /api/boards/<name>` | the boards' names, titles and abouts; one board's file |
| `PUT /api/boards/<name>`, `DELETE /api/boards/<name>` | saves a board's file, or 400 and why; deletes a saved one |
| `POST /api/query?format=arrow\|json\|csv\|parquet` | the answer to `{"sql": …, "range": …, "variables": {…}, "rows": …}`; 400 and why, in plain text |
| `GET /api/query?sql=…&format=…&rows=…` | the same, for a program that only reads an address |
| `GET /api/live` | the WebSocket |

On the WebSocket the browser says, as text, `{"open":{"id":1,"ask":{…},
"every_ms":1000}}` and `{"close":{"id":1}}`. The server runs the query at
once, and again while it is open. **An open board costs next to nothing, by
these rules and with nothing to set:**

- What several pages ask alike runs once, for all of them.
- A query runs again when its tables have something new, no sooner than
  `every_ms`; one cut by `$step`, when its next step is over, or 15 s later
  where that is far; one of a range that is over, once a minute at most. With nothing new, one of a range that ends
  now runs again after a sixtieth of the range, 5 s at least, as the rows
  leave it.
- Those that run again take turns, one at a time, and each turn is ten times
  as long as its query took: all of them together take a tenth of a core at
  most, whatever they ask and however many pages are open. Past it, every
  board is refreshed less often. What a query takes past a second it rests
  for alone, so that a slow panel does not hold up the others: those that are
  so slow take as much again at most, all together. A page that opens a query waits for none of
  this; its own queries are answered the first time one after another.
- The pages close what nobody looks at: every query while the page is
  hidden, and a panel's that is off the screen once it has an answer.

A result is a binary message: the id (four
bytes, the least first), then an Arrow IPC stream, its schema's metadata
holding `from_ms`, `to_ms`, `step_ms` (0 where the query has no `$step`) and
`cut`. A query that fails is the text `{"id":1,"error":"…"}`, and is tried
again.

The server answers 127.0.0.1 alone, and only a request that names this
machine and comes from no other site's page: it asks nobody who they are.
From another machine it is reached by SSH, or behind a server that asks, with
`--public <the address people open>`: a request may then name that address
too, and come from its pages. That server leaves `Origin` as it is: a
WebSocket says nothing else of the page that opens it. Nothing it serves
changes a router. The pages ask for `api/…` beside themselves, so they may
be served under a path (`/router/`, with its last slash) by a server that
takes it off. No other site may show them inside a page of its own.

## 5. A board

A file, `<name>.board.json`. It holds no address, no key and no result, so it
may be handed to anyone. The build has some; the ones people save are in
`<data>/boards/`, and one saved under the name of a build's own stands
before it until it is deleted. A name is small letters, digits and dashes.

```json
{
  "format": 1,
  "title": "Venues",
  "range": {"last_ms": 900000},
  "every_ms": 1000,
  "variables": [{"name": "router", "label": "Router",
                 "query": "select distinct router from quotes", "value": null}],
  "panels": [{
    "id": "venues",
    "title": "Venues routed through",
    "place": {"x": 0, "y": 0, "w": 6, "h": 7},
    "query": "select venue, count(*) as steps, avg(fee_bps) as fee from steps where at between $from and $to group by venue",
    "units": {"fee": "bps"},
    "visual": "table",
    "options": {"bar": "steps"}
  }]
}
```

- The grid has 12 columns and 10,000 rows at most; a row is 40 px high. On a narrow screen the
  panels stand one under another, by `y`, then `x`.
- `range` is `{"last_ms": …}`, live, or `{"from_ms": …, "to_ms": …}`, still.
- `rows` is the most rows the panel draws, 100,000 where it is not said; past
  them it is cut, and says so.
- `empty` is what the panel says where there is no row: why that may be.
- `options` are the visual's. A visual or an option this build does not have
  is said in the panel or passed over, and is **never dropped from the file**.
- A board of another `format` is refused, with its number.
- No two panels stand on one another, and none has an empty room above it:
  the editor settles them so.
- The address of the page says what is shown:
  `#/board/<name>?last=900000&var-router=main`, or `from=` and `to=` in
  Unix milliseconds. A link opens the same for whoever has the board.

## 6. A visual

A visual is a `dash_visual::Kind`: a name (what a board writes), a label and
a sentence, the options it takes, and `make`. The pages know visuals by
these alone: the editor makes its form from `options`, whoever wrote the
visual.

- `make(Host)` is given an empty element, the panel's options and `act`.
  Everything inside the element is the visual's; its size is the page's.
- `show(&Rc<Frame>)` is handed each new result, never an empty one. `again()`:
  the size or the colours changed, draw the same once more.
- A `Frame` is the Arrow result: `number` for an axis, `text` for a value as
  it is read, `plain` for the value whole, `range` and `step` for the time asked and
  how it was cut,
  `batches` for whoever draws a million points.
- Colours are the page's CSS variables, by `dash_visual::colour`: `text`,
  `faint`, `line`, `panel`, `accent`, `good`, `bad`, `series-1` to
  `series-6`. A visual names no colour of its own.
- A value is written by `dash_visual::text`, so that it reads the same in a
  table, on an axis and in a tooltip.
- A visual must draw on a machine with no graphics card.
- `act(Act::Range{…})` asks the board for a stretch of time: every panel
  follows.

## 7. A build of your own

Two small packages, `seam/` and `seam/web/` as the example, and no change to
the public crates:

```rust
// the program: sources (so tables) and boards
dash_server::main(Parts::public(SITE).source(MySource).board("mine", MY_BOARD))
// its browser half: visuals and pages
dash_ui::run(Parts::public().visual(MY_VISUAL).page(MY_PAGE))
```

`cargo run --release -p dash-site -- seam/web dash-seam-web` makes its
browser half, and `cargo run --release -p dash-seam` starts it.

The program makes its `Parts` in each query's process too: a source begins
its work in `run`, not when it is made.

`Parts::around(|app| app.layer(…))` puts a layer of the build's own around
every path, the pages' and the WebSocket's among them: who is let in, in a
build that asks. `dash_server::axum` is the `axum` it is of. A build with
arguments of its own reads them, then calls `run(parts, settings)`; its
`main` hands to `dash_server::main` the arguments that begin with
`--queries`, which are those of a query's process.

There is a `Parts` for each half because they are two programs, for two
machines: what reads a table never runs in the browser, and what draws never
runs beside the store. A build of the router with tables of its own needs
neither: its hello announces them.
