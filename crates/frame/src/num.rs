//! **Amounts on the wire are decimal strings.** A JSON number is a double
//! for most readers, and a reserve past 2^53 would lose its last digits
//! there without an error.

use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserializer, Serializer};

/// A `u64` amount in atoms, written as a decimal string.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Atoms(pub u64);

/// A `u128` (a Q64.64 square-root price), written as a decimal string.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Big(pub u128);

/// An `i128` amount in atoms that can be below zero (a virtual reserve),
/// written as a decimal string with a leading `-` when negative.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SignedAtoms(pub i128);

impl serde::Serialize for Atoms {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&self.0)
    }
}

impl serde::Serialize for Big {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&self.0)
    }
}

impl serde::Serialize for SignedAtoms {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&self.0)
    }
}

/// `true` for digits as `Display` writes an unsigned integer: at least
/// one, all ASCII digits, and no leading zero but in `0` itself.
fn canonical(digits: &str) -> bool {
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'))
}

struct Decimal<T>(std::marker::PhantomData<T>);

impl<T: std::str::FromStr> Visitor<'_> for Decimal<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an unsigned integer as a decimal string")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<T, E> {
        // `FromStr` for the integers takes a leading `+` and leading zeros:
        // the wire never has either.
        if !canonical(v) {
            return Err(E::invalid_value(de::Unexpected::Str(v), &self));
        }
        v.parse()
            .map_err(|_| E::invalid_value(de::Unexpected::Str(v), &self))
    }
}

impl<'de> serde::Deserialize<'de> for Atoms {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_str(Decimal::<u64>(std::marker::PhantomData))
            .map(Atoms)
    }
}

impl<'de> serde::Deserialize<'de> for Big {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_str(Decimal::<u128>(std::marker::PhantomData))
            .map(Big)
    }
}

struct SignedDecimal;

impl Visitor<'_> for SignedDecimal {
    type Value = i128;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an integer as a decimal string")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<i128, E> {
        // A `-` and the digits, as `Display` writes it: never `+`, never
        // `-0`, never a leading zero.
        let digits = v.strip_prefix('-').unwrap_or(v);
        if !canonical(digits) || v == "-0" {
            return Err(E::invalid_value(de::Unexpected::Str(v), &self));
        }
        v.parse()
            .map_err(|_| E::invalid_value(de::Unexpected::Str(v), &self))
    }
}

impl<'de> serde::Deserialize<'de> for SignedAtoms {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_str(SignedDecimal).map(SignedAtoms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atoms_past_2_53_travel_as_strings_and_come_back_whole() {
        let a = Atoms(9_007_199_254_740_993);
        let s = serde_json::to_string(&a).unwrap();
        assert_eq!(s, "\"9007199254740993\"");
        assert_eq!(serde_json::from_str::<Atoms>(&s).unwrap(), a);
        let b = Big(u128::from(u64::MAX) * 3 + 1);
        let s = serde_json::to_string(&b).unwrap();
        assert_eq!(serde_json::from_str::<Big>(&s).unwrap(), b);
    }

    #[test]
    fn a_number_a_sign_or_an_empty_string_is_refused() {
        assert!(serde_json::from_str::<Atoms>("12").is_err());
        assert!(serde_json::from_str::<Atoms>("\"+12\"").is_err());
        assert!(serde_json::from_str::<Atoms>("\"\"").is_err());
        assert!(serde_json::from_str::<Atoms>("\"18446744073709551616\"").is_err());
        assert!(serde_json::from_str::<Atoms>("\"-1\"").is_err());
        // What `Display` never writes: a leading zero. Zero itself is "0".
        assert!(serde_json::from_str::<Atoms>("\"007\"").is_err());
        assert!(serde_json::from_str::<Atoms>("\"00\"").is_err());
        assert_eq!(serde_json::from_str::<Atoms>("\"0\"").unwrap(), Atoms(0));
        assert_eq!(serde_json::from_str::<Big>("\"10\"").unwrap(), Big(10));
        assert!(serde_json::from_str::<Big>("\"010\"").is_err());
        // The largest of each reads, and one past it does not.
        assert_eq!(
            serde_json::from_str::<Atoms>("\"18446744073709551615\"").unwrap(),
            Atoms(u64::MAX)
        );
        let max = format!("\"{}\"", u128::MAX);
        assert_eq!(serde_json::from_str::<Big>(&max).unwrap(), Big(u128::MAX));
        let past = format!("\"{}0\"", u128::MAX);
        assert!(serde_json::from_str::<Big>(&past).is_err());
    }

    #[test]
    fn signed_atoms_carry_their_sign_both_ways() {
        for v in [-17_584_505_556i128, 0, 17_584_505_556, i128::MIN, i128::MAX] {
            let s = serde_json::to_string(&SignedAtoms(v)).unwrap();
            assert_eq!(s, format!("\"{v}\""));
            assert_eq!(
                serde_json::from_str::<SignedAtoms>(&s).unwrap(),
                SignedAtoms(v)
            );
        }
        // A reserve written before the sign existed reads the same.
        assert_eq!(
            serde_json::from_str::<SignedAtoms>("\"17584505556\"").unwrap(),
            SignedAtoms(17_584_505_556)
        );
    }

    #[test]
    fn signed_atoms_refuse_what_display_never_writes() {
        for bad in [
            "-12", "\"\"", "\"-\"", "\"+12\"", "\"-0\"", "\"--1\"", "\"1-\"", "\" 1\"", "\"-00\"",
            "\"-01\"", "\"01\"",
        ] {
            assert!(serde_json::from_str::<SignedAtoms>(bad).is_err(), "{bad}");
        }
        let past = format!("\"{}0\"", i128::MIN);
        assert!(serde_json::from_str::<SignedAtoms>(&past).is_err());
    }
}
