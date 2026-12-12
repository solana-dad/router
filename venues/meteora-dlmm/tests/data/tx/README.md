# Transactions recorded from mainnet

Each file is one transaction as the chain ran it, in `dad-decode`'s own
format (`TxBuf`, `docs/decode.md`), named by the SHA-256 of its bytes: a
test reads it with `TxBuf::named`, which refuses a file that is not its
name's. They were written from public mainnet transactions: the calls with
their heights, the log lines, and the token balances before and after.

The tests that read them say what each file is: `tests/decode.rs` (the
module's decoder: swaps of each form, a host's fee wherever it is paid, an
output that withholds a fee, liquidity put in of one mint and a position
rebalanced) and `crates/modules/tests/balances.rs` (a routed swap into a
pool of price bins, then a position opened on the same pool and liquidity
added to it, in one transaction). Recordings that name other modules are
in `conformance/transactions/meteora-dlmm/`.
