# The router's dashboard

An optional program beside the router: it reads what the router did, keeps
it, answers SQL over it, and shows it on boards in the browser. The router
runs the same without it, and never waits for it.

## Start it

1. Give the router ([its quick start](../docs/quick-start.md)) a port for its
   events, in its file of settings, and start it:

   ```text
   [listen]
   events = 127.0.0.1:9105
   ```

2. Make the browser's half, then start the dashboard, from this folder:

   ```sh
   rustup target add wasm32-unknown-unknown
   cargo run --release -p dash-site
   cargo run --release -p router-dashboard -- --router http://127.0.0.1:9105 \
     --rpc https://api.mainnet-beta.solana.com
   ```

3. Open `http://127.0.0.1:4800`.

`--rpc` is a node the tokens' names and decimals are read from, each token
once: any that answers `getMultipleAccounts`. Without it tokens show as
addresses, and the trades of the chain without their amounts. Where its
address holds a key, give it in `ROUTER_DASHBOARD_RPC` instead.

It needs what the router is built with, Rust and a C compiler (on Debian,
`apt install gcc libc6-dev`), and nothing else: no JavaScript toolchain, no
database. The first build compiles the query engine: some 20 minutes on four
cores, and 2.5 GB of disk. Where memory is short, `-j 4` asks for less of
it. For more than one router, name each:
`--router a=http://… --router b=http://…`.

## Open it from another machine

It asks nobody who they are, so it answers its own machine alone. Through
SSH, `ssh -L 4800:127.0.0.1:4800 <machine>` brings it to yours. For more
people, put it behind a server that asks them, and tell it the address they
open:

```sh
cargo run --release -p router-dashboard -- --router http://127.0.0.1:9105 \
  --public https://site.example
```

With nginx, under a path of the site:

```nginx
location /router/ {
    auth_basic           "router";
    auth_basic_user_file /etc/nginx/router.users;

    proxy_pass         http://127.0.0.1:4800/;
    proxy_http_version 1.1;
    proxy_set_header   Host $http_host;
    proxy_set_header   Upgrade $http_upgrade;
    proxy_set_header   Connection "upgrade";
    proxy_read_timeout 1h;
}
```

Both last slashes are needed. Do not drop the `Origin` header: by it the
dashboard tells its own pages from another site's. Whoever is let in reads
every row, asks any query and saves boards.

## The boards that come with it

![Monitoring: each router's state, its quotes a second, the time to answer, its feed and its memory](pictures/monitoring.png)

![Quotes and routes: the venues routed through, why quotes were refused, the time to answer](pictures/quotes.png)

| Board | It says |
|---|---|
| Monitoring | whether each router answers, how fast, and what it warns of |
| Quotes and routes | what was asked, why some was refused, where it was routed, and the swaps built |
| Venues | the state of each venue and its program, what goes through it, and how its quotes stand against the chain |
| Trades | the router's quotes against the trades of the chain, and why a trade was not judged |
| Pools | the pools met: routed through, not priced, or traded |
| Memory and feed | what the router holds, how fresh its feed is, its holes and its calls to the node; and any series of its `/metrics` |

Trades are there where the router checks itself: its feed streams
transactions, and `selfcheck.sample` says how many it looks at. Each board
is a file you may change in the browser (**Edit**), save, copy and hand to
others; a build's own comes back when yours is deleted.

## What it keeps, and what it takes

Rows are in memory as they come and in Parquet files within a minute, and a
dashboard started again goes on from them.

| | Unless said | |
|---|---|---|
| `--data <folder>` | `~/.local/share/router-dashboard` | `none` keeps the newest rows while it runs, in half as much memory more, and no file on the disk |
| `--disk <GiB>` | 10 | past it the oldest rows go |
| `--memory <GiB>` | 1 | three eighths for each of the two queries that run at once, the rest for the newest rows and the answers |
| `--cpu <cores>` | 1 | what a query takes while it runs, and only while nothing else of the dashboard's service wants it |

`curl -s 127.0.0.1:4800/api/storage` says how much is there, and since when.

Each query runs in a process of its own, which the system holds to its memory
and which is ended after 15 seconds: one that asks for too much fails, in
words, and nothing else does. An open page's queries run one after another, so
that a board that asks a lot leaves a place to the others. Where the machine's
memory ends, the kernel ends a query first, then the dashboard, and the
router beside it last.

To have the dashboard always there, let the system start it. With systemd, in
`/etc/systemd/system/router-dashboard.service`:

```ini
[Service]
User=router
ExecStart=/opt/router-dashboard --router http://127.0.0.1:9105
MemoryMax=2G
CPUWeight=idle
OOMPolicy=continue
Restart=always
RestartSec=5

[Install]
WantedBy=multi-user.target
```

The program is one file, `target/release/router-dashboard`: the pages are in
it.

`CPUWeight=idle` lets everything else on the machine go first: without it
the system shares the cores between two services in equal parts, however
little one of them matters. Where no core is ever free the dashboard then
falls behind, and counts the events it lost.

## What it takes from the router beside it

No difference that a quote's time shows. Router and dashboard on the same two
hardware threads (Ryzen 7 1700), 200 quotes and 650 events a second:

| Open | A quote's median | 99 % within | The dashboard, of one core |
|---|---|---|---|
| no dashboard | 1.01 ms | 14.0 ms | |
| Pools, the heaviest board | 1.14 ms (+0.11 ± 0.08) | 14.0 ms (0.0 ± 1.1) | 11 % |
| Pools and Quotes together | 1.11 ms (+0.05 ± 0.05) | 13.3 ms (-0.4 ± 0.9) | 12 % |

20 stretches of 15 s of each, in turns and in random order; in brackets the
mean difference from no dashboard in the same round, and its standard error.
The quotes that waited for the node, 2 % in each state, are left out.

That is by design, with nothing to set:

- a panel is asked again when there is something new for it, once for all the
  pages that show it; a chart when its next point is whole, or after 15 s;
- a page that is hidden asks nothing, and a panel off the screen waits until
  it is scrolled to;
- all that is asked again takes a tenth of a core, whatever is open, and
  panels that take over a second each as much again at most. Past it panels
  come back less often: every 4 s with the one board above, every 8 s with
  the two, and every second or two where there is less to read.

Where even this is too much, on a machine whose cores are all taken, **run the
dashboard on another machine**: only the events' port is read from the
router's then, and the queries cost it nothing. Through SSH, on that other
machine:

```sh
ssh -N -L 9105:127.0.0.1:9105 <the router's machine>
```

and `--router http://127.0.0.1:9105` as above.

## What a panel draws

A panel is a query and a visual: **Edit** on a board, then **Add a panel**.
Each visual reads the columns by their type unless its options name them.
`$token` is a choice of the board's own (**Edit**, then **Board**): a mint.

| Visual | It reads | A query of its own |
|---|---|---|
| `stat` | one row: a number for each column | `select count(*) as quotes from quotes where at between $from and $to` |
| `table` | any rows | `select * from quotes order by at desc limit 100` |
| `line` | a time, then numbers | `select date_bin($step, at) as time, count(*) as quotes from quotes where at between $from and $to group by 1 order by 1` |
| `heatmap` | a time, where each cell begins, how much is there | `select date_bin($step, at) as time, power(2, floor(log2(micros))) as took, count(*) as quotes from quotes where at between $from and $to and micros > 0 group by 1, 2` |
| `scatter` | two numbers a row, and a word to split them by | `select amount_in / power(10, input_decimals) as gives, micros as took from quotes where at between $from and $to and input = $token` |
| `depth` | a number and how much there is up to it, and a word for each side | `select gives, sum(gives) over (order by gives) as asked from (select amount_in / power(10, input_decimals) as gives from quotes where at between $from and $to and input = $token)` |
| `candles` | a time, then columns named `open`, `high`, `low`, `close`, and `volume` if there is one | see below |

```sql
-- What a token sells for in USDC, a candle a minute.
select date_bin(interval '1 minute', at) as time,
       first_value(price order by at) as open, max(price) as high,
       min(price) as low, last_value(price order by at) as close
from (select at, (amount_out / power(10, output_decimals))
                 / (amount_in / power(10, input_decimals)) as price
      from quotes
      where at between $from and $to and amount_out > 0 and input = $token
        and output = 'EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v')
group by 1 order by 1
```

From 50,000 points or cells a chart is drawn by the graphics card where the
browser gives one (WebGPU), and on a plain canvas where it does not. The time
from one frame to the next while the panel changes size at every frame, so
that all of it is drawn each time, in Chromium at 1440 x 900 (median, and
what 95 % are within; 16.7 ms is a screen's own pace):

| | With a card (Radeon RX 470 to 590) | With none, the processor alone (Ryzen 7 1700) |
|---|---|---|
| a line of 1,000,000 points | 16.7 ms, 33 ms | 83 ms, 117 ms |
| a scatter of 1,000,000 points | 16.7 ms, 33 ms | 117 ms, 200 ms |
| a live heatmap of 100,000 cells, a new result up to four times a second | 16.7 ms, 83 ms | 33 ms, 100 ms |

Each is the middle one of three rounds, on a computer busy with other work.
The heatmap's slow frames are those that take a new result. A chart that is still
costs nothing, and a result that comes is drawn once. `data-drawn`, on each
chart's element in the page, says what drew it last and in how long.

## Ask it yourself

Every table a board reads answers SQL outside the browser too, as `csv`,
`json`, `arrow` or `parquet`; `/api/tables` lists the tables and columns:

```sh
curl -sG 127.0.0.1:4800/api/query -d format=csv --data-urlencode \
  'sql=select venue, count(*) from steps group by venue order by 2 desc'
```

An answer has 100,000 rows at most, unless `rows=` asks for more.

The files are yours too, whether the dashboard runs or not. In
[DuckDB](https://duckdb.org), or with `file('…')` in ClickHouse:

```sql
select venue, count(*)
from read_parquet('~/.local/share/router-dashboard/rows/*/steps.parquet', union_by_name = true)
group by venue;
```

(`at` is a word of DuckDB's own: write that column `"at"` there.)

For years of rows, or many people who ask at once, copy them to a database
made for it, a day at a time. In ClickHouse, with `rows` in its
`user_files`:

```sql
create table steps engine = MergeTree order by at settings allow_nullable_key = 1
  as select * from file('rows/*/steps.parquet') where at < today();
-- then, once each day after:
insert into steps
  select * from file('rows/*/steps.parquet') where at >= yesterday() and at < today();
```

## Work on it

- How the parts fit, and what each may count on: [CONTRACT.md](CONTRACT.md).
- The checks: `./check.sh`.
- With no router at hand, any program that writes the lines of the contract
  is one (`crates/store/tests/router.rs` has the smallest).
