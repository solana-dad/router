//! The parser is total: no input makes it panic. If it accepts, every
//! iterator yields exactly the counts of the header, the wire re-encodes
//! identically, the static checks and `describe` do not panic, and `try_build`
//! on the builder read back gives the same outcome as the static checks.
//!
//! Half of the inputs are raw bytes. The other half goes through
//! `SwapBuilder::from_entropy` and then a few mutations: the deploy gate
//! (SPEC §18.3) starts from an empty corpus (`corpus/` is not in the repo), and
//! pure noise alone does not get past the first accepted step — no
//! long chains, no builtins, no `StepIter` past step 0.
#![no_main]

use dad_wire::consts::MAX_ACCOUNTS;
use dad_wire::describe::describe;
use dad_wire::encode::SwapBuilder;
use dad_wire::SwapView;
use libfuzzer_sys::fuzz_target;

/// A 4-byte mutation: position (2), kind, value.
fn mutate(w: &mut Vec<u8>, m: &[u8]) {
    if w.is_empty() {
        return;
    }
    let at = u16::from_le_bytes([m[0], m[1]]) as usize % w.len();
    match m[2] % 4 {
        0 => w[at] ^= m[3].max(1),
        1 => w[at] = m[3],
        2 => w.insert(at, m[3]),
        _ => {
            w.remove(at);
        }
    }
}

fuzz_target!(|input: &[u8]| {
    // [sel][n][...]: sel bit0 picks the path; `n` is `n_accounts`
    // (0..=255, missing accounts are an input too).
    let [sel, n, rest @ ..] = input else {
        return;
    };
    let mut n = *n as usize;
    let structured;
    let data: &[u8] = if sel & 1 == 0 {
        rest
    } else {
        // (sel >> 1) & 7 4-byte mutations at the head, the rest is entropy;
        // bit4 clear: 64 accounts, as many as a from_entropy wire needs.
        let k = ((sel >> 1) & 7) as usize;
        let (muts, entropy) = rest.split_at((4 * k).min(rest.len()));
        let mut w = SwapBuilder::from_entropy(entropy).encode_unchecked();
        for m in muts.chunks_exact(4) {
            mutate(&mut w, m);
        }
        if sel & 0x10 == 0 {
            n = MAX_ACCOUNTS;
        }
        structured = w;
        &structured
    };
    let keys: Vec<[u8; 32]> = (0..n.min(64)).map(|i| [i as u8; 32]).collect();
    let Ok(v) = SwapView::parse(data, n) else {
        let out = describe(data, &keys);
        assert_eq!(out.len(), 1);
        return;
    };
    assert_eq!(v.claims().count(), v.n_claims() as usize);
    assert_eq!(v.lits().count(), v.n_lits() as usize);
    let mut steps = 0;
    for s in v.steps() {
        assert_eq!(s.patches().count(), s.n_patches as usize);
        assert_eq!(s.preds().count(), s.n_preds as usize);
        for p in s.patches() {
            assert!(p.off as usize + 8 <= s.data.len());
        }
        assert!(s.rate_num > 0 && s.rate_den > 0);
        assert_eq!(v.step(s.index), Some(s));
        steps += 1;
    }
    assert_eq!(steps, v.n_steps() as usize);
    let back = SwapBuilder::from_view(&v);
    assert_eq!(back.encode_unchecked(), data);
    let checked = v.check_static();
    match checked {
        Ok(()) => assert_eq!(back.try_build(n).as_deref(), Ok(data)),
        Err(e) => assert_eq!(back.try_build(n), Err(e)),
    }
    let out = describe(data, &keys);
    assert_eq!(out.len() == 1, checked.is_err());
});
