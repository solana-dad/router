# Recent prioritization fees recorded from mainnet

`fee-windows.txt` holds 60 windows of `getRecentPrioritizationFees`, each
the chain's last 150 slots, asked on the three accounts the router asks on
(`dad_router::build::PRICE_PROBE`, on the file's third line), one call
every 20 s, between slots 471,939,472 and 471,945,181. Each line is a
window: its first and last slot, the price a compute unit and its word
(`chain`, `floor`, `ceiling`) the rule gives it, then the window's fees in
the order of their slots. `../fee_windows.rs` holds the router's price to
them.

To record a window again:

```
curl -s https://api.mainnet-beta.solana.com -H 'content-type: application/json' -d '{
  "jsonrpc": "2.0", "id": 1, "method": "getRecentPrioritizationFees",
  "params": [["58oQChx4yWmvKdwLLZzBi4ChoCc2fqCUWBkwMihLYQo2",
              "Czfq3xZZDmsdGdUyrNLtRhGc47cXcZtLG4crryfu44zE",
              "4wTV1YmiEkRvAtNtsSGPtUrqRYQMe5SKy2uB4Jjaxnjf"]]
}'
```

The chain moves on: a window recorded again is another window, and its
price is whatever the rule makes of it.
