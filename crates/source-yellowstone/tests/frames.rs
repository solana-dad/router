//! The frames read by hand-made bytes: each kind as its fields say, what
//! does not read refused and never read as a default, and a stream's
//! messages the same however its bytes are cut. That they decode as the
//! published types decode them is proved in `replay/`, which links them.

use dad_source::{BalanceWrite, IxSeen, WriteOrder};
use dad_source_yellowstone::proto::{put_varint, Out};
use dad_source_yellowstone::update::{account_key, read, BlockMeta, SlotUpdate, Status, Update};
use dad_source_yellowstone::{Frames, Piece};
use dad_venue::Address;

fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

fn update(f: impl FnOnce(&mut Out)) -> Vec<u8> {
    let mut out = Out::new();
    out.bytes(1, b"a filter");
    f(&mut out);
    out.buf
}

fn account(data: &[u8], signature: Option<&[u8]>) -> Vec<u8> {
    update(|u| {
        u.message(2, |a| {
            a.message(1, |i| {
                i.bytes(1, key(1).as_ref());
                i.varint(2, 5_000);
                i.bytes(3, key(2).as_ref());
                i.varint(4, 1);
                i.varint(5, 7);
                i.bytes(6, data);
                i.varint(7, 42);
                if let Some(s) = signature {
                    i.bytes(8, s);
                }
            });
            a.varint(2, 300);
            // The state a session opens with names no transaction here.
            a.varint(3, u64::from(signature.is_none()));
        })
    })
}

#[test]
fn an_account_is_read_with_its_order_and_cause() {
    let sig: Vec<u8> = (0..64).collect();
    let Update::Account(a) = read(&account(&[1, 2, 3], Some(&sig))).expect("it reads") else {
        panic!("an account")
    };
    assert_eq!(a.write.key, key(1));
    assert_eq!(a.write.owner, key(2));
    assert_eq!((a.write.lamports, a.write.slot), (5_000, 300));
    assert_eq!(&*a.write.data, &[1, 2, 3]);
    assert_eq!(
        a.write.order,
        WriteOrder::UNKNOWN,
        "of the session it comes in"
    );
    assert_eq!(a.write.cause, Some([0, 1, 2, 3, 4, 5, 6, 7]));
    assert_eq!((a.write_version, a.startup), (42, false));
    let Update::Account(a) = read(&account(&[], None)).expect("it reads") else {
        panic!("an account")
    };
    assert_eq!((a.write.cause, a.write.data.len()), (None, 0));
    assert!(a.startup);
}

#[test]
fn what_does_not_read_is_refused_and_never_a_default() {
    let no_key = update(|u| u.message(2, |a| a.message(1, |i| i.bytes(3, key(2).as_ref()))));
    assert!(read(&no_key).is_err(), "an account without its address");
    let short = update(|u| {
        u.message(2, |a| {
            a.message(1, |i| {
                i.bytes(1, &[1; 31]);
                i.bytes(3, key(2).as_ref());
            })
        })
    });
    assert!(read(&short).is_err(), "an address of 31 bytes");
    assert!(
        read(&update(|u| u.message(2, |_| {}))).is_err(),
        "no account"
    );
    assert!(
        read(&account(&[1], Some(&[1; 63]))).is_err(),
        "a signature of 63 bytes"
    );
    let full = account(&[1, 2, 3], None);
    // Cut inside the account, after the filter's name (ten bytes): never
    // an account read short, nor nothing.
    assert_eq!(read(&full[..10]), Ok(Update::Other));
    for cut in 11..full.len() {
        assert!(read(&full[..cut]).is_err(), "cut at {cut}");
    }
    // A slot number written as bytes.
    let wrong = update(|u| u.message(3, |s| s.bytes(1, &[1])));
    assert!(read(&wrong).is_err());
    // A varint of eleven bytes; one past 64 bits.
    let mut long = vec![0x08];
    long.extend([0xff; 10]);
    long.push(0x01);
    assert!(read(&long).is_err());
    let mut past = vec![0x08];
    past.extend([0xff; 9]);
    past.push(0x02);
    assert!(read(&past).is_err());
    // A field this version does not know is skipped.
    let mut later = full.clone();
    later.extend([0x98, 0x06, 0x01]);
    assert_eq!(read(&later), read(&full));
}

#[test]
fn the_other_kinds_read_as_their_fields_say() {
    let slot = update(|u| {
        u.message(3, |s| {
            s.varint(1, 77);
            s.varint(2, 75);
            s.varint(3, 6);
            s.bytes(4, b"dead");
        })
    });
    assert_eq!(
        read(&slot).expect("it reads"),
        Update::Slot(SlotUpdate {
            slot: 77,
            parent: Some(75),
            status: Status::Dead
        })
    );
    let first = update(|u| u.message(3, |s| s.varint(1, 78)));
    assert_eq!(
        read(&first).expect("it reads"),
        Update::Slot(SlotUpdate {
            slot: 78,
            parent: None,
            status: Status::Processed
        })
    );
    assert_eq!(read(&update(|u| u.message(6, |_| {}))), Ok(Update::Ping));
    assert_eq!(
        read(&update(|u| u.message(9, |p| p.varint(1, 7)))),
        Ok(Update::Pong(7))
    );
    for other in [5, 8, 10, 12, 13] {
        assert_eq!(
            read(&update(|u| u.message(other, |_| {}))),
            Ok(Update::Other)
        );
    }
    assert_eq!(read(&[]), Ok(Update::Other), "no kind");
    let hash = key(4);
    let meta = update(|u| {
        u.message(7, |m| {
            m.varint(1, 80);
            m.bytes(2, hash.to_string().as_bytes());
            m.message(4, |t| t.varint(1, 1_700_000_000));
            m.message(5, |h| h.varint(1, 66));
            m.varint(6, 79);
        })
    });
    assert_eq!(
        read(&meta),
        Ok(Update::Block(BlockMeta {
            slot: 80,
            blockhash: hash.to_bytes(),
            height: Some(66),
            unix_timestamp: Some(1_700_000_000)
        }))
    );
    let no_hash = update(|u| u.message(7, |m| m.varint(1, 80)));
    assert!(read(&no_hash).is_err(), "a block without its hash");
}

fn balance(at: u32, mint: u8, amount: &str) -> impl FnOnce(&mut Out) + '_ {
    move |b: &mut Out| {
        b.varint(1, u64::from(at));
        b.bytes(2, key(mint).to_string().as_bytes());
        b.message(3, |a| {
            a.varint(2, 6);
            a.bytes(3, amount.as_bytes());
        });
        b.bytes(4, key(20).to_string().as_bytes());
        b.bytes(5, key(21).to_string().as_bytes());
    }
}

/// A transaction of two signers (one read-only), four static keys (one
/// read-only unsigned), one key loaded writable and one read-only; two
/// instructions, the second calling two; a vault's balance before and
/// after, and one the transaction created.
fn transaction(failed: bool) -> Vec<u8> {
    update(|u| {
        u.message(4, |t| {
            t.message(1, |i| {
                i.bytes(1, &[3; 64]);
                i.varint(2, 0);
                i.message(3, |tx| {
                    tx.bytes(1, &[3; 64]);
                    tx.message(2, |m| {
                        m.message(1, |h| {
                            h.varint(1, 2);
                            h.varint(2, 1);
                            h.varint(3, 1);
                        });
                        for k in 10..14 {
                            m.bytes(2, key(k).as_ref());
                        }
                        m.bytes(3, &[0; 32]);
                        m.message(4, |ix| {
                            ix.varint(1, 3);
                            ix.bytes(2, &[0, 2]);
                            ix.bytes(3, &[9]);
                        });
                        m.message(4, |ix| {
                            ix.varint(1, 5);
                            ix.bytes(2, &[4, 2, 0]);
                            ix.bytes(3, &[8, 8]);
                        });
                        m.varint(5, 1);
                    });
                });
                i.message(4, |meta| {
                    if failed {
                        meta.message(1, |e| e.bytes(1, &[1]));
                    }
                    meta.varint(2, 5_000);
                    meta.message(5, |g| {
                        g.varint(1, 1);
                        g.message(2, |ix| {
                            ix.varint(1, 3);
                            ix.bytes(2, &[2]);
                            ix.bytes(3, &[1]);
                            ix.varint(4, 2);
                        });
                        g.message(2, |ix| {
                            ix.varint(1, 3);
                            ix.bytes(3, &[2]);
                            ix.varint(4, 3);
                        });
                    });
                    meta.bytes(6, b"a log");
                    meta.message(7, balance(2, 30, "100"));
                    meta.message(8, balance(2, 30, "40"));
                    meta.message(8, balance(4, 31, "7"));
                    meta.bytes(12, key(14).as_ref());
                    meta.bytes(13, key(15).as_ref());
                });
                i.varint(5, 9);
            });
            t.varint(2, 500);
        })
    })
}

#[test]
fn a_transaction_is_its_keys_their_writes_its_instructions_and_balances() {
    let Update::Transaction(tx) = read(&transaction(false)).expect("it reads") else {
        panic!("a transaction")
    };
    assert_eq!(
        (tx.signature, tx.slot, tx.index, tx.ok),
        ([3; 64], 500, 9, true)
    );
    let keys: Vec<Address> = (10..16).map(key).collect();
    assert_eq!(tx.keys, keys);
    assert_eq!(tx.writable, [true, false, true, false, true, false]);
    assert_eq!(tx.signers, Some(2), "the header's signers");
    let ix = |program, accounts: &[u8], data: &[u8], outer, inner, height| IxSeen {
        program,
        accounts: accounts.to_vec(),
        data: data.to_vec(),
        outer,
        inner,
        stack_height: height,
    };
    assert_eq!(
        tx.instructions,
        [
            ix(3, &[0, 2], &[9], 0, None, None),
            ix(5, &[4, 2, 0], &[8, 8], 1, None, None),
            ix(3, &[2], &[1], 1, Some(0), Some(2)),
            ix(3, &[], &[2], 1, Some(1), Some(3)),
        ]
    );
    let vault = |account, mint, amount, before| BalanceWrite {
        account,
        mint: key(mint),
        wallet: key(20),
        token_program: key(21),
        amount,
        before,
        slot: 500,
        tx_index: 9,
    };
    assert_eq!(
        tx.balances,
        [
            vault(key(12), 30, 40, Some(100)),
            vault(key(14), 31, 7, None)
        ]
    );
    let Update::Transaction(tx) = read(&transaction(true)).expect("it reads") else {
        panic!("a transaction")
    };
    assert!(!tx.ok, "it failed");
}

fn framed(message: &[u8]) -> Vec<u8> {
    let mut out = vec![0];
    out.extend((message.len() as u32).to_be_bytes());
    out.extend(message);
    out
}

#[derive(Debug, PartialEq, Eq)]
enum Owned {
    Whole(Vec<u8>),
    Over(Vec<u8>),
    Compressed,
}

fn pieces(frames: &mut Frames, chunks: &[&[u8]]) -> Vec<Owned> {
    let mut out = Vec::new();
    for chunk in chunks {
        frames.split(chunk, &mut |p| {
            out.push(match p {
                Piece::Whole(b) => Owned::Whole(b.to_vec()),
                Piece::Over(b) => Owned::Over(b.to_vec()),
                Piece::Compressed => Owned::Compressed,
            })
        });
    }
    out
}

/// **A stream's messages, however its bytes are cut**: the same pieces
/// at every cut, and one over the limit skipped but its first bytes, the
/// account's address among them.
#[test]
fn a_streams_messages_are_the_same_however_its_bytes_are_cut() {
    let small = update(|u| u.message(3, |s| s.varint(1, 9)));
    let big = account(&[7; 3_000], None);
    let over = account(&[8; 9_000], None);
    let mut bytes = framed(&small);
    bytes.extend(framed(&big));
    bytes.extend(framed(&over));
    bytes.extend(framed(&[]));
    let most = 4_096;
    let whole = pieces(&mut Frames::new(most), &[&bytes]);
    assert_eq!(whole.len(), 4);
    assert_eq!(whole[0], Owned::Whole(small.clone()));
    assert_eq!(whole[1], Owned::Whole(big));
    let Owned::Over(prefix) = &whole[2] else {
        panic!("over the limit")
    };
    assert_eq!(prefix.as_slice(), &over[..4_096]);
    assert_eq!(account_key(prefix), Some(key(1)));
    assert_eq!(whole[3], Owned::Whole(Vec::new()));
    for cut in 0..=bytes.len() {
        let (a, b) = bytes.split_at(cut);
        assert_eq!(
            pieces(&mut Frames::new(most), &[a, b]),
            whole,
            "cut at {cut}"
        );
    }
    let each: Vec<&[u8]> = bytes.chunks(1).collect();
    assert_eq!(pieces(&mut Frames::new(most), &each), whole);
    // Compressed, which is never asked for, is said.
    let mut c = framed(&small);
    c[0] = 1;
    assert_eq!(pieces(&mut Frames::new(most), &[&c]), [Owned::Compressed]);
}

#[test]
fn an_address_is_read_from_the_first_bytes_where_they_hold_it_whole() {
    let a = account(&[1; 100], None);
    assert_eq!(account_key(&a), Some(key(1)));
    // Cut inside the address, or before it: none.
    let at = a
        .windows(32)
        .position(|w| w == key(1).as_ref())
        .expect("held");
    assert_eq!(account_key(&a[..at + 31]), None);
    assert_eq!(account_key(&a[..at + 32]), Some(key(1)));
    assert_eq!(
        account_key(&update(|u| u.message(3, |s| s.varint(1, 1)))),
        None
    );
    let mut bad = Vec::new();
    put_varint(&mut bad, 0x0f);
    assert_eq!(account_key(&bad), None);
}

/// **A message field given twice is the two merged**, as the published
/// types read it: an account's info in two halves reads as one.
#[test]
fn a_message_given_twice_is_merged() {
    let halves = update(|u| {
        u.message(2, |a| {
            a.message(1, |i| {
                i.bytes(1, key(1).as_ref());
                i.varint(2, 5_000);
            });
            a.varint(2, 300);
            a.message(1, |i| {
                i.bytes(3, key(2).as_ref());
                i.bytes(6, &[1, 2, 3]);
            });
        })
    });
    let Update::Account(a) = read(&halves).expect("it reads") else {
        panic!("an account")
    };
    assert_eq!((a.write.key, a.write.owner), (key(1), key(2)));
    assert_eq!(
        (a.write.lamports, a.write.slot, &*a.write.data),
        (5_000, 300, &[1, 2, 3][..])
    );
    // The update's kind given twice: merged too.
    let twice = update(|u| {
        u.message(3, |s| s.varint(1, 9));
        u.message(3, |s| s.varint(2, 8));
    });
    assert_eq!(
        read(&twice),
        Ok(Update::Slot(SlotUpdate {
            slot: 9,
            parent: Some(8),
            status: Status::Processed
        }))
    );
}

/// **A field of a group's wire type that the protocol does not define is
/// skipped**, as the published types skip it, nested groups and all; one
/// that does not end where it began does not read.
#[test]
fn an_unknown_group_is_skipped() {
    let full = account(&[1, 2, 3], None);
    let mut with = full.clone();
    // Field 99 a group, holding a varint and a group of its own.
    with.extend([
        0x9b, 0x06, 0x08, 0x01, 0xa3, 0x06, 0x10, 0x02, 0xa4, 0x06, 0x9c, 0x06,
    ]);
    assert_eq!(read(&with), read(&full));
    let mut unended = full.clone();
    unended.extend([0x9b, 0x06, 0x08, 0x01]);
    assert!(read(&unended).is_err(), "a group that does not end");
    let mut crossed = full.clone();
    crossed.extend([0x9b, 0x06, 0xa4, 0x06]);
    assert!(read(&crossed).is_err(), "a group ended by another number");
    // Groups nested 100 deep read, with a field in the deepest; 101 do
    // not.
    let nested = |n: usize| {
        let mut b = full.clone();
        for _ in 0..n {
            b.extend([0x9b, 0x06]);
        }
        b.extend([0x08, 0x01]);
        for _ in 0..n {
            b.extend([0x9c, 0x06]);
        }
        b
    };
    assert_eq!(read(&nested(100)), read(&full));
    assert!(read(&nested(101)).is_err(), "101 groups deep");
}

fn many(keys: usize, instructions: usize) -> Vec<u8> {
    update(|u| {
        u.message(4, |t| {
            t.message(1, |i| {
                i.bytes(1, &[3; 64]);
                i.message(3, |tx| {
                    tx.message(2, |m| {
                        m.message(1, |h| h.varint(1, 1));
                        for k in 0..keys {
                            let mut b = [7; 32];
                            b[..4].copy_from_slice(&(k as u32).to_le_bytes());
                            m.bytes(2, &b);
                        }
                        for _ in 0..instructions {
                            m.message(4, |_| {});
                        }
                    });
                });
                i.message(4, |_| {});
            });
        })
    })
}

/// **A transaction holds what one can**: 256 keys at most, as its
/// instructions name keys by one byte, and at most as many instructions
/// as the runtime runs. Lists are never sized past that from a frame's
/// count of fields.
#[test]
fn a_transaction_past_what_one_can_hold_is_refused() {
    assert!(matches!(read(&many(256, 64)), Ok(Update::Transaction(_))));
    assert!(read(&many(257, 1)).is_err(), "257 keys");
    assert!(read(&many(1, 4_097)).is_err(), "4,097 instructions");
}

#[test]
fn an_in_band_gap_is_not_an_ordinary_ping() {
    let ping = |labels: &[&[u8]]| {
        let mut u = Out::new();
        for label in labels {
            u.bytes(1, label);
        }
        u.message(6, |_| {});
        read(&u.buf).unwrap()
    };
    // The accounts' hole, and the transactions' on a stream that asks for
    // them: the vaults' balances come with the transactions.
    for label in [
        b"dad-gap:processed:40:42".as_slice(),
        b"dad-tx-gap:processed:40:42",
    ] {
        let Update::Gap(gap) = ping(&[label]) else {
            panic!("the announced gap: {}", String::from_utf8_lossy(label));
        };
        assert_eq!(gap.slots(), 40..=42);
        assert_eq!(gap.cause, dad_source::GapCause::Announced);
    }
    for labels in [
        &[][..],
        &[b"dad-gap:confirmed:40:42".as_slice()],
        &[b"dad-gap:processed:42:40".as_slice()],
        &[b"dad-gap:processed:40:42:43".as_slice()],
        &[b"dad-gap:processed:40:42".as_slice(), b"other"],
        &[b"dad-tx-gap:confirmed:40:42".as_slice()],
        &[b"dad-tx-gap:processed:42:40".as_slice()],
        &[b"dad-tx-gap:processed:40".as_slice()],
        &[b"dad-tx-gap:processed:40:42".as_slice(), b"other"],
        &[b"dad-txgap:processed:40:42".as_slice()],
    ] {
        assert_eq!(ping(labels), Update::Ping);
    }
}
