# Transactions recorded from mainnet

Each file is one transaction as the chain ran it, in `dad-decode`'s own
format (`TxBuf`, `docs/decode.md`), named by the SHA-256 of its bytes: a
test reads it with `TxBuf::named`, which refuses a file that is not its
name's. They were written from `getTransaction` answers of public mainnet
transactions: the calls with their heights and the balances before and
after. Their log lines are left out: the decoder reads the calls alone,
and a feed that keeps no logs for such a transaction hands it over so.

The tests (`tests/decode.rs`) and the perf rows (`perf/tests/decode.rs`)
say what each file is where they read it: the program's trades of its three
instruction families, on curves quoted in SOL and in a token; a Mayhem
coin's create and its agent's trades; creates, with a creator's buy and with
co-signers' buys; a buy that empties its curve and the migration after; a
coin that pays cashback; trades routed through other programs; a failed
create.
