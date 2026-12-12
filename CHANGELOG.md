# Changelog

What changed in each release of the repository's crates. The format is
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crates
follow [semantic versioning](https://semver.org/).

## Unreleased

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
