<!-- What changes and why, in a few lines. Link the issue. -->

## Checks

- [ ] `checks/gate.sh` is green, or the lanes of the crates touched are.
- [ ] Every commit is signed off (`git commit -s`).
- [ ] No new dependency, no `unsafe`.

## A new protocol

Delete this section if the pull request adds none. The review starts
from this list ([adding a protocol](../docs/add-a-protocol.md#8-what-the-review-reads)).

- [ ] Conformance green on every case; the module's proof file holds all
      seven points, nothing skipped.
- [ ] The cases cover both directions and the edge shapes, and
      `conformance/README.md` says what each is.
- [ ] A pool opens from its program's account alone; every account a
      quote reads is listed by `reads`; nothing is guessed.
- [ ] No panic on any bytes.
- [ ] The registry number is new, and no other line of
      `crates/modules/tests/venue-ids.txt` changed.
- [ ] `pins_output` and `signer_bound_output` are what the program did
      in the bench.
- [ ] The crate's page says what the module refuses where the program
      would trade, and every exception with its bound.
