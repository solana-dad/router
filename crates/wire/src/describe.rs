//! `describe` (feature `alloc`): the wire in phrases, one per fact the signer
//! must read. It runs in a wallet (wasm32), so no dependencies and no
//! panic: it is **total**, even on the inputs the parser rejects — then there
//! is a single phrase and it names the error.
//!
//! It is not the contract: the contract is the deltas of the claims, which a wallet
//! verifies against its own simulation. These phrases say which deltas the
//! program allows, and the rest of the route: a second, independent reading
//! of the same bytes.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::consts::*;
use crate::wire::{BuiltinKind, Claim, PatchSource, Pred, Step, StepKind, SwapView};

/// [`describe_for`] on the reference deploy (`consts::PROGRAM_ID`).
pub fn describe(data: &[u8], keys: &[[u8; 32]]) -> Vec<String> {
    describe_for(data, keys, &PROGRAM_ID)
}

/// One phrase per fact, for the instruction of the deploy `program_id` (the
/// program is multi-deploy, SPEC §2.1: the program id of the instruction, and
/// the config is the PDA `[b"config"]` under it). `keys` are the keys of the
/// accounts of the instruction, in order (0 = payer, 1 = config); their
/// number is the `n_accounts` of the parse. The program id and its config are
/// shown by name only if they are THOSE of the deploy: a config of another
/// deploy stays a base58 key.
///
/// A wire that the program rejects whatever accounts and whatever config
/// arrive — the parse, and then [`SwapView::check_static`]: fee and slack
/// caps, chain, `expect`, price limits, caps and accounts of `IMPACT`,
/// coverage — is a single phrase
/// that names the error. Describing it as a swap would show the wallet
/// a route that cannot land.
pub fn describe_for(data: &[u8], keys: &[[u8; 32]], program_id: &[u8; 32]) -> Vec<String> {
    let checked = SwapView::parse(data, keys.len()).and_then(|v| v.check_static().map(|()| v));
    let v = match checked {
        Ok(v) => v,
        Err(e) => {
            let idx = match e.index() {
                Some(i) => format!("({i})"),
                None => String::new(),
            };
            return vec![format!(
                "Invalid instruction: the swap program rejects it with {}{} (error {}, code 0x{:08X}).",
                e.name(),
                idx,
                e.number(),
                e.code()
            )];
        }
    };
    // The config of the reference deploy is a constant; for another id
    // the derivation (one sha256 and one curve test per bump tried).
    let config = if program_id == &PROGRAM_ID {
        Some(CONFIG_PDA)
    } else {
        crate::pda::find_program_address(&[CONFIG_SEED], program_id).map(|(a, _)| a)
    };
    let names = Names {
        keys,
        program_id,
        config,
    };
    let mut out = Vec::new();

    out.push(format!(
        "Swap in {} {} (opcode generation {}).",
        v.n_steps(),
        if v.n_steps() == 1 { "step" } else { "steps" },
        v.ops_ver()
    ));
    // With the fee on the input the hops start from the net amount (SPEC §8):
    // `running = amount_in − fee`.
    let first_src = v.first_src_ix();
    if v.fee_present() && v.fee_on_input() {
        let fee = v.fee_of(v.amount_in());
        out.push(format!(
            "The first step starts with {} from {}: {} minus the fee of {}.",
            names.amount(first_src, v.amount_in().saturating_sub(fee) as u128),
            names.acct(first_src),
            names.amount(first_src, v.amount_in() as u128),
            names.amount(first_src, fee as u128)
        ));
    } else {
        out.push(format!(
            "The first step starts with {} from {}.",
            names.amount(first_src, v.amount_in() as u128),
            names.acct(first_src)
        ));
    }
    out.push(format!(
        "Valid until {} UTC (unix {}): after that, the program rejects it.",
        utc(v.deadline_unix()),
        v.deadline_unix()
    ));
    out.push(format!(
        "Maximum deviation from the quoted rate, summed over all steps: {} bps ({}).",
        v.slack_budget_bps(),
        percent(v.slack_budget_bps())
    ));
    match v.fee_charged_ix() {
        Some(c) => out.push(format!(
            "Platform fee: {} bps ({}) {}, taken from {} and paid to {}.",
            v.fee_bps(),
            percent(v.fee_bps()),
            if v.fee_on_input() {
                "on the input amount"
            } else {
                "on the output amount"
            },
            names.acct(c),
            names.acct(v.fee_acct_ix())
        )),
        None => out.push(String::from("No platform fee.")),
    }
    // SPEC §9: the guard has two exceptions, and the phrase states both —
    // another instruction of this program (the split, with its own box) and a
    // Token or Token-2022 `CloseAccount` of one of your accounts that sends the
    // lamports to the payer. And it looks only at the entries of U (SPEC §6), so
    // the phrase names those and not "your accounts". "This program" is the
    // program id of the instruction (SPEC §2.1): an instruction of another swap
    // deploy is not the exception, and the phrase names it.
    //
    // Without `F_IX_GUARD` the guard still runs on every deploy whose config
    // does not set `IX_GUARD_OFF` (§19, rule 3): the bytes alone do not say
    // which, so the phrase says what it depends on.
    out.push(format!(
        "{} instructions that follow in the transaction cannot write to the accounts this \
         instruction checks (your wallet, your token accounts and the writable system \
         accounts it names), except another instruction of this same swap program ({}, which \
         has its own delta box; another deploy of swap is not an exception) and the closing \
         (CloseAccount) of one of your token accounts that returns the lamports to your wallet.",
        if v.ix_guard() {
            "The"
        } else {
            "Unless the config of this deploy turns this guard off (IX_GUARD_OFF), the"
        },
        base58(program_id)
    ));
    if v.emit_cu() {
        out.push(String::from("The program logs the compute units consumed."));
    }

    for c in v.claims() {
        out.push(claim_phrase(&v, &names, &c));
    }
    // The perimeter of U (SPEC §6), no more: the payer, ITS Token and
    // Token-2022 token accounts and the System accounts with lamports. Every other
    // owner is skipped, and an account of another program over which the wallet has
    // an authority (a stake, a lookup table, a mint) can be moved by a venue
    // by CPI with the payer's signature. So can a token account of another
    // wallet that names the payer its delegate or close authority: U holds the
    // accounts the payer owns, not those it may spend. Saying "every account
    // of yours" to the signer would promise those too.
    out.push(String::from(
        "Every other writable token account of yours (Token or Token-2022) must end with the \
         balance it started with, and a writable system account can only receive lamports; \
         accounts of other programs over which your wallet has an authority (stake, vote, lookup \
         table, mint) are not checked, nor are token accounts of other wallets of which your \
         wallet is the delegate or the close authority.",
    ));

    for s in v.steps() {
        step_phrases(&v, &names, &s, &mut out);
    }
    out
}

struct Names<'a> {
    keys: &'a [[u8; 32]],
    /// The deploy of the instruction and its config.
    program_id: &'a [u8; 32],
    config: Option<[u8; 32]>,
}

impl Names<'_> {
    /// An account, always as "account #i (…)": the payer by name, the known
    /// programs by name, the others in base58.
    fn acct(&self, ix: u8) -> String {
        match self.keys.get(ix as usize) {
            Some(k) if ix == 0 => format!("account #0 (your wallet {})", base58(k)),
            Some(k) => match self.known(k) {
                Some(name) => format!("account #{ix} ({name})"),
                None => format!("account #{ix} ({})", base58(k)),
            },
            None => format!("account #{ix}"),
        }
    }

    /// The program of the deploy and its config by name, then [`known`].
    fn known(&self, k: &[u8; 32]) -> Option<&'static str> {
        if k == self.program_id {
            Some("swap program")
        } else if self.config.as_ref() == Some(k) {
            Some("swap config")
        } else {
            known(k)
        }
    }

    /// An amount in the unit of the account: lamports (and SOL) for the payer, the
    /// token's smallest units for the others.
    fn amount(&self, ix: u8, v: u128) -> String {
        if ix == 0 {
            format!("{} SOL ({} lamports)", decimal(v, 9), v)
        } else {
            format!("{v} smallest units of the token")
        }
    }
}

fn claim_phrase(v: &SwapView<'_>, n: &Names<'_>, c: &Claim) -> String {
    let who = format!("The {}", n.acct(c.acct_ix));
    let amt = |x: u64| n.amount(c.acct_ix, x as u128);
    let (lo, hi) = (c.lo, c.hi);
    let mut s = if lo == hi {
        match lo {
            0 => format!("{who} must not change balance"),
            l if l < 0 => format!("{who} spends exactly {}", amt(l.unsigned_abs())),
            l => format!("{who} receives exactly {}", amt(l as u64)),
        }
    } else if hi <= 0 {
        // lo < hi ≤ 0: it spends between |hi| and |lo|.
        if hi == 0 {
            format!("{who} spends at most {}", amt(lo.unsigned_abs()))
        } else {
            format!(
                "{who} spends at least {} and at most {}",
                amt(hi.unsigned_abs()),
                amt(lo.unsigned_abs())
            )
        }
    } else if lo >= 0 {
        // 0 ≤ lo < hi.
        let floor = if lo == 0 {
            format!("{who} cannot go down")
        } else {
            format!("{who} receives at least {}", amt(lo as u64))
        };
        if hi == i64::MAX {
            floor
        } else {
            format!("{floor}, and goes up by at most {}", amt(hi as u64))
        }
    } else {
        // lo < 0 < hi.
        let up = if hi == i64::MAX {
            String::from("has no cap on the way up")
        } else {
            format!("goes up by at most {}", amt(hi as u64))
        };
        format!(
            "{who} goes down by at most {} and {up}",
            amt(lo.unsigned_abs())
        )
    };
    if let Some((mint_ix, _)) = c.ata {
        s.push_str(&format!(
            "; it must be the ATA for the mint in {}",
            n.acct(mint_ix)
        ));
    }
    if let Some(o) = c.owner_lit_ix {
        match v.lit(o) {
            Some(w) => s.push_str(&format!(
                "; it is a third party's account, of the wallet {}",
                base58(w)
            )),
            None => s.push_str("; it is a third party's account"),
        }
    }
    if c.is_fresh() {
        s.push_str("; it must be empty before the swap");
    }
    if c.is_boundary() {
        s.push_str(" (boundary account of the route)");
    }
    s.push('.');
    s
}

fn step_phrases(v: &SwapView<'_>, n: &Names<'_>, s: &Step<'_>, out: &mut Vec<String>) {
    let i = s.index;
    match s.kind {
        StepKind::Venue { slot } => {
            let program = match s.program_meta() {
                Some(m) => n.acct(m.index()),
                None => String::from("account ?"),
            };
            out.push(format!(
                "Step {i}: venue at slot {slot} of the config, with the program in {program}; from {} to {}, with {} accounts and {} bytes of data.",
                n.acct(s.src_ix),
                n.acct(s.dst_ix),
                s.cpi_metas().len(),
                s.data.len()
            ));
            out.push(format!(
                "Step {i}: it must return at least {}/{} ({}) per unit spent, minus the deviation allowed.",
                s.rate_num,
                s.rate_den,
                ratio(s.rate_num, s.rate_den)
            ));
        }
        StepKind::Builtin(BuiltinKind::UnwrapWsol) => out.push(format!(
            "Step {i}: UNWRAP_WSOL, converts the wSOL of {} into SOL, to your wallet.",
            n.acct(s.src_ix)
        )),
        StepKind::Builtin(BuiltinKind::WrapSol) => out.push(format!(
            "Step {i}: WRAP_SOL, converts SOL of your wallet into wSOL on {}.",
            n.acct(s.dst_ix)
        )),
    }
    for p in s.patches() {
        let what = match p.source {
            PatchSource::RunningIn => {
                String::from("the amount that arrived from the previous step")
            }
            PatchSource::HopMinOut => String::from("the minimum this leg must return"),
            PatchSource::Const => format!("the constant {}", p.value.unwrap_or(0)),
        };
        let xor = match p.xor_mask {
            Some(m) => format!(" (encoded as XOR with 0x{m:016X})"),
            None => String::new(),
        };
        out.push(format!(
            "Step {i}: writes {what} into the data at offset {}{xor}, only if {} is there.",
            p.off, p.expect
        ));
    }
    for p in s.preds() {
        out.push(match p {
            Pred::PriceLimit {
                off,
                lo_lit,
                hi_lit,
            } => format!(
                "Step {i}: the price limit at offset {off} must be strictly between {} and {}.",
                lit_bound(v, lo_lit, true),
                lit_bound(v, hi_lit, false)
            ),
            Pred::Impact {
                in_ix,
                out_ix,
                cap_bps,
            } => format!(
                "Step {i}: price impact at most {cap_bps} bps ({}), measured on {} and on {}.",
                percent(cap_bps),
                n.acct(in_ix),
                n.acct(out_ix)
            ),
            Pred::DataChanged { acct_ix, off, len } => format!(
                "Step {i}: {} must change in bytes {off} to {}.",
                n.acct(acct_ix),
                off as u32 + len as u32
            ),
            Pred::Jit(j) => format!(
                "Step {i}: a candidate priced when it runs (fees {} and {} ppm), \
                 sharing the input with the candidates around it, at most {} of them called.",
                j.fee_in_ppm, j.fee_out_ppm, j.max_legs
            ),
        });
    }
}

/// The bound of `PRICE_LIMIT` as the program applies it: `MIN + 1 < v` and
/// `v + 1 < MAX`, i.e. `v` strictly between `MIN + 1` and `MAX − 1`.
fn lit_bound(v: &SwapView<'_>, i: u8, lower: bool) -> String {
    match v.lit_u128(i) {
        Some(x) if lower => format!("{}", x.saturating_add(1)),
        Some(x) => format!("{}", x.saturating_sub(1)),
        None => format!("literal #{i}"),
    }
}

/// The programs and the mints the signer recognizes by name. The swap
/// program and its config are not here: they belong to the deploy (`Names::known`).
fn known(k: &[u8; 32]) -> Option<&'static str> {
    let table: [(&[u8; 32], &str); 6] = [
        (&SYSTEM_PROGRAM, "System program"),
        (&TOKEN_PROGRAM, "Token program"),
        (&TOKEN_2022_PROGRAM, "Token-2022 program"),
        (&ATA_PROGRAM, "Associated Token program"),
        (&WSOL_MINT, "wSOL mint"),
        (&SYSVAR_INSTRUCTIONS, "Instructions sysvar"),
    ];
    table.iter().find(|(key, _)| *key == k).map(|(_, n)| *n)
}

/// `v / 10^dec` in decimal, without trailing zeros.
fn decimal(v: u128, dec: u32) -> String {
    let p = 10u128.pow(dec);
    let (int, frac) = (v / p, v % p);
    if frac == 0 {
        return format!("{int}");
    }
    let f = format!("{:0width$}", frac, width = dec as usize);
    format!("{int}.{}", f.trim_end_matches('0'))
}

/// bps as a percentage: 25 bps → "0.25%".
fn percent(bps: u16) -> String {
    format!("{}%", decimal(bps as u128, 2))
}

/// `num/den` in decimal, nine digits at most (integer arithmetic: no
/// float formatting in the wasm).
fn ratio(num: u64, den: u64) -> String {
    if den == 0 {
        return String::from("?");
    }
    let scaled = (num as u128) * 1_000_000_000 / den as u128;
    decimal(scaled, 9)
}

/// UTC date and time of a unix timestamp (Howard Hinnant's civil-from-days
/// algorithm): no calendar dependencies.
fn utc(t: u32) -> String {
    let t = t as i64;
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// Base58 (Bitcoin alphabet) of a key.
pub fn base58(k: &[u8; 32]) -> String {
    const ALPHA: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    // 32 bytes fit in 44 base58 digits.
    let mut digits = [0u8; 44];
    let mut len = 0usize;
    for &byte in k {
        let mut carry = byte as u32;
        for d in digits.iter_mut().take(len) {
            carry += (*d as u32) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 && len < digits.len() {
            digits[len] = (carry % 58) as u8;
            len += 1;
            carry /= 58;
        }
    }
    let zeros = k.iter().take_while(|&&b| b == 0).count();
    let mut s = String::with_capacity(zeros + len);
    for _ in 0..zeros {
        s.push('1');
    }
    for &d in digits.iter().take(len).rev() {
        s.push(ALPHA.get(d as usize).copied().unwrap_or(b'?') as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base58_matches_the_spec_strings() {
        assert_eq!(
            base58(&PROGRAM_ID),
            "DADMMjfNnY6z8H9h9RfHZ9tfarBySsj4Yb65qLyKJDAD"
        );
        assert_eq!(base58(&SYSTEM_PROGRAM), "11111111111111111111111111111111");
        assert_eq!(
            base58(&WSOL_MINT),
            "So11111111111111111111111111111111111111112"
        );
        assert_eq!(
            base58(&TOKEN_PROGRAM),
            "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
        );
        assert_eq!(
            base58(&[0xFF; 32]),
            "JEKNVnkbo3jma5nREBBJCDoXFVeKkD56V3xKrvRmWxFG"
        );
    }

    #[test]
    fn the_small_formatters() {
        assert_eq!(utc(0), "1970-01-01 00:00:00");
        assert_eq!(utc(1_789_000_000), "2026-09-10 00:26:40");
        assert_eq!(utc(u32::MAX), "2106-02-07 06:28:15");
        assert_eq!(decimal(500_000_000, 9), "0.5");
        assert_eq!(decimal(3, 0), "3");
        assert_eq!(percent(25), "0.25%");
        assert_eq!(percent(10_000), "100%");
        assert_eq!(ratio(1, 3), "0.333333333");
        assert_eq!(ratio(u64::MAX, 1), format!("{}", u64::MAX));
    }

    #[test]
    fn a_good_wire_is_one_phrase_per_fact() {
        use crate::encode::{StepSpec, SwapBuilder};
        use crate::wire::Claim;
        let mut b = SwapBuilder::new(500_000_000, 1_789_000_000);
        b.slack_budget_bps(50).fee(25, 3, true).ix_guard(true);
        b.claim(Claim::new(0, -500_000_000, -500_000_000).boundary());
        b.claim(
            Claim::new(1, 1, i64::MAX)
                .fresh()
                .boundary()
                .ata_gate(4, 255),
        );
        b.step(StepSpec::wrap_sol(1, 2, 3));
        let w = b.build();
        let mut keys = std::vec![[9u8; 32]; 5];
        keys[2] = SYSTEM_PROGRAM;
        let out = describe(&w, &keys);
        let all = out.join("\n");
        for want in [
            "Swap in 1 step",
            // The fee on the input: the hops start from the net amount (SPEC §8).
            "The first step starts with 0.49875 SOL (498750000 lamports) from account #0 (your wallet",
            ": 0.5 SOL (500000000 lamports) minus the fee of 0.00125 SOL (1250000 lamports).",
            "2026-09-10 00:26:40 UTC",
            "50 bps (0.5%)",
            "Platform fee: 25 bps (0.25%) on the input amount",
            "cannot write to the accounts this instruction checks (your wallet, your token \
             accounts and the writable system accounts it names)",
            "except another instruction of this same swap program \
             (DADMMjfNnY6z8H9h9RfHZ9tfarBySsj4Yb65qLyKJDAD, which has its own delta box; another \
             deploy of swap is not an exception)",
            "spends exactly 0.5 SOL",
            "The account #1 (",
            "receives at least 1 smallest units of the token; it must be the ATA for the mint in \
             account #4",
            "; it must be empty before the swap (boundary account of the route).",
            "WRAP_SOL",
        ] {
            assert!(all.contains(want), "missing \"{want}\" in:\n{all}");
        }
        assert_eq!(out.len(), 10, "{all}");
    }

    /// **The signer reads the true perimeter**: U contains the payer, its token
    /// accounts and the System accounts with lamports (SPEC §6), and nothing else.
    /// "Every other writable account of yours" would, for a user, include the stake
    /// account or the lookup table they are the authority of: accounts the program
    /// skips and that a venue can move by CPI with their signature.
    #[test]
    fn the_phrases_name_only_the_accounts_the_program_checks() {
        use crate::encode::{StepSpec, SwapBuilder};
        use crate::wire::Claim;
        let mut b = SwapBuilder::new(1_000_000, 1_789_000_000);
        b.ix_guard(true);
        b.claim(Claim::new(0, -1_000_000, -1_000_000).boundary());
        b.claim(Claim::new(1, 1, i64::MAX).boundary().ata_gate(4, 255));
        b.step(StepSpec::wrap_sol(1, 2, 3));
        let all = describe(&b.build(), &std::vec![[9u8; 32]; 5]).join("\n");
        for want in [
            "Every other writable token account of yours (Token or Token-2022) must end with the \
             balance it started with",
            "accounts of other programs over which your wallet has an authority (stake, vote, \
             lookup table, mint) are not checked",
            "nor are token accounts of other wallets of which your wallet is the delegate or the \
             close authority",
            "to the accounts this instruction checks",
        ] {
            assert!(all.contains(want), "missing \"{want}\" in:\n{all}");
        }
        for never in ["Every other writable account of yours", "to your accounts"] {
            assert!(
                !all.contains(never),
                "\"{never}\" promises too much:\n{all}"
            );
        }
    }

    /// **The guard the config turns on is described.** Without `F_IX_GUARD`
    /// the program runs the guard on every deploy whose config does not set
    /// `IX_GUARD_OFF` (SPEC §9): the wallet reads the same guard, and on what
    /// it depends. With the flag it reads it unconditionally.
    #[test]
    fn the_guard_is_described_with_the_flag_and_without_it() {
        use crate::encode::{StepSpec, SwapBuilder};
        use crate::wire::Claim;
        let wire = |guard: bool| {
            let mut b = SwapBuilder::new(1_000_000, 1_789_000_000);
            b.ix_guard(guard);
            b.claim(Claim::new(0, -1_000_000, -1_000_000).boundary());
            b.claim(Claim::new(1, 1, i64::MAX).boundary().ata_gate(4, 255));
            b.step(StepSpec::wrap_sol(1, 2, 3));
            describe(&b.build(), &std::vec![[9u8; 32]; 5])
        };
        let body = "instructions that follow in the transaction cannot write to the accounts this \
                    instruction checks";
        let (on, off) = (wire(true), wire(false));
        assert_eq!(on.len(), off.len(), "{on:#?}\n{off:#?}");
        let phrase = |out: &[String]| out.iter().find(|p| p.contains(body)).cloned();
        let on = phrase(&on).expect("the phrase with the flag");
        let off = phrase(&off).expect("the phrase without the flag");
        assert!(on.starts_with("The instructions that follow"), "{on}");
        assert!(
            off.starts_with(
                "Unless the config of this deploy turns this guard off (IX_GUARD_OFF), the \
                 instructions that follow"
            ),
            "{off}"
        );
    }

    #[test]
    fn a_rejected_wire_is_one_phrase_naming_the_error() {
        let out = describe(&[], &[]);
        assert_eq!(out.len(), 1);
        assert!(out[0].contains("BadTag"), "{out:?}");
        let out = describe(&[1, 3], &[]);
        assert!(out[0].contains("OpsVersionTooNew"), "{out:?}");
    }

    /// A fee or a slack above the caps of every config: the program rejects
    /// it under any config, and the wallet does not show it as a
    /// swap ("Platform fee: 5000 bps (50%)").
    #[test]
    fn a_wire_no_config_accepts_is_one_phrase() {
        use crate::encode::{StepSpec, SwapBuilder};
        use crate::wire::Claim;
        let good = || {
            let mut b = SwapBuilder::new(1_000_000, 1_789_000_000);
            b.claim(Claim::new(0, -1_000_000, -1_000_000).boundary());
            b.claim(Claim::new(1, 1, i64::MAX).boundary().ata_gate(4, 255));
            b.step(StepSpec::wrap_sol(1, 2, 3));
            b
        };
        let keys = std::vec![[9u8; 32]; 5];
        let mut b = good();
        b.fee(1_000, 3, false).slack_budget_bps(10_000);
        assert!(
            describe(&b.build(), &keys).len() > 1,
            "the caps themselves pass"
        );
        for (f, want) in [
            (
                &(|b: &mut SwapBuilder| {
                    b.fee(5_000, 3, false);
                }) as &dyn Fn(&mut SwapBuilder),
                "FeeTooHigh",
            ),
            (
                &|b: &mut SwapBuilder| {
                    b.slack_budget_bps(20_000);
                },
                "SlackTooHigh",
            ),
            (
                &|b: &mut SwapBuilder| {
                    b.fee(10, 1, false);
                },
                "FeeAccountInvalid",
            ),
            (
                &|b: &mut SwapBuilder| {
                    b.claims.truncate(1);
                },
                "Coverage(0)",
            ),
        ] {
            let mut b = good();
            f(&mut b);
            let out = describe(&b.encode_unchecked(), &keys);
            assert_eq!(out.len(), 1, "{out:?}");
            assert!(out[0].contains(want), "{out:?}");
        }
    }

    /// **Another deploy.** The program and the config are shown by name only
    /// if they are those of the deploy of the instruction; the config of another
    /// deploy stays a key, and the guard's phrase names the right
    /// program id.
    #[test]
    fn describe_for_names_the_program_and_the_config_of_its_own_deploy() {
        use crate::encode::{StepSpec, SwapBuilder};
        use crate::wire::Claim;
        let other = [0x42u8; 32];
        let (other_cfg, _) = crate::pda::config_pda(&other);
        let mut b = SwapBuilder::new(1_000_000, 1_789_000_000);
        b.ix_guard(true).fee(100, 3, false);
        b.claim(Claim::new(0, -1_000_000, -1_000_000).boundary());
        b.claim(Claim::new(1, 1, i64::MAX).boundary().ata_gate(4, 255));
        b.step(StepSpec::wrap_sol(1, 2, 3));
        let w = b.build();
        // Account 3 collects the fee: it is made to be the config.
        let mut keys = std::vec![[9u8; 32]; 5];
        keys[3] = other_cfg;
        let mine = describe_for(&w, &keys, &other).join("\n");
        assert!(mine.contains("paid to account #3 (swap config)"), "{mine}");
        assert!(
            mine.contains(&std::format!("this same swap program ({}", base58(&other))),
            "{mine}"
        );
        // The same wire read as belonging to the reference deploy: that account
        // is not ITS config.
        let reference = describe(&w, &keys).join("\n");
        assert!(!reference.contains("swap config"), "{reference}");
        assert!(
            reference.contains(&std::format!("paid to account #3 ({})", base58(&other_cfg))),
            "{reference}"
        );
        keys[3] = CONFIG_PDA;
        let reference = describe(&w, &keys).join("\n");
        assert!(
            reference.contains("paid to account #3 (swap config)"),
            "{reference}"
        );
        assert_eq!(reference, describe_for(&w, &keys, &PROGRAM_ID).join("\n"));
    }

    #[test]
    fn fee_on_output_leaves_the_first_amount_whole() {
        use crate::encode::{StepSpec, SwapBuilder};
        use crate::wire::Claim;
        let mut b = SwapBuilder::new(1_000_000, 1_789_000_000);
        b.fee(100, 3, false);
        b.claim(Claim::new(0, -1_000_000, -1_000_000).boundary());
        b.claim(Claim::new(1, 1, i64::MAX).boundary().ata_gate(4, 255));
        b.step(StepSpec::wrap_sol(1, 2, 3));
        let all = describe(&b.build(), &std::vec![[9u8; 32]; 5]).join("\n");
        assert!(
            all.contains("The first step starts with 0.001 SOL (1000000 lamports) from account #0"),
            "{all}"
        );
        assert!(!all.contains("minus the fee"), "{all}");
        assert!(all.contains("on the output amount"), "{all}");
    }
}
