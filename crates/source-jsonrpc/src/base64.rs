//! Base64, the standard alphabet with its padding: how a node writes an
//! account's bytes, and how a byte comparison is sent to it.

use std::sync::Arc;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `bytes` as base64, padded.
pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let at = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let group = at(0) << 16 | at(1) << 8 | at(2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(group >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn sextet(c: u8) -> Option<u32> {
    match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// How many bytes `text` stands for, where it is whole groups of four;
/// whether each reads is [`decode`]'s.
fn decoded_len(text: &[u8]) -> Option<usize> {
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let pad = text
        .iter()
        .rev()
        .take(2)
        .take_while(|c| **c == b'=')
        .count();
    Some(text.len() / 4 * 3 - pad)
}

/// `text` decoded straight into the bytes an account holds, in one
/// allocation; `None` where it is not base64: a character outside the
/// alphabet, a group cut short, padding anywhere but at the end or more
/// than two of it, or bits after the last byte that are not zero.
pub(crate) fn decode(text: &str) -> Option<Arc<[u8]>> {
    let text = text.as_bytes();
    let len = decoded_len(text)?;
    let mut bytes: Arc<[u8]> = std::iter::repeat_n(0u8, len).collect();
    let out = Arc::get_mut(&mut bytes)?;
    let (groups, _) = text.as_chunks::<4>();
    let mut at = 0;
    for (g, group) in groups.iter().enumerate() {
        let pad = if g + 1 == groups.len() {
            group.iter().rev().take_while(|c| **c == b'=').count()
        } else {
            0
        };
        if pad > 2 {
            return None;
        }
        let mut word = 0u32;
        for (i, c) in group.iter().enumerate() {
            let six = if i >= 4 - pad { 0 } else { sextet(*c)? };
            word = word << 6 | six;
        }
        if pad > 0 && word & ((1 << (8 * pad)) - 1) != 0 {
            return None;
        }
        let three = [(word >> 16) as u8, (word >> 8) as u8, word as u8];
        let take = 3 - pad;
        out.get_mut(at..at + take)?.copy_from_slice(&three[..take]);
        at += take;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standard_alphabet_both_ways() {
        let cases: [(&[u8], &str); 7] = [
            (b"", ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (&[0xfb, 0xff, 0xfe], "+//+"),
        ];
        for (bytes, text) in cases {
            assert_eq!(encode(bytes), text);
            assert_eq!(decode(text).as_deref(), Some(bytes), "{text}");
        }
        let all: Vec<u8> = (0..=255).collect();
        for len in 0..all.len() {
            assert_eq!(decode(&encode(&all[..len])).as_deref(), Some(&all[..len]));
        }
    }

    #[test]
    fn what_is_not_base64_does_not_read() {
        for text in [
            "Zg=", "Zg", "Z===", "Zg==Zg==", "Zh==", "Zm9=", "Zm9v\n", "Zm-v", "=Zm9", "Zm 9",
        ] {
            assert_eq!(decode(text), None, "{text:?}");
        }
    }
}
