# Changelog

What changed in each release of the repository's crates. The format is
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crates
follow [semantic versioning](https://semver.org/).

## Unreleased

- `selfcheck.kept_mib` (8 by default) sizes the memory the self-check keeps
  the states before trades in (`index.before`), until now a fixed 8 MiB.
  A router that keeps more pools (a lower `selfcheck.sample`) or sees many
  trades lost most of its fills to `not_kept` at that size.
- The self-check no longer judges a decoded swap after a call of the
  pool's program on the same pool earlier in its transaction (liquidity
  taken out, then a sale): it counts it `other_call`, as it did a fill read
  from the balances. Judged on the state from before the transaction, such
  a swap read as a model over-quote of several times its fill.
- The self-check no longer judges a fill whose state before lacks a write
  of the slot before that the feed streamed after the fill's transaction:
  where a publish of an earlier slot is kept after the fill's first, it
  counts the fill `other_writer`. Judged on that state, a pool that prices
  on its own account read as a model quote 1 to 2% off its fill.

## 0.1.0

The first public release: the eighteen protocol modules of `venues/`, the
router (`bin/router`) and its crates, the trade decoder, the `swap`
program's source, the conformance proofs, the `dad` tool, `perf/`,
`replay/` and `seam/`, as the README describes them.

- `dad_assembler::encode_swap`: the one `swap` program instruction of a
  route whose legs and transaction the caller builds, written by the code
  `build` writes its own with and held to the same rules; `SwapConfig`
  reads a deploy's config as the program does (pause, rows, fee and slack
  ceilings, refused Token-2022 extensions). `encode_swap_in` takes the
  caller's memory of the associated accounts derived, for a hot path.
- A quote is split over up to four routes where that pays a basis point
  more than one, by default (`allowSplit` says `false` to keep one route),
  with an integrator's fee taken route by route; a pool that cannot take
  the whole amount takes the share it fills. `route.split = off` serves
  no split.
- A module is experimental or stable (`Module::experimental`): an
  experimental one is off unless `profile.experimental` names it. Every
  module of `dad_modules::public()` is stable.
- `perf`'s `versus`: our quotes against a reference's (Jupiter's public
  quote API by default), pair by pair and size by size, run by hand.
