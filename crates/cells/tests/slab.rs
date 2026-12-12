//! A slab never moves a value, and each number is its own place.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use dad_cells::Slab;

/// Grows `slab` to hold `len` places. A slab grows through a shared
/// reference; this takes a unique one so that the same test holds a
/// structure that cannot, as a growing list.
fn grow<T: Default>(slab: &mut Slab<T>, len: u32) {
    slab.reserve(len);
}

#[test]
fn a_value_never_moves_while_the_slab_grows() {
    let mut slab = Slab::<AtomicU64>::new();
    grow(&mut slab, 4096);
    let watched = [0u32, 1, 2047, 4095];
    let at: Vec<usize> = watched
        .iter()
        .map(|&n| {
            let place = slab.get(n).expect("reserved");
            place.store(u64::from(n) + 1, Ordering::Relaxed);
            std::ptr::from_ref(place) as usize
        })
        .collect();
    // Something else between two growths, as the writer allocates.
    let mut beside = Vec::new();
    for len in (4097..=4096 * 511).step_by(4096 * 3) {
        grow(&mut slab, len);
        beside.push(vec![0u8; 4096]);
        for (&n, &was) in watched.iter().zip(&at) {
            let place = slab.get(n).expect("still there");
            assert_eq!(
                std::ptr::from_ref(place) as usize,
                was,
                "place {n} moved when the slab grew to {len}"
            );
            assert_eq!(
                place.load(Ordering::Relaxed),
                u64::from(n) + 1,
                "place {n} lost its value"
            );
        }
    }
    assert!(beside.len() > 100);
}

#[test]
fn each_number_is_a_place_of_its_own_and_the_slab_grows_by_segments() {
    let mut slab = Slab::<AtomicU32>::new();
    assert_eq!(slab.capacity(), 0);
    assert!(slab.get(0).is_none());
    grow(&mut slab, 1);
    assert_eq!(slab.capacity(), 4096);
    grow(&mut slab, 4096);
    assert_eq!(slab.capacity(), 4096);
    grow(&mut slab, 4097);
    assert_eq!(slab.capacity(), 4096 + 8192);
    let len = 4096 * ((1 << 7) - 1);
    grow(&mut slab, len);
    assert_eq!(slab.capacity(), len);
    assert!(
        slab.get(len).is_none(),
        "a number past the slab is no place"
    );
    for n in 0..len {
        let place = slab.get(n).expect("reserved");
        assert_eq!(place.load(Ordering::Relaxed), 0, "place {n} is new");
        place.store(n, Ordering::Relaxed);
    }
    for n in 0..len {
        assert_eq!(
            slab.get(n).map(|p| p.load(Ordering::Relaxed)),
            Some(n),
            "place {n}"
        );
    }
    grow(&mut slab, 0);
    assert_eq!(slab.capacity(), len);
}
