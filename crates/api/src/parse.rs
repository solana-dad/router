//! **A request read, and what is answered when it is refused.**
//!
//! A quote and a build read the same fields the same way: an address, the
//! side of a swap, a slippage, the steps a route may take, the limits a
//! trade is held to. Each reader here refuses with the sentence the
//! router has always refused it with, word for word (`slippageBps above
//! 10000`, `inputMint is not a base58 address`, `swapMode "x": ExactIn |
//! ExactOut`), so a client that matches one still finds it.
//!
//! What is refused, by a reader, by the search or by the assembler, is a
//! [`Refused`]: a [`Code`], the detail its sentence is written with, and
//! what the code names (an account, the accounts being read, a measure
//! over its limit, a dust pool's number, the reds of a router that is not
//! ready). [`Refused::reply`] writes it as the body clients have always
//! received for that cause ([`Reply`]): its status, its `error`, its
//! `reason` as it was said, and the new `code` after them where the
//! answer is a decline.
//!
//! A sentence that repeats what a client wrote repeats it in ASCII: a
//! reader's here ([`quoted`], [`echoed`]), and the sentence of a request
//! that does not read as its shape at all, a body or a query read through
//! [`from_body`] and [`from_query`] ([`unread`]). A character outside
//! printable ASCII is written as its escape, and printable ASCII as it
//! was, so no answer of this crate carries text in another script than
//! the repository's English, whatever it was sent.

use serde::de::DeserializeOwned;

use dad_search::guard::{self, Against, Limits};
use dad_venue::{Address, Mode};

use crate::codes::{written, Body, Code, Reason};
use crate::dialect::Dialect;
use crate::shapes::{ErrorBody, Liquidity, LowLiquidityBody, NotReadyBody};
use crate::Said;

/// The slippage a request that names none is served with, in basis points.
pub const SLIPPAGE_BPS: u32 = 50;

/// The most a slippage may be: the whole amount.
pub const SLIPPAGE_MOST: u32 = 10_000;

/// The most steps a route takes, and what a request that names no
/// `maxHops` asks for. A request only tightens it.
pub const STEPS: u8 = 4;

// ----------------------------------------------------------- the refusal

/// **A measure over its limit**: what a trade measured, the limit it is
/// over, both in basis points, and what an impact was measured against.
/// For `reread_limit` they are counts of pools: those of the pair still
/// behind the gate, and those the request read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Over {
    pub measure: u16,
    pub limit: u16,
    pub against: Option<Against>,
}

impl Over {
    /// What a decline of the guard says of its measure, where it has one.
    pub fn of(declined: &guard::Declined) -> Option<Over> {
        match *declined {
            guard::Declined::Fee { bps, limit, .. } => Some(Over {
                measure: bps,
                limit,
                against: None,
            }),
            guard::Declined::Impact {
                bps,
                limit,
                against,
            } => Some(Over {
                measure: bps,
                limit,
                against: Some(against),
            }),
            guard::Declined::ImpactUnknown => None,
        }
    }
}

/// **Why a request is answered with no quote and no build.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub code: Code,
    /// What the sentence is written with: a request's own sentence for a
    /// `bad_request`, a venue's label for `venue_not_allowed`, the flag
    /// for `not_acknowledged`, the detail of a red. A code whose `reason`
    /// is a fixed word does not write it.
    pub detail: String,
    /// What the code names beside its words, where it names something.
    pub named: Option<Box<Named>>,
}

/// **What a refusal names beside its words.**
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Named {
    /// The account a `not_held` or `absent` decline is about.
    pub account: Option<Address>,
    /// The accounts a `fetching` decline is reading.
    pub accounts: Vec<Address>,
    /// The label of the venue a `venue_unavailable` or `trader_unread`
    /// decline is about.
    pub venue: Option<String>,
    /// A limit's decline: the measure and the limit.
    pub over: Option<Over>,
    /// A dust pair: the deepest pool's venue label, the hub and what it
    /// holds of it.
    pub liquidity: Option<Liquidity>,
    /// A router that is not ready: every red, each its sentence and its
    /// code. None: the refusal's own code is the one red.
    pub reds: Vec<Said<Code>>,
}

impl Refused {
    /// A refusal of `code`, its sentence written with `detail`.
    pub fn new(code: Code, detail: impl Into<String>) -> Refused {
        Refused {
            code,
            detail: detail.into(),
            named: None,
        }
    }

    /// A request that does not read, with today's sentence: 400
    /// `bad_request`.
    pub fn bad(detail: impl Into<String>) -> Refused {
        Refused::new(Code::BadRequest, detail)
    }

    /// A router that is not ready, with every red: 503 `not_ready`.
    pub fn not_ready(reds: Vec<Said<Code>>) -> Refused {
        let code = reds.first().map_or(Code::StoreCold, |red| red.code);
        let mut refused = Refused::new(code, "");
        refused.names().reds = reds;
        refused
    }

    /// What the refusal names, to be written: made where it named
    /// nothing.
    pub fn names(&mut self) -> &mut Named {
        self.named.get_or_insert_with(Box::default)
    }

    /// The same refusal, about `account`.
    #[must_use]
    pub fn about(mut self, account: Address) -> Refused {
        self.names().account = Some(account);
        self
    }

    /// **The answer clients receive for it**: the status of its code, and
    /// its body as that code has always been written ([`Body`]), with its
    /// `quoteId` where the request had one.
    pub fn reply(&self, dialect: &dyn Dialect, quote_id: Option<&str>) -> Reply {
        let code = self.code;
        let quote_id = quote_id.map(str::to_string);
        let reason = match code.reason() {
            Reason::Word(word) => word.to_string(),
            Reason::Sentence => dialect.sentence(code, &self.detail),
            Reason::Flag if !self.detail.is_empty() => self.detail.clone(),
            Reason::Flag | Reason::Nothing => dialect.sentence(code, ""),
        };
        let code_word = code.writes_code().then(|| code.code().to_string());
        let none = Named::default();
        let named = self.named.as_deref().unwrap_or(&none);
        let body = match code.body() {
            Body::Envelope => Written::Error(ErrorBody {
                error: code.error().to_string(),
                reason,
                quote_id,
                code: code_word,
                account: named.account.map(|a| a.to_string()),
                accounts: (!named.accounts.is_empty())
                    .then(|| named.accounts.iter().map(Address::to_string).collect()),
                venue: named.venue.clone(),
                measure: named.over.map(|o| o.measure),
                limit: named.over.map(|o| o.limit),
                against: named
                    .over
                    .and_then(|o| o.against)
                    .map(|a| a.label().to_string()),
            }),
            Body::LowLiquidity => Written::LowLiquidity(LowLiquidityBody {
                error: code.error().to_string(),
                reason,
                liquidity: named.liquidity.clone().unwrap_or(Liquidity {
                    venue: String::new(),
                    hub_mint: String::new(),
                    hub_amount: "0".to_string(),
                }),
                quote_id,
                code: code_word,
            }),
            Body::NotReady => {
                let own = [Said {
                    code,
                    name: None,
                    detail: self.detail.clone(),
                }];
                let reds: &[Said<Code>] = if named.reds.is_empty() {
                    &own
                } else {
                    &named.reds
                };
                Written::NotReady(NotReadyBody {
                    error: code.error().to_string(),
                    reasons: reds
                        .iter()
                        .map(|red| dialect.sentence(red.code, &red.detail))
                        .collect(),
                    quote_id,
                    codes: Some(
                        reds.iter()
                            .map(|red| {
                                written(red.code.code(), red.code.about(), red.name.as_deref())
                            })
                            .collect(),
                    ),
                })
            }
            Body::Text => Written::Text(reason),
            Body::Empty => Written::Empty,
        };
        Reply {
            status: code.status(),
            code,
            body,
        }
    }
}

/// **An answer that is no quote and no build**: its status, its code, and
/// its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub code: Code,
    pub body: Written,
}

/// A body, as it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    /// `{error, reason, quoteId}`, and `code` after them on a decline.
    Error(ErrorBody),
    /// `{error, reason, liquidity, quoteId, code}`.
    LowLiquidity(LowLiquidityBody),
    /// `{error, reasons, quoteId, codes}`.
    NotReady(NotReadyBody),
    /// Plain text.
    Text(String),
    /// No body.
    Empty,
}

impl Reply {
    /// The body's bytes. A body is strings and numbers, which always
    /// write: nothing is lost.
    pub fn to_vec(&self) -> Vec<u8> {
        let json = match &self.body {
            Written::Error(body) => serde_json::to_vec(body),
            Written::LowLiquidity(body) => serde_json::to_vec(body),
            Written::NotReady(body) => serde_json::to_vec(body),
            Written::Text(text) => return text.clone().into_bytes(),
            Written::Empty => return Vec::new(),
        };
        json.unwrap_or_default()
    }
}

// --------------------------------------------------------- the readers

/// **A quote's id as it is written**: sixteen hexadecimal digits, in one
/// allocation whatever the id. (`format!` starts from an empty text and
/// writes the padding of an id whose first digit is 0 before its digits:
/// the text grew from 8 bytes to 16, one allocation more on one request
/// in sixteen.)
pub fn quote_id(id: u64) -> String {
    let mut text = String::with_capacity(16);
    for byte in id.to_be_bytes() {
        text.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        text.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
    }
    text
}

/// A quote's id read back from its text, as the router has always read
/// it: hexadecimal, any case, up to sixteen digits.
pub fn read_quote_id(text: &str) -> Option<u64> {
    u64::from_str_radix(text, 16).ok()
}

/// **`field` as an address**, or `<field> is not a base58 address`.
pub fn address(text: &str, field: &str) -> Result<Address, Refused> {
    text.parse::<Address>()
        .map_err(|_| Refused::bad(format!("{field} is not a base58 address")))
}

/// **An amount kept as text**, as the router has always read one: the
/// digits, spaces around them allowed, or `not a u64: <text>`.
pub fn amount(text: &str) -> Result<u64, Refused> {
    text.trim()
        .parse::<u64>()
        .map_err(|_| Refused::bad(format!("not a u64: {}", echoed(text))))
}

/// **The side of a swap**: `ExactIn` where the request names none, and
/// each of the four spellings the router has always taken.
pub fn mode(text: Option<&str>) -> Result<Mode, Refused> {
    match text.unwrap_or("ExactIn") {
        "exactIn" | "ExactIn" => Ok(Mode::ExactIn),
        "exactOut" | "ExactOut" => Ok(Mode::ExactOut),
        other => Err(Refused::bad(format!(
            "swapMode {}: ExactIn | ExactOut",
            quoted(other)
        ))),
    }
}

/// The side's word in an answer.
pub const fn mode_word(mode: Mode) -> &'static str {
    match mode {
        Mode::ExactIn => "ExactIn",
        Mode::ExactOut => "ExactOut",
    }
}

/// **A quote's slippage**: [`SLIPPAGE_BPS`] where none is named, and no
/// more than the whole amount.
pub fn slippage(asked: Option<u32>) -> Result<u32, Refused> {
    let bps = asked.unwrap_or(SLIPPAGE_BPS);
    if bps > SLIPPAGE_MOST {
        return Err(Refused::bad("slippageBps above 10000"));
    }
    Ok(bps)
}

/// **The steps a route may take**: one for `onlyDirectRoutes`, else
/// `maxHops` between 1 and [`STEPS`], [`STEPS`] where it is not named.
pub fn steps(max_hops: Option<u8>, only_direct: Option<bool>) -> u8 {
    if only_direct == Some(true) {
        return 1;
    }
    max_hops.map_or(STEPS, |hops| hops.clamp(1, STEPS))
}

/// **What a trade is held to**: the request's limits, `defaults` (the
/// router's settings, [`Limits::DEFAULT`] unless they say otherwise) for
/// each it does not name.
pub fn limits(
    fee_bps: Option<u16>,
    impact_bps: Option<u16>,
    unknown: Option<bool>,
    defaults: Limits,
) -> Limits {
    Limits {
        fee_bps: fee_bps.unwrap_or(defaults.fee_bps),
        impact_bps: impact_bps.unwrap_or(defaults.impact_bps),
        unknown_impact: unknown.unwrap_or(defaults.unknown_impact),
    }
}

/// `asLegacyTransaction`: a legacy transaction is not served.
pub fn not_legacy(asked: Option<bool>) -> Result<(), Refused> {
    match asked {
        Some(true) => Err(Refused::bad(
            "asLegacyTransaction is not served: this router emits v1",
        )),
        _ => Ok(()),
    }
}

// ------------------------------------------------ a request that does not read

/// **A request that does not read as its shape**: 400 `bad_request`, the
/// reader's sentence as the router has always said it, with what it
/// repeats of the client's text in ASCII ([`echoed`]).
pub fn unread(error: &serde_json::Error) -> Refused {
    Refused::bad(echoed(&error.to_string()))
}

/// **A request's body, read as its shape** (a [`QuoteRequest`], a
/// [`BuildRequest`]), or what it is refused with ([`unread`]).
///
/// [`QuoteRequest`]: crate::shapes::QuoteRequest
/// [`BuildRequest`]: crate::shapes::BuildRequest
pub fn from_body<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Refused> {
    serde_json::from_slice(bytes).map_err(|error| unread(&error))
}

/// **A quote's query string, its pairs decoded, read as a quote
/// request** ([`QuoteRequest::from_query`]), or what it is refused with
/// ([`unread`]).
///
/// [`QuoteRequest::from_query`]: crate::shapes::QuoteRequest::from_query
pub fn from_query<'a>(
    pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<crate::shapes::QuoteRequest, Refused> {
    crate::shapes::QuoteRequest::from_query(pairs).map_err(|error| unread(&error))
}

// ------------------------------------------------- a client's text, again

/// **A client's text, in quotes, as the router has always repeated it**:
/// a quote and a backslash escaped, and for the rest of ASCII the same
/// bytes as before, a control as its escape (`\n`, `\0`, `\u{1}`). A
/// character past ASCII is written as its escape (`\u{fc}`).
pub fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            ' '..='~' => out.push(c),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            other => out.extend(other.escape_unicode()),
        }
    }
    out.push('"');
    out
}

/// **A client's text repeated as it is**, but for what is not printable
/// ASCII, written as its escape.
pub fn echoed(text: &str) -> String {
    if text.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            ' '..='~' => out.push(c),
            other => out.extend(other.escape_unicode()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::English;

    fn body(reply: &Reply) -> String {
        String::from_utf8(reply.to_vec()).unwrap()
    }

    #[test]
    fn todays_request_sentences_are_kept() {
        assert_eq!(
            mode(Some("Exact")).unwrap_err().detail,
            r#"swapMode "Exact": ExactIn | ExactOut"#
        );
        for spelling in ["exactIn", "ExactIn"] {
            assert_eq!(mode(Some(spelling)).unwrap(), Mode::ExactIn);
        }
        for spelling in ["exactOut", "ExactOut"] {
            assert_eq!(mode(Some(spelling)).unwrap(), Mode::ExactOut);
        }
        assert_eq!(mode(None).unwrap(), Mode::ExactIn);
        assert_eq!(slippage(None).unwrap(), 50);
        assert_eq!(slippage(Some(10_000)).unwrap(), 10_000);
        assert_eq!(
            slippage(Some(10_001)).unwrap_err().detail,
            "slippageBps above 10000"
        );
        assert_eq!(
            address("x", "inputMint").unwrap_err().detail,
            "inputMint is not a base58 address"
        );
        assert_eq!(amount(" 7 ").unwrap(), 7);
        assert_eq!(amount("7x").unwrap_err().detail, "not a u64: 7x");
        assert_eq!(steps(None, None), 4);
        assert_eq!(steps(Some(0), None), 1);
        assert_eq!(steps(Some(9), Some(false)), 4);
        assert_eq!(steps(Some(3), Some(true)), 1);
        assert_eq!(quote_id(0x5f3c_2a10_0000_0007), "5f3c2a1000000007");
        assert_eq!(quote_id(0x0f3c_2a10_0000_0007), "0f3c2a1000000007");
        assert_eq!(quote_id(7), "0000000000000007");
        assert_eq!(quote_id(u64::MAX), "ffffffffffffffff");
        assert_eq!(
            read_quote_id("5F3C2A1000000007"),
            Some(0x5f3c_2a10_0000_0007)
        );
        assert_eq!(read_quote_id("not hex"), None);
    }

    /// What a client wrote comes back in ASCII: the same bytes where it
    /// was printable ASCII, an escape where it was not.
    #[test]
    fn a_clients_text_comes_back_in_ascii() {
        // Every character of ASCII as the router repeated it, through
        // `{:?}`.
        for byte in 0u8..128 {
            let text = char::from(byte).to_string();
            assert_eq!(quoted(&text), format!("{text:?}"), "{byte}");
        }
        assert_eq!(quoted("ExactIn "), r#""ExactIn ""#);
        assert_eq!(quoted(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(quoted("\u{fc}\n"), r#""\u{fc}\n""#);
        assert_eq!(echoed("Kit Vaults"), "Kit Vaults");
        assert_eq!(echoed("Kit\u{2014}Walk"), "Kit\\u{2014}Walk");
        assert!(mode(Some("\u{fc}xact")).unwrap_err().detail.is_ascii());
    }

    /// A decline writes its code after today's reason; a request's error
    /// writes none, as it never has.
    #[test]
    fn a_decline_writes_its_code_and_a_bad_request_does_not() {
        let id = Some("5f3c2a100000000c");
        assert_eq!(
            body(&Refused::bad("slippageBps above 10000").reply(&English, id)),
            r#"{"error":"bad_request","reason":"slippageBps above 10000","quoteId":"5f3c2a100000000c"}"#
        );
        let held = Refused::new(Code::NotHeld, "x").about(Address::new_from_array([1; 32]));
        let reply = held.reply(&English, id);
        assert_eq!(reply.status, 422);
        assert_eq!(
            body(&reply),
            format!(
                r#"{{"error":"declined","reason":"missing_account","quoteId":"5f3c2a100000000c","code":"not_held","account":"{}"}}"#,
                Address::new_from_array([1; 32])
            )
        );
        let red = Refused::not_ready(vec![Said {
            code: Code::CannotAdmit,
            name: Some("store".into()),
            detail: String::new(),
        }])
        .reply(&English, id);
        assert_eq!(red.status, 503);
        assert_eq!(
            body(&red),
            r#"{"error":"not_ready","quoteId":"5f3c2a100000000c","reasons":["a part of the memory refused to admit"],"codes":["cannot_admit:store"]}"#
        );
        let alone = Refused::new(Code::BlockhashUnavailable, "").reply(&English, id);
        assert_eq!(
            body(&alone),
            r#"{"error":"not_ready","quoteId":"5f3c2a100000000c","reasons":["blockhash unavailable"],"codes":["blockhash_unavailable"]}"#
        );
        let flag = Refused::new(Code::NotAcknowledged, "migrating").reply(&English, None);
        assert_eq!(
            body(&flag),
            r#"{"error":"declined","reason":"migrating","code":"not_acknowledged"}"#
        );
        assert_eq!(
            Refused::new(Code::MethodNotAllowed, "")
                .reply(&English, None)
                .to_vec(),
            Vec::<u8>::new()
        );
    }
}
