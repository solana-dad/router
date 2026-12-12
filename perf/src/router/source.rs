//! **The feed's frames**: what reading one update of a Yellowstone
//! stream costs (`dad_source_yellowstone::update::read`), one kind at a
//! time, on made-up frames of the sizes a stream carries. An account's
//! data is copied once, into the `Arc<[u8]>` the router keeps: one
//! allocation of its size, and nothing else is allocated for it.
//!
//! A transaction is the costly kind: about 6 µs in release against a
//! budget of 3 µs, accepted for now, as the feed reads on a thread of its
//! own and a thousand transactions a second are 1 % of a core. Of a
//! swap's 6 µs, its two token balances' texts read as addresses are
//! about 1.4 µs (a text given twice in a frame is read once), its 23
//! allocations about 0.5 µs, and the rest the decoder's two passes over
//! the message and two over the meta.

use std::hint::black_box;

use dad_source_yellowstone::proto::Out;
use dad_source_yellowstone::update::read;
use dad_venue::Address;

use crate::ops::Op;

fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

/// A `SubscribeUpdate` of one kind, with the filter's name a server
/// puts in front.
fn update(f: impl FnOnce(&mut Out)) -> Vec<u8> {
    let mut out = Out::new();
    out.bytes(1, b"owner0");
    f(&mut out);
    out.buf
}

/// An account update of `len` bytes of data, with its signature.
pub fn account(len: usize) -> Vec<u8> {
    update(|u| {
        u.message(2, |a| {
            a.message(1, |i| {
                i.bytes(1, key(1).as_ref());
                i.varint(2, 2_039_280);
                i.bytes(3, key(2).as_ref());
                i.varint(5, u64::MAX);
                i.bytes(6, &vec![7; len]);
                i.varint(7, 1_234_567_890);
                i.bytes(8, &[3; 64]);
            });
            a.varint(2, 300_000_000);
        })
    })
}

/// A slot's news with its parent.
pub fn slot() -> Vec<u8> {
    update(|u| {
        u.message(3, |s| {
            s.varint(1, 300_000_001);
            s.varint(2, 300_000_000);
            s.varint(3, 1);
        })
    })
}

/// A block's meta.
pub fn block_meta() -> Vec<u8> {
    update(|u| {
        u.message(7, |m| {
            m.varint(1, 300_000_000);
            m.bytes(2, key(4).to_string().as_bytes());
            m.message(4, |t| t.varint(1, 1_700_000_000));
            m.message(5, |h| h.varint(1, 280_000_000));
        })
    })
}

/// A server's ping.
pub fn ping() -> Vec<u8> {
    update(|u| u.message(6, |_| {}))
}

fn balance(at: u32, amount: &str) -> impl FnOnce(&mut Out) + '_ {
    move |b: &mut Out| {
        b.varint(1, u64::from(at));
        b.bytes(2, key(30).to_string().as_bytes());
        b.message(3, |a| {
            a.varint(2, 6);
            a.bytes(3, amount.as_bytes());
        });
        b.bytes(4, key(31).to_string().as_bytes());
        b.bytes(5, key(32).to_string().as_bytes());
    }
}

/// A swap as a stream carries it: one signer, 12 static keys and two
/// loaded, a compute-budget pair, the swap and a transfer at the top, six
/// inner instructions under the swap, two vaults' balances before and
/// after, and logs.
pub fn transaction() -> Vec<u8> {
    update(|u| {
        u.message(4, |t| {
            t.message(1, |i| {
                i.bytes(1, &[5; 64]);
                i.message(3, |tx| {
                    tx.bytes(1, &[5; 64]);
                    tx.message(2, |m| {
                        m.message(1, |h| {
                            h.varint(1, 1);
                            h.varint(3, 5);
                        });
                        for k in 10..22 {
                            m.bytes(2, key(k).as_ref());
                        }
                        m.bytes(3, &[0; 32]);
                        for (program, accounts, data) in [
                            (8u64, &[][..], &[2, 0, 0, 1, 0][..]),
                            (8, &[], &[3, 0, 0, 0, 0, 0, 0, 0, 0]),
                            (9, &[0, 1, 2, 3, 4, 5, 6, 7, 12, 13], &[1; 24]),
                            (10, &[0, 2], &[2; 12]),
                        ] {
                            m.message(4, |ix| {
                                ix.varint(1, program);
                                ix.bytes(2, accounts);
                                ix.bytes(3, data);
                            });
                        }
                        m.varint(5, 1);
                        m.message(6, |l| {
                            l.bytes(1, key(40).as_ref());
                            l.bytes(2, &[1]);
                            l.bytes(3, &[2]);
                        });
                    });
                });
                i.message(4, |meta| {
                    meta.varint(2, 5_000);
                    for _ in 0..14 {
                        meta.varint(3, 1_000_000);
                        meta.varint(4, 999_000);
                    }
                    meta.message(5, |g| {
                        g.varint(1, 2);
                        for n in 0..6u64 {
                            g.message(2, |ix| {
                                ix.varint(1, 10 + n % 2);
                                ix.bytes(2, &[1, 3, 5]);
                                ix.bytes(3, &[3; 9]);
                                ix.varint(4, 2 + n % 2);
                            });
                        }
                    });
                    for n in 0..12 {
                        meta.bytes(6, format!("Program log: instruction {n}").as_bytes());
                    }
                    meta.message(7, balance(3, "1000000"));
                    meta.message(7, balance(4, "2000000"));
                    meta.message(8, balance(3, "900000"));
                    meta.message(8, balance(4, "2100000"));
                    meta.bytes(12, key(41).as_ref());
                    meta.bytes(13, key(42).as_ref());
                    meta.varint(16, 120_000);
                });
                i.varint(5, 412);
            });
            t.varint(2, 300_000_000);
        })
    })
}

/// The account sizes measured: a token account and a pool's.
pub const ACCOUNT_SIZES: [usize; 2] = [165, 1_544];

/// Adds the feed's operations: one frame of each kind read.
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    for len in ACCOUNT_SIZES {
        let frame = account(len);
        if read(&frame).is_err() {
            return Err(format!("an account frame of {len} bytes does not read"));
        }
        ops.push(Op::new(
            format!("source.frame.account.{len}"),
            format!(
                "an account update of {len} bytes of data, {} bytes",
                frame.len()
            ),
            move |_| {
                let _ = black_box(read(black_box(&frame)));
            },
        ));
    }
    for (name, frame) in [
        ("slot", slot()),
        ("block_meta", block_meta()),
        ("ping", ping()),
        ("transaction", transaction()),
    ] {
        if read(&frame).is_err() {
            return Err(format!("the {name} frame does not read"));
        }
        ops.push(Op::new(
            format!("source.frame.{name}"),
            format!("a {} update, {} bytes", name.replace('_', " "), frame.len()),
            move |_| {
                let _ = black_box(read(black_box(&frame)));
            },
        ));
    }
    Ok(())
}
