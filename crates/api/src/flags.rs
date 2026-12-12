//! **The flags of a route, and what acknowledges them.**
//!
//! A route the search served only because the request raised a limit
//! (`fee_over_limit`, `impact_over_limit`), or accepted an impact nothing
//! measures (`impact_unknown`), or whose pair is moving to a new pool
//! (`migrating`), carries those flags ([`Flags`]). It is built only where
//! the build request acknowledges every one of them by its word
//! (`acknowledge`); else it is declined, 422 `declined`, `reason` the
//! first flag not acknowledged in the order of [`Flags::LABELS`], `code`
//! `not_acknowledged` ([`check`]).
//!
//! Where a plan's flags come from is the plan's own, never a word a
//! client sent beside it:
//!
//! - a ticket's are signed with its route ([`crate::ticket`]), and a
//!   ticket that carries a flag is of a version a router that does not
//!   know flags refuses;
//! - a `quoteResponse` sent back carries words its client can edit (a
//!   flag left out, a fee taken away), so its flags are not read from it:
//!   the caller recomputes them with the guard on the state it holds;
//! - a pair's are those of the quote made for the build.
//!
//! A word `acknowledge` names that is no flag acknowledges nothing, and a
//! word acknowledged that the route does not carry is not asked for.

use dad_search::route::Flags;

use crate::codes::Code;
use crate::parse::Refused;

/// **Whether a route carrying `flags` may be built for a request that
/// acknowledged `acknowledged`**: every flag acknowledged, else the
/// decline of the first that is not, its word in `reason`.
pub fn check(flags: Flags, acknowledged: Flags) -> Result<(), Refused> {
    for (flag, word) in Flags::ALL.into_iter().zip(Flags::LABELS) {
        if flags.has(flag) && !acknowledged.has(flag) {
            return Err(Refused::new(Code::NotAcknowledged, word));
        }
    }
    Ok(())
}

/// **The flags as an answer writes them**: their words in the order of
/// [`Flags::LABELS`], or nothing where there is none, so that an answer
/// with no flag is written as it always was.
pub fn words(flags: Flags) -> Option<Vec<String>> {
    (!flags.is_empty()).then(|| flags.labels().map(str::to_string).collect())
}

/// **Flags signed in a ticket, read back**: every word a flag, none twice,
/// at least one. `None` for anything else: a signed word this router does
/// not know is a flag it cannot ask to be acknowledged, so the ticket is
/// not one to build from.
pub fn signed(words: &[String]) -> Option<Flags> {
    let mut flags = Flags::NONE;
    for word in words {
        let at = Flags::LABELS.iter().position(|label| label == word)?;
        let flag = *Flags::ALL.get(at)?;
        if flags.has(flag) {
            return None;
        }
        flags = flags.with(flag);
    }
    (!flags.is_empty()).then_some(flags)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::English;

    fn said(refused: Refused) -> String {
        String::from_utf8(refused.reply(&English, None).to_vec()).unwrap()
    }

    /// Every flag carried must be acknowledged; the first one missing is
    /// the reason, in the order of the labels, whatever else was sent.
    #[test]
    fn a_route_is_built_only_with_every_flag_acknowledged() {
        let all = Flags::ALL.iter().fold(Flags::NONE, |all, f| all.with(*f));
        assert!(check(Flags::NONE, Flags::NONE).is_ok());
        assert!(check(Flags::NONE, all).is_ok());
        assert!(check(all, all).is_ok());
        for (at, flag) in Flags::ALL.into_iter().enumerate() {
            let refused = check(flag, Flags::NONE).unwrap_err();
            assert_eq!(refused.code, Code::NotAcknowledged);
            assert_eq!(refused.detail, Flags::LABELS[at]);
            // Acknowledging every other flag does not acknowledge this one.
            let others = Flags::ALL
                .iter()
                .filter(|f| **f != flag)
                .fold(Flags::NONE, |all, f| all.with(*f));
            assert_eq!(check(flag, others).unwrap_err().detail, Flags::LABELS[at]);
            assert!(check(flag, flag).is_ok());
        }
        let both = Flags::IMPACT_UNKNOWN.with(Flags::MIGRATING);
        assert_eq!(
            said(check(both, Flags::NONE).unwrap_err()),
            r#"{"error":"declined","reason":"impact_unknown","code":"not_acknowledged"}"#
        );
        assert_eq!(
            said(check(both, Flags::IMPACT_UNKNOWN).unwrap_err()),
            r#"{"error":"declined","reason":"migrating","code":"not_acknowledged"}"#
        );
    }

    /// A signed list reads only as flags: an unknown word, a word twice,
    /// or no word is no list of flags.
    #[test]
    fn signed_words_read_only_as_flags() {
        let list = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert_eq!(
            signed(&list(&["fee_over_limit", "migrating"])),
            Some(Flags::FEE_OVER_LIMIT.with(Flags::MIGRATING))
        );
        assert_eq!(
            signed(&list(&["migrating", "fee_over_limit"])),
            signed(&list(&["fee_over_limit", "migrating"]))
        );
        for unread in [
            &[][..],
            &["fee_over_limit", "fee_over_limit"][..],
            &["Migrating"][..],
            &["impact_unknown", "trap"][..],
        ] {
            assert_eq!(signed(&list(unread)), None, "{unread:?}");
        }
        for flags in [
            Flags::FEE_OVER_LIMIT,
            Flags::IMPACT_OVER_LIMIT.with(Flags::IMPACT_UNKNOWN),
        ] {
            let written = words(flags).unwrap();
            assert_eq!(signed(&written), Some(flags));
        }
        assert_eq!(words(Flags::NONE), None);
    }
}
