//! Round trip: from the fuzzer's bytes the encoder builds a valid wire
//! (`SwapBuilder::from_entropy`), which passes the parse AND the static checks,
//! and the view gives back the same builder and the same bytes. Then a one-byte
//! mutation chosen by the fuzzer: the parser stays total, and if it accepts the
//! mutated wire it re-encodes it identically.
#![no_main]

use dad_wire::consts::MAX_ACCOUNTS;
use dad_wire::describe::describe;
use dad_wire::encode::SwapBuilder;
use dad_wire::SwapView;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    let (mutation, entropy) = match input.len() {
        0..=3 => ([0u8; 4], input),
        _ => {
            let (m, e) = input.split_at(4);
            ([m[0], m[1], m[2], m[3]], e)
        }
    };
    let b = SwapBuilder::from_entropy(entropy);
    let w = b
        .try_build(MAX_ACCOUNTS)
        .expect("from_entropy builds valid wires");
    let v = SwapView::parse(&w, MAX_ACCOUNTS).unwrap();
    assert_eq!(v.check_static(), Ok(()));
    let back = SwapBuilder::from_view(&v);
    assert_eq!(back, b);
    assert_eq!(back.build(), w);
    let keys: Vec<[u8; 32]> = (0..MAX_ACCOUNTS).map(|i| [i as u8; 32]).collect();
    assert!(describe(&w, &keys).len() > 1);

    // One mutation: position from two bytes, xor from the third, n_accounts from the fourth.
    let mut m = w.clone();
    let at = u16::from_le_bytes([mutation[0], mutation[1]]) as usize % m.len();
    m[at] ^= mutation[2].max(1);
    let n = mutation[3] as usize;
    if let Ok(v) = SwapView::parse(&m, n) {
        assert_eq!(SwapBuilder::from_view(&v).encode_unchecked(), m);
        let _ = v.check_static();
    }
});
