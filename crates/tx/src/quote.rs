//! **A client's quote, checked before anything is built on it.**
//!
//! The quote has the shape of the answer of Jupiter's `/quote`
//! ([`Quote`]), with one field more on each step: the turns the quote
//! walked on it (`walkSteps`), which a walking leg's compute is declared
//! on. Fields this check does not read are ignored. An amount is a
//! decimal string, written one way: no sign, no leading zero.
//!
//! [`route`] is the rule of a chain: the route starts at the quote's input
//! mint, every step starts where the one before it ended, the last ends at
//! the output mint, the amounts at the two ends are the quote's, and the
//! threshold is the one its slippage gives. It reads no pool: whether a
//! step's mints are its pool's is for whoever opens the pool.

use dad_frame::Atoms;
use dad_venue::{max_in, min_out, Mode};
use serde::{Deserialize, Serialize};
use solana_address::Address;

/// The answer of a `/quote`, as far as a build reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub input_mint: String,
    pub in_amount: Atoms,
    pub output_mint: String,
    pub out_amount: Atoms,
    /// Held to the slippage when it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_amount_threshold: Option<Atoms>,
    pub swap_mode: String,
    pub slippage_bps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_fee: Option<PlatformFee>,
    pub route_plan: Vec<PlanStep>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformFee {
    pub fee_bps: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanStep {
    pub swap_info: SwapInfo,
    /// The share of the quote's input the route this step starts takes: a
    /// split has one under 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bps: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapInfo {
    pub amm_key: String,
    pub input_mint: String,
    pub output_mint: String,
    pub in_amount: Atoms,
    pub out_amount: Atoms,
    /// The turns the quote walked on this step
    /// ([`dad_venue::Quoted::walk_steps`]). Only a step on a venue that
    /// walks has them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walk_steps: Option<u16>,
}

/// **The most steps today's build takes in a route**: what a caller
/// passes as the most ([`route`], [`routes`]) where it builds as today. A
/// caller that serves longer routes says so: the check takes the most as
/// an argument.
pub const MAX_STEPS: usize = 3;

/// A route of a quote that passed the check, its keys and amounts read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub input_mint: Address,
    pub output_mint: Address,
    pub in_amount: u64,
    pub out_amount: u64,
    /// What the slippage gives: the least output of an exact-in route,
    /// the most input of an exact-out one.
    pub threshold: u64,
    pub mode: Mode,
    pub slippage_bps: u32,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub pool: Address,
    pub input_mint: Address,
    pub output_mint: Address,
    pub in_amount: u64,
    pub out_amount: u64,
    pub walk_steps: Option<u16>,
}

/// Why a quote is not one to build on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuoteError {
    /// A field does not read, or contradicts another: which one, what it
    /// should be, what it is.
    Field {
        field: String,
        expected: String,
        got: String,
    },
    /// A split this check does not take, and the step it is about.
    Split { step: usize, detail: String },
    /// More steps than the caller takes in a route: how many, and the
    /// most.
    Steps { steps: usize, most: usize },
}

impl std::fmt::Display for QuoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            QuoteError::Field {
                field,
                expected,
                got,
            } => write!(f, "{field}: expected {expected}, got {got}"),
            QuoteError::Split { detail, .. } => f.write_str(detail),
            QuoteError::Steps { steps, most } => write!(f, "{steps} steps, at most {most}"),
        }
    }
}

impl std::error::Error for QuoteError {}

fn field(
    field: impl Into<String>,
    expected: impl Into<String>,
    got: impl Into<String>,
) -> QuoteError {
    QuoteError::Field {
        field: field.into(),
        expected: expected.into(),
        got: got.into(),
    }
}

fn key(name: String, text: &str) -> Result<Address, QuoteError> {
    text.parse::<Address>()
        .map_err(|_| field(name, "a base58 address of 32 bytes", text))
}

fn positive(name: &str, amount: Atoms) -> Result<u64, QuoteError> {
    if amount.0 == 0 {
        return Err(field(name, "a positive amount", "0"));
    }
    Ok(amount.0)
}

/// The threshold of a quote: its output lowered by the slippage when the
/// input is exact, its input raised by it when the output is.
pub fn threshold(mode: Mode, in_amount: u64, out_amount: u64, slippage_bps: u32) -> u64 {
    match mode {
        Mode::ExactIn => min_out(out_amount, slippage_bps),
        Mode::ExactOut => max_in(in_amount, slippage_bps),
    }
}

/// `true` for a step that carries less than a whole route.
fn partial(step: &PlanStep) -> bool {
    step.percent.is_some_and(|percent| percent != 100) || step.bps.is_some_and(|bps| bps != 10_000)
}

/// **The one route of a quote, checked**, of `most` steps at most. The
/// checks run in the order of their answers: a split is refused before
/// its chain is read, a route longer than `most` before any key.
pub fn route(quote: &Quote, most: usize) -> Result<Route, QuoteError> {
    route_from(quote, 0, most)
}

/// [`route`], for a route whose first step is step `place` of the quote
/// it comes from: a step is named by its place in that quote.
fn route_from(quote: &Quote, place: usize, most: usize) -> Result<Route, QuoteError> {
    if quote.route_plan.is_empty() {
        return Err(field("quoteResponse.routePlan", "at least one step", "[]"));
    }
    if let Some(step) = quote.route_plan.iter().position(partial) {
        return Err(QuoteError::Split {
            step: place + step,
            detail: "a quote split over two routes is not built: quote a single route".into(),
        });
    }
    if quote.route_plan.len() > most {
        return Err(QuoteError::Steps {
            steps: quote.route_plan.len(),
            most,
        });
    }
    let mode = match quote.swap_mode.as_str() {
        "ExactIn" => Mode::ExactIn,
        "ExactOut" => Mode::ExactOut,
        other => {
            return Err(field(
                "quoteResponse.swapMode",
                "ExactIn or ExactOut",
                other,
            ))
        }
    };
    if quote.slippage_bps > 10_000 {
        return Err(field(
            "quoteResponse.slippageBps",
            "at most 10000",
            quote.slippage_bps.to_string(),
        ));
    }
    if let Some(fee) = &quote.platform_fee {
        if fee.fee_bps > 0 {
            return Err(field(
                "quoteResponse.platformFee.feeBps",
                "0: a platform fee is not built",
                fee.fee_bps.to_string(),
            ));
        }
    }
    let input_mint = key("quoteResponse.inputMint".into(), &quote.input_mint)?;
    let output_mint = key("quoteResponse.outputMint".into(), &quote.output_mint)?;
    let in_amount = positive("quoteResponse.inAmount", quote.in_amount)?;
    let out_amount = positive("quoteResponse.outAmount", quote.out_amount)?;

    let mut steps: Vec<Step> = Vec::with_capacity(quote.route_plan.len());
    for (i, plan) in quote.route_plan.iter().enumerate() {
        let info = &plan.swap_info;
        let at = |name: &str| format!("quoteResponse.routePlan[{}].swapInfo.{name}", place + i);
        let step = Step {
            pool: key(at("ammKey"), &info.amm_key)?,
            input_mint: key(at("inputMint"), &info.input_mint)?,
            output_mint: key(at("outputMint"), &info.output_mint)?,
            in_amount: positive(&at("inAmount"), info.in_amount)?,
            out_amount: positive(&at("outAmount"), info.out_amount)?,
            walk_steps: info.walk_steps,
        };
        // The chain: the first step starts at the quote's input, every
        // other one where the one before it ended.
        let expected = steps.last().map_or(input_mint, |last| last.output_mint);
        if step.input_mint != expected {
            return Err(field(
                at("inputMint"),
                expected.to_string(),
                info.input_mint.clone(),
            ));
        }
        if step.output_mint == step.input_mint {
            return Err(field(
                at("outputMint"),
                "a mint other than the step's input",
                info.output_mint.clone(),
            ));
        }
        steps.push(step);
    }
    let (first, last) = (steps[0], steps[steps.len() - 1]);
    if last.output_mint != output_mint {
        return Err(field(
            format!(
                "quoteResponse.routePlan[{}].swapInfo.outputMint",
                place + steps.len() - 1
            ),
            output_mint.to_string(),
            last.output_mint.to_string(),
        ));
    }
    if first.in_amount != in_amount {
        return Err(field(
            "quoteResponse.inAmount",
            first.in_amount.to_string(),
            in_amount.to_string(),
        ));
    }
    if last.out_amount != out_amount {
        return Err(field(
            "quoteResponse.outAmount",
            last.out_amount.to_string(),
            out_amount.to_string(),
        ));
    }
    let threshold = threshold(mode, in_amount, out_amount, quote.slippage_bps);
    if let Some(given) = quote.other_amount_threshold {
        if given.0 != threshold {
            return Err(field(
                "quoteResponse.otherAmountThreshold",
                threshold.to_string(),
                given.0.to_string(),
            ));
        }
    }
    Ok(Route {
        input_mint,
        output_mint,
        in_amount,
        out_amount,
        threshold,
        mode,
        slippage_bps: quote.slippage_bps,
        steps,
    })
}

/// **The routes of a quote, checked**: one ([`route`]), or the two of a
/// split, each of `most` steps at most.
///
/// A split's `routePlan` is the first route's steps, then the second's. A
/// route ends at a step whose output is the quote's output mint. The first
/// step of each route carries its share (`bps`, or `percent` rounded),
/// every other step the whole. Both routes start at the quote's input and
/// end at its output, and their amounts add up to the quote's. A split is
/// exact-in, of two routes, with no platform fee. A share says which
/// steps start a route and is not read past that: the amounts are what is
/// built.
///
/// Each route's threshold is the floor its own instruction carries: the
/// first's is its output lowered by the slippage, the second's the quote's
/// floor less the first's. The two add up to the floor of the quote and
/// never under it: each lowered alone, the sum could be an atom short.
pub fn routes(quote: &Quote, most: usize) -> Result<Vec<Route>, QuoteError> {
    if !quote.route_plan.iter().any(partial) {
        return route(quote, most).map(|one| vec![one]);
    }
    let split = |step: usize, detail: &str| QuoteError::Split {
        step,
        detail: detail.to_string(),
    };
    if quote.swap_mode != "ExactIn" {
        return Err(split(0, "a split is exact-in only: quote ExactIn"));
    }
    // A new route after each step that reaches the quote's output.
    let mut parts: Vec<Vec<PlanStep>> = vec![Vec::new()];
    for (i, step) in quote.route_plan.iter().enumerate() {
        let current = parts.last_mut().expect("one route at least");
        if !current.is_empty() && partial(step) {
            return Err(split(i, "only the first step of a route carries its share"));
        }
        current.push(step.clone());
        if step.swap_info.output_mint == quote.output_mint && i + 1 < quote.route_plan.len() {
            parts.push(Vec::new());
        }
    }
    if parts.len() != 2 {
        return Err(split(
            0,
            &format!("{} routes: a split is of two", parts.len()),
        ));
    }
    if parts.iter().any(|part| !partial(&part[0])) {
        return Err(split(
            0,
            "each route of a split carries its share on its first step",
        ));
    }
    let (a_steps, b_steps) = (&parts[0], &parts[1]);
    let first_in = |part: &[PlanStep]| part[0].swap_info.in_amount.0;
    let last_out = |part: &[PlanStep]| part[part.len() - 1].swap_info.out_amount.0;
    let ins = first_in(a_steps).checked_add(first_in(b_steps));
    let outs = last_out(a_steps).checked_add(last_out(b_steps));
    // One route of the split as a quote of its own, with no share and no
    // threshold to hold it to. Its steps keep their places in the split.
    let alone = |part: &[PlanStep], first: usize| -> Result<Route, QuoteError> {
        let mut one = quote.clone();
        one.in_amount = part[0].swap_info.in_amount;
        one.out_amount = part[part.len() - 1].swap_info.out_amount;
        one.other_amount_threshold = None;
        one.route_plan = part
            .iter()
            .map(|step| PlanStep {
                swap_info: step.swap_info.clone(),
                percent: None,
                bps: None,
            })
            .collect();
        route_from(&one, first, most)
    };
    let sum = |total: Option<u64>| total.map_or("a sum within u64".to_string(), |n| n.to_string());
    if ins != Some(quote.in_amount.0) {
        return Err(field(
            "quoteResponse.inAmount",
            sum(ins),
            quote.in_amount.0.to_string(),
        ));
    }
    if outs != Some(quote.out_amount.0) {
        return Err(field(
            "quoteResponse.outAmount",
            sum(outs),
            quote.out_amount.0.to_string(),
        ));
    }
    let floor = threshold(
        Mode::ExactIn,
        quote.in_amount.0,
        quote.out_amount.0,
        quote.slippage_bps,
    );
    if let Some(given) = quote.other_amount_threshold {
        if given.0 != floor {
            return Err(field(
                "quoteResponse.otherAmountThreshold",
                floor.to_string(),
                given.0.to_string(),
            ));
        }
    }
    let a = alone(a_steps, 0)?;
    let mut b = alone(b_steps, a_steps.len())?;
    // The quote's floor less the first route's. It is never under the
    // second route's own floor and never over its output: the two outputs
    // add up to the quote's, and a sum lowered is at least the two parts
    // lowered and less than one atom more.
    b.threshold = floor.saturating_sub(a.threshold);
    Ok(vec![a, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    const WSOL: &str = "So11111111111111111111111111111111111111112";
    const MINT: &str = "5v7fUyRCNpcrASvZpCh81Wpi9BkKPQNb6Vexjjczpump";
    const CURVE: &str = "7DRTHBhRzjPD1uGFfwDYaoagvpVF58ce27YVgGkWPZs6";
    const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
    const OTHER: &str = "3ucNos4NbumPLZNWztqGHNFFgkHeRMBQAVemeeomsUxv";

    /// 0.1 SOL into a curve at 50 basis points, as a `/quote` answers it,
    /// with the fields a build does not read.
    fn quote() -> Quote {
        serde_json::from_str(&format!(
            r#"{{"inputMint":"{WSOL}","outputMint":"{MINT}",
            "inAmount":"100000000","outAmount":"35123456789","otherAmountThreshold":"34947839505",
            "swapMode":"ExactIn","slippageBps":50,"priceImpactPct":"0.01","contextSlot":7,
            "timeTaken":0.001,"platformFee":null,
            "routePlan":[{{"percent":100,"swapInfo":{{"ammKey":"{CURVE}","label":"Pump.fun",
            "inputMint":"{WSOL}","outputMint":"{MINT}","inAmount":"100000000",
            "outAmount":"35123456789","feeAmount":"0","feeMint":"{WSOL}"}}}}]}}"#
        ))
        .unwrap()
    }

    fn step(pool: &str, input: &str, output: &str, amount_in: u64, amount_out: u64) -> PlanStep {
        PlanStep {
            swap_info: SwapInfo {
                amm_key: pool.into(),
                input_mint: input.into(),
                output_mint: output.into(),
                in_amount: Atoms(amount_in),
                out_amount: Atoms(amount_out),
                walk_steps: None,
            },
            percent: None,
            bps: None,
        }
    }

    /// The field a refusal names.
    fn named(result: Result<Route, QuoteError>) -> (String, String, String) {
        match result {
            Err(QuoteError::Field {
                field,
                expected,
                got,
            }) => (field, expected, got),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_quote_of_one_step_passes_with_its_threshold() {
        let checked = route(&quote(), MAX_STEPS).unwrap();
        assert_eq!(checked.threshold, 34_947_839_505);
        assert_eq!(checked.mode, Mode::ExactIn);
        assert_eq!(
            (checked.in_amount, checked.out_amount, checked.slippage_bps),
            (100_000_000, 35_123_456_789, 50)
        );
        assert_eq!(checked.input_mint.to_string(), WSOL);
        assert_eq!(checked.output_mint.to_string(), MINT);
        assert_eq!(checked.steps.len(), 1);
        assert_eq!(checked.steps[0].pool.to_string(), CURVE);
        assert_eq!(checked.steps[0].walk_steps, None);
        // The same quote through `routes` is that one route.
        assert_eq!(routes(&quote(), MAX_STEPS), Ok(vec![checked]));
    }

    /// A threshold that is not the slippage's names both numbers; left
    /// out, it is computed. An exact-out's is its input raised.
    #[test]
    fn the_threshold_is_the_slippages() {
        let mut q = quote();
        q.other_amount_threshold = Some(Atoms(34_947_839_504));
        assert_eq!(
            named(route(&q, MAX_STEPS)),
            (
                "quoteResponse.otherAmountThreshold".into(),
                "34947839505".into(),
                "34947839504".into()
            )
        );
        q.other_amount_threshold = None;
        assert_eq!(route(&q, MAX_STEPS).unwrap().threshold, 34_947_839_505);
        q.swap_mode = "ExactOut".into();
        let out = route(&q, MAX_STEPS).unwrap();
        assert_eq!((out.mode, out.threshold), (Mode::ExactOut, 100_500_000));
        assert_eq!(threshold(Mode::ExactIn, 7, 1_000_000, 100), 990_000);
        assert_eq!(threshold(Mode::ExactOut, 1_000_000, 7, 100), 1_010_000);
        // The whole slippage: nothing is the least.
        q.swap_mode = "ExactIn".into();
        q.slippage_bps = 10_000;
        assert_eq!(route(&q, MAX_STEPS).unwrap().threshold, 0);
    }

    #[test]
    fn the_ends_and_the_amounts_are_the_quotes() {
        let mut q = quote();
        q.in_amount = Atoms(99);
        assert_eq!(
            named(route(&q, MAX_STEPS)),
            (
                "quoteResponse.inAmount".into(),
                "100000000".into(),
                "99".into()
            )
        );
        let mut q = quote();
        q.out_amount = Atoms(1);
        assert_eq!(
            named(route(&q, MAX_STEPS)),
            (
                "quoteResponse.outAmount".into(),
                "35123456789".into(),
                "1".into()
            )
        );
        let mut q = quote();
        q.output_mint = USDC.into();
        assert_eq!(
            named(route(&q, MAX_STEPS)),
            (
                "quoteResponse.routePlan[0].swapInfo.outputMint".into(),
                USDC.into(),
                MINT.into()
            )
        );
        let mut q = quote();
        q.input_mint = USDC.into();
        assert_eq!(
            named(route(&q, MAX_STEPS)),
            (
                "quoteResponse.routePlan[0].swapInfo.inputMint".into(),
                USDC.into(),
                WSOL.into()
            )
        );
        // An amount of zero, at either end or on a step.
        let mut q = quote();
        q.in_amount = Atoms(0);
        assert_eq!(named(route(&q, MAX_STEPS)).0, "quoteResponse.inAmount");
        let mut q = quote();
        q.out_amount = Atoms(0);
        assert_eq!(named(route(&q, MAX_STEPS)).0, "quoteResponse.outAmount");
        let mut q = quote();
        q.route_plan[0].swap_info.out_amount = Atoms(0);
        assert_eq!(
            named(route(&q, MAX_STEPS)),
            (
                "quoteResponse.routePlan[0].swapInfo.outAmount".into(),
                "a positive amount".into(),
                "0".into()
            )
        );
    }

    /// Two steps through USDC, the second with the turns its quote walked.
    fn two_steps() -> Quote {
        let mut q = quote();
        q.route_plan = vec![
            step(OTHER, WSOL, USDC, 100_000_000, 8_000_000),
            PlanStep {
                swap_info: SwapInfo {
                    walk_steps: Some(4),
                    ..step(CURVE, USDC, MINT, 8_000_000, 35_123_456_789).swap_info
                },
                percent: Some(100),
                bps: Some(10_000),
            },
        ];
        q
    }

    #[test]
    fn a_route_is_a_chain() {
        let checked = route(&two_steps(), MAX_STEPS).unwrap();
        assert_eq!(checked.steps.len(), 2);
        assert_eq!(checked.steps[1].walk_steps, Some(4));
        assert_eq!(checked.steps[1].input_mint.to_string(), USDC);
        // A step that does not start where the one before it ended.
        let mut q = two_steps();
        q.route_plan[1].swap_info.input_mint = MINT.into();
        assert_eq!(
            named(route(&q, MAX_STEPS)),
            (
                "quoteResponse.routePlan[1].swapInfo.inputMint".into(),
                USDC.into(),
                MINT.into()
            )
        );
        // A step that ends where it starts.
        let mut q = two_steps();
        q.route_plan[0].swap_info.output_mint = WSOL.into();
        assert_eq!(
            named(route(&q, MAX_STEPS)),
            (
                "quoteResponse.routePlan[0].swapInfo.outputMint".into(),
                "a mint other than the step's input".into(),
                WSOL.into()
            )
        );
        // Three steps are a route of today's build, four are not; four
        // are a route where the caller takes four, and five are not.
        const USDT: &str = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB";
        let mut q = quote();
        q.route_plan = vec![
            step(OTHER, WSOL, USDC, 100_000_000, 8_000_000),
            step(OTHER, USDC, USDT, 8_000_000, 7_990_000),
            step(CURVE, USDT, MINT, 7_990_000, 35_123_456_789),
        ];
        let three = route(&q, MAX_STEPS).unwrap();
        assert_eq!(three.steps.len(), 3);
        assert_eq!(three.steps[2].input_mint.to_string(), USDT);
        q.route_plan
            .insert(2, step(OTHER, USDT, USDC, 7_990_000, 7_980_000));
        q.route_plan[3].swap_info.input_mint = USDC.into();
        let four = route(&q, MAX_STEPS).unwrap_err();
        assert_eq!(four, QuoteError::Steps { steps: 4, most: 3 });
        assert_eq!(four.to_string(), "4 steps, at most 3");
        assert_eq!(MAX_STEPS, 3);
        let served = route(&q, 4).unwrap();
        assert_eq!(served.steps.len(), 4);
        assert_eq!(served.steps[3].input_mint.to_string(), USDC);
        assert_eq!(routes(&q, 4), Ok(vec![served]));
        assert_eq!(routes(&q, 3), Err(four));
        q.route_plan
            .insert(3, step(OTHER, USDC, USDT, 7_980_000, 7_970_000));
        q.route_plan[4].swap_info.input_mint = USDT.into();
        let five = route(&q, 4).unwrap_err();
        assert_eq!(five, QuoteError::Steps { steps: 5, most: 4 });
        assert_eq!(five.to_string(), "5 steps, at most 4");
    }

    #[test]
    fn the_shape_of_a_quote_is_checked_field_by_field() {
        let mut q = quote();
        q.route_plan.clear();
        assert_eq!(
            named(route(&q, MAX_STEPS)),
            (
                "quoteResponse.routePlan".into(),
                "at least one step".into(),
                "[]".into()
            )
        );
        let mut q = quote();
        q.swap_mode = "exactIn".into();
        assert_eq!(
            named(route(&q, MAX_STEPS)),
            (
                "quoteResponse.swapMode".into(),
                "ExactIn or ExactOut".into(),
                "exactIn".into()
            )
        );
        let mut q = quote();
        q.slippage_bps = 10_001;
        assert_eq!(
            named(route(&q, MAX_STEPS)),
            (
                "quoteResponse.slippageBps".into(),
                "at most 10000".into(),
                "10001".into()
            )
        );
        let mut q = quote();
        q.platform_fee = Some(PlatformFee { fee_bps: 1 });
        assert_eq!(
            named(route(&q, MAX_STEPS)),
            (
                "quoteResponse.platformFee.feeBps".into(),
                "0: a platform fee is not built".into(),
                "1".into()
            )
        );
        q.platform_fee = Some(PlatformFee { fee_bps: 0 });
        assert!(route(&q, MAX_STEPS).is_ok());
        for (name, spoil) in [
            (
                "quoteResponse.inputMint",
                (|q: &mut Quote| q.input_mint = "x".into()) as fn(&mut Quote),
            ),
            ("quoteResponse.outputMint", |q| q.output_mint = "x".into()),
            ("quoteResponse.routePlan[0].swapInfo.ammKey", |q| {
                q.route_plan[0].swap_info.amm_key = "x".into()
            }),
            ("quoteResponse.routePlan[0].swapInfo.inputMint", |q| {
                q.route_plan[0].swap_info.input_mint = "x".into()
            }),
            ("quoteResponse.routePlan[0].swapInfo.outputMint", |q| {
                q.route_plan[0].swap_info.output_mint = "x".into()
            }),
        ] {
            let mut q = quote();
            spoil(&mut q);
            assert_eq!(
                named(route(&q, MAX_STEPS)),
                (
                    name.into(),
                    "a base58 address of 32 bytes".into(),
                    "x".into()
                )
            );
        }
        assert_eq!(
            field("a.b", "one", "two").to_string(),
            "a.b: expected one, got two"
        );
    }

    /// A split is refused before its chain is read, by the step that
    /// carries the share; a step of the whole is no split.
    #[test]
    fn one_route_is_not_a_split() {
        let mut q = two_steps();
        q.route_plan[1].percent = Some(60);
        q.route_plan[0].swap_info.input_mint = "not read".into();
        assert_eq!(
            route(&q, MAX_STEPS),
            Err(QuoteError::Split {
                step: 1,
                detail: "a quote split over two routes is not built: quote a single route".into()
            })
        );
        let mut q = two_steps();
        q.route_plan[0].bps = Some(9_999);
        assert!(matches!(
            route(&q, MAX_STEPS),
            Err(QuoteError::Split { step: 0, .. })
        ));
        q.route_plan[0].bps = Some(10_000);
        q.route_plan[0].percent = Some(100);
        assert!(route(&q, MAX_STEPS).is_ok());
    }

    /// 53.85 % through the curve and 46.15 % through another pool.
    fn split() -> Quote {
        let mut q = quote();
        q.other_amount_threshold = None;
        q.out_amount = Atoms(65_123_456_790);
        q.route_plan = vec![
            PlanStep {
                bps: Some(5_385),
                percent: Some(54),
                ..step(CURVE, WSOL, MINT, 53_850_000, 35_123_456_789)
            },
            PlanStep {
                bps: Some(4_615),
                percent: Some(46),
                ..step(OTHER, WSOL, MINT, 46_150_000, 30_000_000_001)
            },
        ];
        q
    }

    /// The two routes of a split, each with its own floor, the two adding
    /// up to the quote's.
    #[test]
    fn a_split_is_two_routes_whose_floors_add_up_to_the_quotes() {
        let q = split();
        assert!(matches!(
            route(&q, MAX_STEPS),
            Err(QuoteError::Split { step: 0, .. })
        ));
        let both = routes(&q, MAX_STEPS).unwrap();
        assert_eq!(both.len(), 2);
        let (a, b) = (&both[0], &both[1]);
        assert_eq!((a.in_amount, b.in_amount), (53_850_000, 46_150_000));
        assert_eq!(a.steps[0].pool.to_string(), CURVE);
        assert_eq!(b.steps[0].pool.to_string(), OTHER);
        // The quote's floor: 65,123,456,790 lowered by 50 basis points.
        let floor = 64_797_839_506;
        assert_eq!(min_out(65_123_456_790, 50), floor);
        assert_eq!(a.threshold, min_out(35_123_456_789, 50));
        assert_eq!(a.threshold + b.threshold, floor);
        // Each lowered alone, the two are an atom short of it.
        assert_eq!(a.threshold + min_out(30_000_000_001, 50), floor - 1);
        // With no slippage each floor is its route's whole output; at the
        // whole slippage both are nothing.
        for (slippage_bps, floors) in [(0, (35_123_456_789, 30_000_000_001)), (10_000, (0, 0))] {
            let mut q = split();
            q.slippage_bps = slippage_bps;
            let parts = routes(&q, MAX_STEPS).unwrap();
            assert_eq!((parts[0].threshold, parts[1].threshold), floors);
        }
        // Outputs that lose no atom to the rounding: the second floor is
        // its route's own.
        let mut even = split();
        even.out_amount = Atoms(60_000);
        even.route_plan[0].swap_info.out_amount = Atoms(20_000);
        even.route_plan[1].swap_info.out_amount = Atoms(40_000);
        let halves = routes(&even, MAX_STEPS).unwrap();
        assert_eq!((halves[0].threshold, halves[1].threshold), (19_900, 39_800));
        // Whatever the amounts, the second floor is between its route's
        // own floor and its output.
        for (a_out, b_out, slippage_bps) in [
            (1u64, 1u64, 1u32),
            (1, 1, 9_999),
            (199, 1, 50),
            (1, 199, 50),
            (u64::MAX / 2, u64::MAX / 2, 3_333),
            (7, u64::MAX - 7, 1),
        ] {
            let mut q = split();
            q.slippage_bps = slippage_bps;
            q.out_amount = Atoms(a_out + b_out);
            q.route_plan[0].swap_info.out_amount = Atoms(a_out);
            q.route_plan[1].swap_info.out_amount = Atoms(b_out);
            let parts = routes(&q, MAX_STEPS).unwrap();
            let second = parts[1].threshold;
            assert!(
                (min_out(b_out, slippage_bps)..=b_out).contains(&second),
                "{a_out} {b_out} {slippage_bps}: {second}"
            );
            assert_eq!(
                parts[0].threshold + second,
                min_out(a_out + b_out, slippage_bps)
            );
        }
        // With the quote's own threshold, when it is the slippage's.
        let mut with = q.clone();
        with.other_amount_threshold = Some(Atoms(floor));
        assert_eq!(routes(&with, MAX_STEPS).unwrap(), both);
        with.other_amount_threshold = Some(Atoms(floor - 1));
        assert!(matches!(
            routes(&with, MAX_STEPS),
            Err(QuoteError::Field { field, .. }) if field == "quoteResponse.otherAmountThreshold"
        ));
        // A split whose second route has four steps: two routes where the
        // caller takes four, and too long a route for today's build.
        const USDT: &str = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB";
        let mut long = split();
        long.route_plan.splice(
            1..2,
            [
                PlanStep {
                    bps: Some(4_615),
                    percent: Some(46),
                    ..step(OTHER, WSOL, USDC, 46_150_000, 8_000_000)
                },
                step(OTHER, USDC, USDT, 8_000_000, 7_990_000),
                step(OTHER, USDT, USDC, 7_990_000, 7_980_000),
                step(OTHER, USDC, MINT, 7_980_000, 30_000_000_001),
            ],
        );
        let four = routes(&long, 4).unwrap();
        assert_eq!((four[0].steps.len(), four[1].steps.len()), (1, 4));
        assert_eq!(four[0], both[0]);
        assert_eq!(four[1].threshold, both[1].threshold);
        assert_eq!(
            routes(&long, MAX_STEPS),
            Err(QuoteError::Steps { steps: 4, most: 3 })
        );
    }

    #[test]
    fn a_split_is_exact_in_of_two_routes_that_add_up() {
        let refused = |q: &Quote| match routes(q, MAX_STEPS) {
            Err(QuoteError::Split { step, detail }) => (step, detail),
            other => panic!("{other:?}"),
        };
        let mut q = split();
        q.swap_mode = "ExactOut".into();
        assert_eq!(
            refused(&q),
            (0, "a split is exact-in only: quote ExactIn".into())
        );
        // Three routes.
        let mut q = split();
        q.route_plan.push(q.route_plan[1].clone());
        assert_eq!(refused(&q), (0, "3 routes: a split is of two".into()));
        // A share on a step that does not start a route.
        let mut q = split();
        q.route_plan[0] = PlanStep {
            bps: Some(5_385),
            ..step(OTHER, WSOL, USDC, 53_850_000, 8_000_000)
        };
        q.route_plan.insert(
            1,
            PlanStep {
                bps: Some(5_385),
                ..step(CURVE, USDC, MINT, 8_000_000, 35_123_456_789)
            },
        );
        assert_eq!(
            refused(&q),
            (1, "only the first step of a route carries its share".into())
        );
        // The same split with the share on the first step alone.
        q.route_plan[1].bps = None;
        assert_eq!(routes(&q, MAX_STEPS).unwrap()[0].steps.len(), 2);
        // A route of the split without its share.
        let mut q = split();
        q.route_plan[1].bps = None;
        q.route_plan[1].percent = None;
        assert_eq!(
            refused(&q),
            (
                0,
                "each route of a split carries its share on its first step".into()
            )
        );
        // Amounts that do not add up to the quote's, or past a u64.
        let mut q = split();
        q.in_amount = Atoms(100_000_001);
        assert!(matches!(
            routes(&q, MAX_STEPS),
            Err(QuoteError::Field { field, expected, got })
                if field == "quoteResponse.inAmount" && expected == "100000000" && got == "100000001"
        ));
        let mut q = split();
        q.out_amount = Atoms(1);
        assert!(matches!(
            routes(&q, MAX_STEPS),
            Err(QuoteError::Field { field, expected, .. })
                if field == "quoteResponse.outAmount" && expected == "65123456790"
        ));
        let mut q = split();
        q.route_plan[0].swap_info.in_amount = Atoms(u64::MAX);
        assert!(matches!(
            routes(&q, MAX_STEPS),
            Err(QuoteError::Field { expected, .. }) if expected == "a sum within u64"
        ));
        // Four routes are counted as four.
        let mut q = split();
        let more = q.route_plan[1].clone();
        q.route_plan.extend([more.clone(), more]);
        assert_eq!(refused(&q), (0, "4 routes: a split is of two".into()));
        // Both sums wrong: the input is named first.
        let mut q = split();
        q.in_amount = Atoms(1);
        q.out_amount = Atoms(1);
        assert!(matches!(
            routes(&q, MAX_STEPS),
            Err(QuoteError::Field { field, .. }) if field == "quoteResponse.inAmount"
        ));
        // A step of the first route that does not read is step 0.
        let mut q = split();
        q.route_plan[0].swap_info.amm_key = "not a key".into();
        assert!(matches!(
            routes(&q, MAX_STEPS),
            Err(QuoteError::Field { field, .. })
                if field == "quoteResponse.routePlan[0].swapInfo.ammKey"
        ));
        // A step of the second route that does not read is named by its
        // place in the quote, not in its route.
        let mut q = split();
        q.route_plan[1].swap_info.input_mint = USDC.into();
        assert!(matches!(
            routes(&q, MAX_STEPS),
            Err(QuoteError::Field { field, .. })
                if field == "quoteResponse.routePlan[1].swapInfo.inputMint"
        ));
        let mut q = split();
        q.route_plan[1].swap_info.amm_key = "not a key".into();
        assert!(matches!(
            routes(&q, MAX_STEPS),
            Err(QuoteError::Field { field, got, .. })
                if field == "quoteResponse.routePlan[1].swapInfo.ammKey" && got == "not a key"
        ));
        // The same in a split of two steps and two.
        let mut q = split();
        q.route_plan = vec![
            PlanStep {
                bps: Some(5_385),
                ..step(OTHER, WSOL, USDC, 53_850_000, 8_000_000)
            },
            step(CURVE, USDC, MINT, 8_000_000, 35_123_456_789),
            PlanStep {
                bps: Some(4_615),
                ..step(OTHER, WSOL, USDC, 46_150_000, 7_000_000)
            },
            step(CURVE, USDC, MINT, 7_000_000, 30_000_000_001),
        ];
        assert_eq!(routes(&q, MAX_STEPS).unwrap()[1].steps.len(), 2);
        q.route_plan[3].swap_info.output_mint = USDC.into();
        assert!(matches!(
            routes(&q, MAX_STEPS),
            Err(QuoteError::Field { field, .. })
                if field == "quoteResponse.routePlan[3].swapInfo.outputMint"
        ));
        // Outputs that add up past a u64.
        let mut q = split();
        q.route_plan[0].swap_info.out_amount = Atoms(u64::MAX);
        assert!(matches!(
            routes(&q, MAX_STEPS),
            Err(QuoteError::Field { field, expected, .. })
                if field == "quoteResponse.outAmount" && expected == "a sum within u64"
        ));
        // A mode that is no mode is not `ExactIn`.
        let mut q = split();
        q.swap_mode = "exactIn".into();
        assert_eq!(
            refused(&q),
            (0, "a split is exact-in only: quote ExactIn".into())
        );
        // One route with a share is no split of two.
        let mut q = quote();
        q.route_plan[0].percent = Some(50);
        assert_eq!(refused(&q), (0, "1 routes: a split is of two".into()));
        // A share is anything but the whole: more than it too.
        let mut q = quote();
        q.route_plan[0].percent = Some(101);
        assert!(matches!(
            route(&q, MAX_STEPS),
            Err(QuoteError::Split { step: 0, .. })
        ));
        let split_error = route(&q, MAX_STEPS).unwrap_err();
        assert_eq!(
            split_error.to_string(),
            "a quote split over two routes is not built: quote a single route"
        );
    }

    /// **With two things wrong, the first in the order of the checks is
    /// the one named**: a client fixes them in the order it is told.
    #[test]
    fn the_first_thing_wrong_is_the_one_named() {
        type Spoil = fn(&mut Quote);
        // In the order `route` checks. Each is told apart by the field it
        // names, or by its kind.
        let wrongs: [(&str, Spoil); 13] = [
            ("split", |q| q.route_plan[0].percent = Some(50)),
            ("steps", |q| {
                let more = q.route_plan[1].clone();
                q.route_plan.extend([more.clone(), more]);
            }),
            ("quoteResponse.swapMode", |q| q.swap_mode = "x".into()),
            ("quoteResponse.slippageBps", |q| q.slippage_bps = 10_001),
            ("quoteResponse.platformFee.feeBps", |q| {
                q.platform_fee = Some(PlatformFee { fee_bps: 1 })
            }),
            ("quoteResponse.inputMint", |q| q.input_mint = "x".into()),
            ("quoteResponse.outputMint", |q| q.output_mint = "x".into()),
            ("quoteResponse.inAmount", |q| q.in_amount = Atoms(0)),
            ("quoteResponse.outAmount", |q| q.out_amount = Atoms(0)),
            ("quoteResponse.routePlan[0].swapInfo.ammKey", |q| {
                q.route_plan[0].swap_info.amm_key = "x".into()
            }),
            ("quoteResponse.routePlan[0].swapInfo.outAmount", |q| {
                q.route_plan[0].swap_info.out_amount = Atoms(0)
            }),
            ("quoteResponse.routePlan[1].swapInfo.inAmount", |q| {
                q.route_plan[1].swap_info.in_amount = Atoms(0)
            }),
            ("quoteResponse.otherAmountThreshold", |q| {
                q.other_amount_threshold = Some(Atoms(1))
            }),
        ];
        let named = |q: &Quote| match route(q, MAX_STEPS) {
            Err(QuoteError::Split { .. }) => "split".to_string(),
            Err(QuoteError::Steps { .. }) => "steps".to_string(),
            Err(QuoteError::Field { field, .. }) => field,
            Ok(_) => panic!("nothing wrong"),
        };
        for (i, (first, spoil_first)) in wrongs.iter().enumerate() {
            let mut alone = two_steps();
            spoil_first(&mut alone);
            assert_eq!(named(&alone), *first);
            for (second, spoil_second) in &wrongs[i + 1..] {
                // Either way round: the order is the check's, not the
                // spoiling's.
                let mut both = two_steps();
                spoil_second(&mut both);
                spoil_first(&mut both);
                assert_eq!(named(&both), *first, "{first} and {second}");
            }
        }
        // Inside one step: its key, its mints, its amounts, then where it
        // starts and that it goes somewhere.
        let mut q = two_steps();
        q.route_plan[1].swap_info.amm_key = "x".into();
        q.route_plan[1].swap_info.input_mint = "y".into();
        assert_eq!(named(&q), "quoteResponse.routePlan[1].swapInfo.ammKey");
        let mut q = two_steps();
        q.route_plan[1].swap_info.input_mint = "y".into();
        q.route_plan[1].swap_info.output_mint = "z".into();
        assert_eq!(named(&q), "quoteResponse.routePlan[1].swapInfo.inputMint");
        let mut q = two_steps();
        q.route_plan[1].swap_info.output_mint = "z".into();
        q.route_plan[1].swap_info.in_amount = Atoms(0);
        assert_eq!(named(&q), "quoteResponse.routePlan[1].swapInfo.outputMint");
        let mut q = two_steps();
        q.route_plan[1].swap_info.out_amount = Atoms(0);
        q.route_plan[1].swap_info.input_mint = MINT.into();
        assert_eq!(named(&q), "quoteResponse.routePlan[1].swapInfo.outAmount");
        let mut q = two_steps();
        q.route_plan[1].swap_info.input_mint = MINT.into();
        q.route_plan[1].swap_info.output_mint = MINT.into();
        assert_eq!(named(&q), "quoteResponse.routePlan[1].swapInfo.inputMint");
        // A step that starts in the wrong place is named before the route
        // is held to the quote's output.
        let mut q = two_steps();
        q.output_mint = USDC.into();
        q.route_plan[1].swap_info.input_mint = WSOL.into();
        assert_eq!(named(&q), "quoteResponse.routePlan[1].swapInfo.inputMint");
        // The ends before the amounts, the input before the output.
        let mut q = two_steps();
        q.output_mint = USDC.into();
        q.in_amount = Atoms(5);
        assert_eq!(named(&q), "quoteResponse.routePlan[1].swapInfo.outputMint");
        let mut q = two_steps();
        q.in_amount = Atoms(5);
        q.out_amount = Atoms(5);
        assert_eq!(named(&q), "quoteResponse.inAmount");
    }

    /// An exact-out's threshold at the whole slippage is twice its input.
    #[test]
    fn an_exact_outs_threshold_is_its_input_raised() {
        let mut q = quote();
        q.other_amount_threshold = None;
        q.swap_mode = "ExactOut".into();
        q.slippage_bps = 10_000;
        assert_eq!(route(&q, MAX_STEPS).unwrap().threshold, 200_000_000);
        q.other_amount_threshold = Some(Atoms(200_000_000));
        assert!(route(&q, MAX_STEPS).is_ok());
        q.other_amount_threshold = Some(Atoms(0));
        assert!(route(&q, MAX_STEPS).is_err());
    }

    /// Amounts are decimal strings on the wire, written one way: a number,
    /// a sign or a leading zero is not read. The quote is written back
    /// with the fields this check reads, and without the ones it did not
    /// have.
    #[test]
    fn amounts_are_strings_on_the_wire() {
        let text = serde_json::to_string(&quote()).unwrap();
        assert!(text.contains(r#""inAmount":"100000000""#), "{text}");
        assert!(
            !text.contains("walkSteps") && !text.contains("bps"),
            "{text}"
        );
        assert_eq!(serde_json::from_str::<Quote>(&text).unwrap(), quote());
        for other in [
            r#""inAmount":100000000"#,
            r#""inAmount":"0100000000""#,
            r#""inAmount":"+100000000""#,
            r#""inAmount":"-1""#,
            r#""inAmount":"""#,
            r#""inAmount":"18446744073709551616""#,
        ] {
            let spoiled = text.replace(r#""inAmount":"100000000""#, other);
            assert_ne!(spoiled, text);
            assert!(serde_json::from_str::<Quote>(&spoiled).is_err(), "{other}");
        }
        // What the check does not read is not kept.
        assert!(!text.contains("priceImpactPct") && !text.contains("label"));
        let with_turns = serde_json::to_string(&two_steps()).unwrap();
        assert!(with_turns.contains(r#""walkSteps":4"#), "{with_turns}");
    }
}
