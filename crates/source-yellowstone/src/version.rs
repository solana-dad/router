//! **What an endpoint says it can do**: its answer to `GetVersion`, one
//! text, read as abilities.
//!
//! The text is a JSON object with a `version`: an endpoint that answers
//! one speaks the protocol, and so streams what the protocol carries:
//! transactions with their token balances, block meta, each slot's
//! parent and the dead ones, the provider's counter of writes and the
//! signature of the transaction that wrote an account. Those are the
//! protocol's abilities ([`protocol`]). Its numbers (the keys and owner
//! filters a subscription takes, the largest message) are not in the
//! protocol, and stay the baseline's unless the text says otherwise.
//!
//! A provider may say more, or less, in the object `extra.abilities` of
//! the text: each of `transactions`, `block_meta`, `slot_parents`,
//! `dead_slots`, `write_order`, `cause` and `gap_notice` a boolean, and `max_keys`,
//! `max_owner_filters` and `max_message_bytes` numbers. A field of
//! another type, or a number that is no `u32`, is not read. An endpoint
//! with no such answer, or an answer that is not that object, has the
//! baseline.

use dad_source::Abilities;
use serde_json::Value;

use crate::proto::{Fields, Unreadable};

/// The method an endpoint says its version by.
pub const GET_VERSION: &str = "/geyser.Geyser/GetVersion";

/// What any endpoint that speaks the protocol streams.
pub fn protocol() -> Abilities {
    Abilities {
        transactions: true,
        block_meta: true,
        slot_parents: true,
        dead_slots: true,
        write_order: true,
        cause: true,
        ..Abilities::baseline()
    }
}

/// The text of a `GetVersionResponse`'s bytes.
pub fn text(response: &[u8]) -> Result<String, Unreadable> {
    let mut out = String::new();
    let mut fields = Fields::new(response);
    while let Some((n, v)) = fields.next()? {
        if n == 1 {
            out = v.str()?.to_string();
        }
    }
    Ok(out)
}

/// **The abilities a version's text says**; `None` where it is not the
/// object a version is.
pub fn abilities(text: &str) -> Option<Abilities> {
    let v: Value = serde_json::from_str(text).ok()?;
    let object = v.as_object()?;
    object.get("version")?;
    let mut a = protocol();
    let Some(said) = object
        .get("extra")
        .and_then(|e| e.get("abilities"))
        .and_then(Value::as_object)
    else {
        return Some(a);
    };
    for (name, flag) in [
        ("transactions", &mut a.transactions),
        ("block_meta", &mut a.block_meta),
        ("slot_parents", &mut a.slot_parents),
        ("dead_slots", &mut a.dead_slots),
        ("write_order", &mut a.write_order),
        ("cause", &mut a.cause),
        ("gap_notice", &mut a.gap_notice),
    ] {
        if let Some(b) = said.get(name).and_then(Value::as_bool) {
            *flag = b;
        }
    }
    for (name, number) in [
        ("max_keys", &mut a.max_keys),
        ("max_owner_filters", &mut a.max_owner_filters),
        ("max_message_bytes", &mut a.max_message_bytes),
    ] {
        if let Some(n) = said
            .get(name)
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
        {
            *number = n;
        }
    }
    Some(a)
}
