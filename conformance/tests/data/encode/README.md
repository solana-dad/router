Routes of two legs each a caller of the router built for its own
transactions (a buy of a token through a quote asset, a sale back to SOL,
over Raydium CPMM and CLMM, Orca Whirlpool, Meteora DLMM and DBC, Raydium
LaunchLab, PumpSwap and Pump.fun pools read on mainnet), and the `swap`
instruction an earlier encoder outside this repository wrote for each:
`routes.json`, one route a line.

`config_data` is the mainnet config of the deploy that ran them, read on
2026-12-12, its admin, pending admin and fee authority zeroed and the rows
of modules outside this repository tombstoned (neither is read by an
instruction without a fee). The legs' accounts and data are the venues'
instructions as the caller built them; `allowance` is the rent the caller
let the payer lose inside the instruction; `rent` a leg's rent inside its
call that its rate is net of.

`tests/route_encode.rs` writes each with `dad_assembler::encode_swap` and
holds it to those bytes.
