//! **Route tickets**: the plan a quote served, signed, so that any router
//! holding the same secret builds exactly that plan, with no state shared
//! between them, and never a quote made again in its place.
//!
//! # The format
//!
//! `base64url(body) "." base64url(HMAC-SHA256(secret, body))`, both halves
//! without padding, the body the JSON of [`TicketBody`]. A ticket lives
//! [`TTL_S`] seconds unless the router is set otherwise.
//!
//! - **version 2**: one route, in `plan`;
//! - **version 3**: the routes of a split, two to
//!   [`ROUTES_MOST`](dad_search::route::ROUTES_MOST), in `branches`, and
//!   `plan` empty;
//! - **version 4**: either of them with the route's `flags` (at least one)
//!   and what it `measured` when it was served. It is issued only for a
//!   flagged route, so versions 2 and 3 are written byte for byte as they
//!   always were, and a router that knows only 2 and 3 refuses a flagged
//!   route's ticket as malformed instead of building it with no
//!   acknowledgement ([`crate::flags`]);
//! - **version 5**: an exact-in cycle, with its `minProfit` in atoms
//!   (zero if omitted from the request), and flags and measures as in
//!   version 4 where flagged. Older builders refuse it rather than drop
//!   the floor.
//!
//! # What is verified, in the order the router has always verified it
//!
//! 1. two halves, each base64url: else `Malformed`;
//! 2. the signature: else `BadSignature`;
//! 3. the body reads, and has the shape its version is issued with (a
//!    version 2 or 3 carries no flag, a version 4 carries known flags,
//!    and version 5 signs an exact-in cycle's profit): else `Malformed`;
//! 4. it has not expired: else 409 `route_expired`;
//! 5. (a build) its mints are the request's: else `route_ticket_mismatch`;
//! 6. its routes read: the side (`ticket swapMode`), and each step's venue
//!    by a label this build has (`ticket dex`), its pool and its mints
//!    (`ticket pool`, `ticket inputMint`, `ticket outputMint`).
//!
//! Each refusal but expiry and the mints is 400 `invalid_route_ticket`,
//! its `reason` the word above, as the router has always answered it. A
//! router with no secret issues no ticket and refuses every one
//! ([`NoTickets`](crate::build::NoTickets)). [`Verifier`] gives a build
//! steps 1 to 4 and 6 apart ([`Verified`]), so that it holds the mints
//! between them.
//!
//! A version 2 whose `plan` is empty, which no router issues, is
//! `Malformed` at once, not verified and failed later in its build.
//!
//! HMAC (RFC 2104) and base64url are written here, over `dad-wire`'s
//! SHA-256.

use dad_search::guard::{Against, Impact, Measured};
use dad_search::route::Answer;
use dad_venue::{Address, Mode};

use crate::build::{Tickets, Verified};
use crate::codes::Code;
use crate::labels::Venues;
use crate::parse::{self, Refused};
use crate::quote::{self, QuoteAsk};
use crate::shapes::{PriceImpact, TicketBody, TicketFee, TicketMeasured, TicketStep};
use crate::{flags, PinnedRoute, PinnedRoutes, PinnedStep, PricedFee, Ticket};

/// The seconds a ticket lives where the router is not set otherwise.
pub const TTL_S: u64 = 60;

/// The versions this router reads: single routes, splits, flags and cycle profits.
pub const VERSIONS: [u8; 4] = [2, 3, 4, 5];

/// The block of SHA-256, which the key of an HMAC fills.
const BLOCK: usize = 64;

// ------------------------------------------------------------- the secret

/// **The secret tickets are signed with**, kept as the block an HMAC
/// pads: a key longer than a block is its digest. It is never written:
/// its `Debug` says nothing of it.
#[derive(Clone)]
pub struct Secret {
    block: [u8; BLOCK],
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Secret {
    /// The secret `key`, or none for an empty key: a ticket signed with
    /// nothing is a ticket anyone can write.
    pub fn new(key: &[u8]) -> Option<Secret> {
        if key.is_empty() {
            return None;
        }
        let mut block = [0u8; BLOCK];
        if key.len() > BLOCK {
            block[..32].copy_from_slice(&dad_wire::pda::sha256v(&[key]));
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        Some(Secret { block })
    }

    /// **HMAC-SHA256 of `message`** under this secret (RFC 2104).
    pub fn sign(&self, message: &[u8]) -> [u8; 32] {
        let pad = |byte: u8| {
            let mut out = [0u8; BLOCK];
            for (o, k) in out.iter_mut().zip(self.block) {
                *o = k ^ byte;
            }
            out
        };
        let inner = dad_wire::pda::sha256v(&[&pad(0x36), message]);
        dad_wire::pda::sha256v(&[&pad(0x5c), &inner])
    }

    /// **The ticket of `body`**: its JSON and that JSON's signature.
    /// `None` only where the body does not write, which a body of strings
    /// and numbers always does.
    pub fn issue(&self, body: &TicketBody) -> Option<String> {
        let json = serde_json::to_vec(body).ok()?;
        let signature = self.sign(&json);
        let mut out = base64url(&json);
        out.push('.');
        out.push_str(&base64url(&signature));
        Some(out)
    }
}

/// **HMAC-SHA256 of `message` under `key`**, any key, as RFC 2104 has it.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    // An empty key is a block of zeros, which `Secret::new` refuses to
    // sign tickets with; the function itself is the RFC's.
    Secret::new(key)
        .unwrap_or(Secret {
            block: [0u8; BLOCK],
        })
        .sign(message)
}

// ------------------------------------------------------------- base64url

const URL_SAFE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// **Base64url without padding.**
pub fn base64url(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        // A chunk of n bytes is n + 1 characters.
        for shift in [18, 12, 6, 0].into_iter().take(chunk.len() + 1) {
            out.push(char::from(URL_SAFE[(group >> shift) as usize & 63]));
        }
    }
    out
}

/// **Base64url without padding, read back**, as the router has always
/// read a ticket's halves: a character outside the alphabet, padding
/// among them, or a length no bytes have (one past a multiple of four)
/// does not read. The bits a last character carries past the bytes are
/// not looked at: a half is checked by the signature, not by its
/// spelling.
pub fn from_base64url(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(u32::from(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        }))
    };
    let bytes = text.as_bytes();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut group = 0u32;
        for (at, c) in chunk.iter().enumerate() {
            group |= value(*c)? << (18 - 6 * at);
        }
        // n characters are n - 1 bytes.
        out.extend_from_slice(&group.to_be_bytes()[1..chunk.len()]);
    }
    Some(out)
}

/// Whether two signatures are the same, looking at every byte.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// --------------------------------------------------------------- issuing

/// The side as a ticket writes it.
pub const fn side_word(mode: Mode) -> &'static str {
    match mode {
        Mode::ExactIn => "exactIn",
        Mode::ExactOut => "exactOut",
    }
}

/// **The body of a route served**, to be signed: the amounts the quote
/// served (the integrator's fee in them, as `/quote` answered), each
/// route's steps as the search priced them, the fee it priced, and any
/// flags or cycle profit. `None` for a step of a venue the build does not have, which a
/// search on the build's venues never answers: no ticket is issued.
pub fn body(
    found: &Answer,
    asked: &QuoteAsk,
    venues: &Venues<'_>,
    quote_id: u64,
    expires_at_unix: u64,
) -> Option<TicketBody> {
    let mut routes = Vec::with_capacity(found.routes.len());
    for route in found.routes.iter() {
        let mut steps = Vec::with_capacity(route.steps.len());
        for step in route.steps.iter() {
            steps.push(TicketStep {
                dex: venues.label(step.venue)?.to_string(),
                pool: step.pool.to_string(),
                input_mint: step.input.to_string(),
                output_mint: step.output.to_string(),
                input_amount: step.amount_in,
                output_amount: step.amount_out,
                steps: step.walk_steps.filter(|turns| *turns > 0),
            });
        }
        routes.push(steps);
    }
    if routes.is_empty() || routes.iter().any(Vec::is_empty) {
        return None;
    }
    let split = routes.len() > 1;
    let served = quote::served(found, asked);
    let (amount_in, amount_out) = (served.amount_in, served.amount_out);
    let flagged = !found.flags.is_empty();
    let (plan, branches) = if split {
        (Vec::new(), routes)
    } else {
        (routes.pop().unwrap_or_default(), Vec::new())
    };
    let min_profit = asked
        .min_profit
        .filter(|_| asked.ask.input == asked.ask.output && asked.ask.mode == Mode::ExactIn);
    if min_profit.is_some() && (split || asked.threshold(quote::served(found, asked)).is_err()) {
        return None;
    }
    Some(TicketBody {
        v: match (min_profit, flagged, split) {
            (Some(_), _, _) => 5,
            (None, true, _) => 4,
            (None, false, true) => 3,
            (None, false, false) => 2,
        },
        quote_id: parse::quote_id(quote_id),
        input_mint: asked.ask.input.to_string(),
        output_mint: asked.ask.output.to_string(),
        swap_mode: side_word(asked.ask.mode).to_string(),
        amount_in,
        amount_out,
        slippage_bps: asked.ask.slippage_bps,
        min_profit,
        expires_at_unix,
        plan,
        branches,
        platform_fee: asked.fee.map(|fee| TicketFee {
            fee_bps: fee.bps,
            fee_on_input: fee.on_input,
        }),
        flags: flags::words(found.flags),
        measured: flagged.then(|| TicketMeasured {
            fee_bps: found.measured.fee_bps,
            impact: found.measured.impact.map(|impact| PriceImpact {
                bps: impact.bps,
                against: impact.against.label().to_string(),
            }),
        }),
    })
}

// ------------------------------------------------------------- verifying

fn malformed() -> Refused {
    Refused::new(Code::InvalidRouteTicket, "Malformed")
}

/// **A ticket's body, verified**: its halves, its signature, its shape and
/// its life, steps 1 to 4 of the [module](self).
pub fn open(ticket: &str, secret: &Secret, now_unix: u64) -> Result<TicketBody, Refused> {
    let (body, signature) = ticket.split_once('.').ok_or_else(malformed)?;
    let body = from_base64url(body).ok_or_else(malformed)?;
    let signature = from_base64url(signature).ok_or_else(malformed)?;
    if !same(&secret.sign(&body), &signature) {
        return Err(Refused::new(Code::InvalidRouteTicket, "BadSignature"));
    }
    let body: TicketBody = serde_json::from_slice(&body).map_err(|_| malformed())?;
    if !issued(&body) {
        return Err(malformed());
    }
    if body.expires_at_unix < now_unix {
        return Err(Refused::new(Code::RouteExpired, ""));
    }
    Ok(body)
}

/// **Whether a body has a shape its version is issued with**: one route
/// whole (2), the routes of a split (3), either with known flags and
/// their measures (4), or an exact-in cycle with a profit floor (5).
fn issued(body: &TicketBody) -> bool {
    let one = !body.plan.is_empty() && body.branches.is_empty();
    let split = body.plan.is_empty()
        && (2..=dad_search::route::ROUTES_MOST).contains(&body.branches.len())
        && body.branches.iter().all(|route| !route.is_empty());
    let plain = body.flags.is_none() && body.measured.is_none();
    let flagged =
        body.flags.as_deref().and_then(flags::signed).is_some() && body.measured.is_some();
    match (body.v, body.min_profit) {
        (2, None) => one && plain,
        (3, None) => split && plain,
        (4, None) => (one || split) && flagged,
        (5, Some(profit)) => {
            one && (plain || flagged)
                && body.input_mint == body.output_mint
                && body.swap_mode == "exactIn"
                && dad_assembler::cycle_floor(body.amount_in, body.amount_out, profit).is_some()
        }
        _ => false,
    }
}

/// **A ticket verified, as the plan it signs**: [`open`], then
/// [`routes`].
pub fn verify(
    ticket: &str,
    secret: &Secret,
    venues: &Venues<'_>,
    now_unix: u64,
) -> Result<Ticket, Refused> {
    routes(&open(ticket, secret, now_unix)?, venues)
}

/// **A verified body, as the plan it signs**: its routes read on this
/// build's venues, step 6 of the [module](self).
pub fn routes(body: &TicketBody, venues: &Venues<'_>) -> Result<Ticket, Refused> {
    let bad = |field: &str| Refused::new(Code::InvalidRouteTicket, format!("ticket {field}"));
    let mode = match body.swap_mode.as_str() {
        "exactIn" => Mode::ExactIn,
        "exactOut" => Mode::ExactOut,
        _ => return Err(bad("swapMode")),
    };
    let lists: Vec<&Vec<TicketStep>> = if body.branches.is_empty() {
        vec![&body.plan]
    } else {
        body.branches.iter().collect()
    };
    let mut routes = Vec::with_capacity(lists.len());
    for list in lists {
        let mut steps = Vec::with_capacity(list.len());
        for step in list {
            let (_, info) = venues.named(&step.dex).ok_or_else(|| bad("dex"))?;
            steps.push(PinnedStep {
                pool: step.pool.parse().map_err(|_| bad("pool"))?,
                venue: info.id,
                input: step.input_mint.parse().map_err(|_| bad("inputMint"))?,
                output: step.output_mint.parse().map_err(|_| bad("outputMint"))?,
                amount_in: step.input_amount,
                amount_out: step.output_amount,
                walk_steps: step.steps.filter(|turns| *turns > 0),
            });
        }
        routes.push(PinnedRoute {
            steps,
            share_bps: 10_000,
        });
    }
    shares(&mut routes);
    let input: Address = body.input_mint.parse().map_err(|_| bad("inputMint"))?;
    let output: Address = body.output_mint.parse().map_err(|_| bad("outputMint"))?;
    let measured = match &body.measured {
        None => None,
        Some(measured) => Some(measured_of(measured).ok_or_else(malformed)?),
    };
    Ok(Ticket {
        version: body.v,
        routes: PinnedRoutes {
            input,
            output,
            mode,
            amount_in: body.amount_in,
            amount_out: body.amount_out,
            slippage_bps: body.slippage_bps,
            min_profit: body.min_profit,
            routes,
            fee: body.platform_fee.map(|fee| PricedFee {
                bps: fee.fee_bps,
                on_input: fee.fee_on_input,
            }),
            requested: None,
            quote_id: parse::read_quote_id(&body.quote_id).map(parse::quote_id),
        },
        flags: body
            .flags
            .as_deref()
            .and_then(flags::signed)
            .unwrap_or_default(),
        measured,
        expires_at_unix: body.expires_at_unix,
    })
}

/// The shares of a split's routes, from what each first step takes,
/// rounded, adding up to the whole ([`quote::shares_bps`]); a route alone
/// takes the whole.
fn shares(routes: &mut [PinnedRoute]) {
    let taken: Vec<u64> = routes
        .iter()
        .map(|route| route.steps.first().map_or(0, |s| s.amount_in))
        .collect();
    if routes.len() < 2 {
        return;
    }
    for (route, bps) in routes.iter_mut().zip(quote::shares_bps(&taken)) {
        route.share_bps = bps;
    }
}

/// What a version 4 measured, read back: `None` for an impact measured
/// against a price this router does not name.
fn measured_of(measured: &TicketMeasured) -> Option<Measured> {
    let impact = match &measured.impact {
        None => None,
        Some(impact) => Some(Impact {
            bps: impact.bps,
            against: against(&impact.against)?,
        }),
    };
    Some(Measured {
        fee_bps: measured.fee_bps,
        impact,
    })
}

fn against(word: &str) -> Option<Against> {
    [
        Against::Own,
        Against::Stopped,
        Against::Pair,
        Against::Stated,
    ]
    .into_iter()
    .find(|against| against.label() == word)
}

/// **What verifies the tickets of one request**: the router's secret,
/// where it has one, the build's venues, and the time of the request.
#[derive(Clone, Copy)]
pub struct Verifier<'a> {
    pub secret: Option<&'a Secret>,
    pub venues: Venues<'a>,
    pub now_unix: u64,
}

impl Tickets for Verifier<'_> {
    fn verify(&self, ticket: &str) -> Result<Verified, Refused> {
        let Some(secret) = self.secret else {
            return crate::build::NoTickets.verify(ticket);
        };
        let body = open(ticket, secret, self.now_unix)?;
        Ok(Verified {
            ticket: routes(&body, &self.venues),
            input_mint: body.input_mint,
            output_mint: body.output_mint,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// **The HMAC is RFC 4231's**: its test cases 1, 2, 3, 4, 6 and 7,
    /// the last two with a key longer than a block; case 5 truncates its
    /// output and says nothing more of the function.
    #[test]
    fn hmac_is_rfc_4231() {
        let cases: [(Vec<u8>, Vec<u8>, &str); 6] = [
            (
                vec![0x0b; 20],
                b"Hi There".to_vec(),
                "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
            ),
            (
                b"Jefe".to_vec(),
                b"what do ya want for nothing?".to_vec(),
                "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            ),
            (
                vec![0xaa; 20],
                vec![0xdd; 50],
                "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe",
            ),
            (
                (1u8..=25).collect(),
                vec![0xcd; 50],
                "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b",
            ),
            (
                vec![0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First".to_vec(),
                "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
            ),
            (
                vec![0xaa; 131],
                b"This is a test using a larger than block-size key and a larger than block-size data. The key needs to be hashed before being used by the HMAC algorithm.".to_vec(),
                "9b09ffa71b942fcb27635fbcd5b0e944bfdc63644f0713938a7f51535c3a35e2",
            ),
        ];
        for (key, message, mac) in cases {
            assert_eq!(hex(&hmac_sha256(&key, &message)), mac);
            assert_eq!(hex(&Secret::new(&key).unwrap().sign(&message)), mac);
        }
        // A key of one block is used as it is, one byte more is hashed:
        // against another implementation (Python's `hmac`).
        let message = b"a key of a block is used as it is";
        for (len, mac) in [
            (
                63,
                "16d8d2ed139eb098f30aa89643fb76a3adf95ed05e33704e4d937cfe1dd85eac",
            ),
            (
                64,
                "eb07791937d6853e5bf753b1487cf3d4f754e570fe04f0ca58622a9fd22706eb",
            ),
            (
                65,
                "920d41be12973549b6186ec1f22a35ee1b0c307f6232c5f19a2720e63ecf91d8",
            ),
        ] {
            let key: Vec<u8> = (0..len).map(|i| ((i * 7 + 3) % 256) as u8).collect();
            assert_eq!(hex(&Secret::new(&key).unwrap().sign(message)), mac, "{len}");
        }
        assert!(Secret::new(b"").is_none());
        assert_eq!(format!("{:?}", Secret::new(b"Jefe").unwrap()), "Secret(..)");
    }

    /// Base64url of every length and every byte comes back; padding, the
    /// standard alphabet's two characters and a length of 4n + 1 do not
    /// read.
    #[test]
    fn base64url_round_trips_and_refuses_what_is_not() {
        for n in 0..40usize {
            let bytes: Vec<u8> = (0..n).map(|i| (i * 37 + 250) as u8).collect();
            let text = base64url(&bytes);
            assert_eq!(text.len(), (n * 4).div_ceil(3));
            assert_eq!(from_base64url(&text).unwrap(), bytes);
        }
        let every: Vec<u8> = (0..=255).collect();
        assert_eq!(from_base64url(&base64url(&every)).unwrap(), every);
        assert_eq!(base64url(b"\xfb\xff"), "-_8");
        assert_eq!(base64url(b""), "");
        for text in ["a", "abcde", "a+b", "a/b", "ab==", "ab c", "\u{e9}a"] {
            assert!(from_base64url(text).is_none(), "{text}");
        }
    }
}
