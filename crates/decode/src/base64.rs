//! **Base64 as the runtime writes it**: the standard alphabet, padded to
//! four characters, and nothing else.
//!
//! A program's `Program data:` line and its return data are written so.
//! The reader is strict: a character outside the alphabet, a length that
//! is not a multiple of four, padding anywhere but at the end, or bits
//! after the last byte that are not zero (a second spelling of the same
//! bytes) are refused. The runtime never writes any of these, so a text
//! that has one was not written by it.

/// The value of an alphabet's character, or `None`.
const fn value(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// How many bytes `text` reads as, or `None` where its length or its
/// padding cannot be the runtime's. The characters are read by [`decode`].
pub fn decoded_len(text: &[u8]) -> Option<usize> {
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let pad = match text {
        [.., b'=', b'='] => 2,
        [.., b'='] => 1,
        _ => 0,
    };
    Some(text.len() / 4 * 3 - pad)
}

/// **Reads `text` into the start of `out`**, and says how many bytes it
/// wrote: [`decoded_len`] of them. `None`, and `out` in any state, where
/// `text` is not the runtime's base64 or `out` is too short.
pub fn decode(text: &[u8], out: &mut [u8]) -> Option<usize> {
    let len = decoded_len(text)?;
    let out = out.get_mut(..len)?;
    let groups = text.len() / 4;
    let mut written = 0;
    for (g, chunk) in text.as_chunks::<4>().0.iter().enumerate() {
        let last = g + 1 == groups;
        // Padding only at the end of the last group: `xx==` or `xxx=`.
        let pad = if last {
            chunk.iter().rev().take_while(|&&c| c == b'=').count()
        } else {
            0
        };
        if pad > 2 {
            return None;
        }
        let mut word: u32 = 0;
        for &c in &chunk[..4 - pad] {
            word = (word << 6) | u32::from(value(c)?);
        }
        word <<= 6 * pad as u32;
        let bytes = word.to_be_bytes();
        let take = 3 - pad;
        // The bits past the last byte are zero.
        if bytes[1 + take..].iter().any(|&b| b != 0) {
            return None;
        }
        out.get_mut(written..written + take)?
            .copy_from_slice(&bytes[1..1 + take]);
        written += take;
    }
    (written == len).then_some(len)
}

#[cfg(test)]
mod tests {
    use super::{decode, decoded_len};

    fn read(text: &str) -> Option<Vec<u8>> {
        let mut out = vec![0; decoded_len(text.as_bytes())?];
        let n = decode(text.as_bytes(), &mut out)?;
        out.truncate(n);
        Some(out)
    }

    #[test]
    fn reads_what_the_runtime_writes() {
        // RFC 4648, section 10.
        for (text, bytes) in [
            ("", ""),
            ("Zg==", "f"),
            ("Zm8=", "fo"),
            ("Zm9v", "foo"),
            ("Zm9vYg==", "foob"),
            ("Zm9vYmE=", "fooba"),
            ("Zm9vYmFy", "foobar"),
        ] {
            assert_eq!(read(text).as_deref(), Some(bytes.as_bytes()), "{text}");
        }
        assert_eq!(read("+/+/").unwrap(), [0xfb, 0xff, 0xbf]);
    }

    #[test]
    fn refuses_what_it_does_not_write() {
        for text in [
            "Zg", "Zg=", "Zm9", "Z===", "====", "Zg==Zg==", "Zm9v\n", "Zm9-", "Zm_v", "Zh==",
            "Zm9=",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
        // Too little room.
        let mut out = [0u8; 2];
        assert_eq!(decode(b"Zm9v", &mut out), None);
    }
}
