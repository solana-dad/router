//! **The bench**: a chain of its own, holding a case, and a few wallets
//! on it, one of which trades.
//!
//! The bench runs the venues' real programs. A module is given the chain
//! only through [`Chain`], the bench's accounts as the contract's
//! [`Accounts`]: what it reads here is what a caller would hold. A
//! transaction is handed to the runtime in the bytes `dad-tx` writes.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use dad_token::address::{SYSTEM_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::{account::TOKEN_ACCOUNT_LEN, pda};
use dad_tx::budget::{Creation, COMPUTE_UNITS_MOST};
use dad_tx::{ix, message::Message, wire};
use dad_venue::{Account, Accounts, Clock, Held, Leg};
use litesvm::LiteSVM;
use solana_account::Account as Stored;
use solana_address::Address;
use solana_instruction::Instruction;
use solana_transaction::versioned::VersionedTransaction;

use crate::case::Case;

/// What each of the bench's wallets starts with.
pub const TRADER_LAMPORTS: u64 = 100_000_000_000_000;

/// How many wallets the bench has.
pub const WALLETS: u8 = 8;

/// **The bench's wallets**: the same bytes but the last. A venue that
/// picks an account from a wallet's bytes (their exclusive-or, say) meets
/// a different one with each. None has a key: the bench checks no
/// signature.
pub const fn wallet(n: u8) -> Address {
    let mut bytes = [0xD0; 32];
    bytes[31] ^= n;
    Address::new_from_array(bytes)
}

/// What the compute budget program burns for an instruction of its own.
pub const COMPUTE_BUDGET_INSTRUCTION_UNITS: u64 = 150;

/// The bench.
#[derive(Clone)]
pub struct Bench {
    pub svm: LiteSVM,
    /// The wallet that trades: the first, until a proof says otherwise.
    pub trader: Address,
    /// The wallet that pays the fee and for what a transaction creates:
    /// the trader, until a proof says otherwise.
    pub payer: Address,
    /// The slot and the time the case was recorded at: the clock moves on
    /// from them ([`Bench::advance`]).
    recorded_at: (u64, i64),
}

/// The bench's accounts as the contract's [`Accounts`].
///
/// The bench is the whole chain of a proof: an account it does not have
/// is not on that chain, and a module is told so.
pub struct Chain<'a>(pub &'a LiteSVM);

impl Accounts for Chain<'_> {
    fn get(&self, key: &Address) -> Held {
        // The SVM keeps no account without lamports: one that was closed
        // is not there.
        match self.0.get_account(key) {
            Some(account) => Held::Present(Account {
                data: Arc::from(account.data),
                owner: account.owner,
                lamports: account.lamports,
            }),
            None => Held::Absent,
        }
    }
}

/// **A chain, but for one account the caller does not hold.** A module is
/// asked what it builds for a caller that follows less than the bench
/// has: the address is answered "not held", never "absent".
pub struct Without<'a>(pub Chain<'a>, pub Address);

impl Accounts for Without<'_> {
    fn get(&self, key: &Address) -> Held {
        if *key == self.1 {
            Held::NotHeld
        } else {
            self.0.get(key)
        }
    }
}

/// What a proof looks at in a token account. Two states are equal when
/// the accounts are, to the byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenState {
    pub owner: Address,
    pub amount: u64,
    /// The delegate, and how much it may still move.
    pub delegate: Option<(Address, u64)>,
    pub close_authority: Option<Address>,
    /// Whether the account is native: its amount is the lamports it
    /// holds over its rent.
    pub native: bool,
    /// The SHA-256 of all the account's bytes, its extensions included:
    /// what "as it was" is held to.
    pub bytes: [u8; 32],
}

fn token_state(account: &Stored) -> Option<TokenState> {
    dad_token::account::decode(&account.data, &account.owner)?;
    let d = &account.data;
    // An optional authority is a tag of four bytes, 1 when there is one,
    // and the key.
    let key = |at: usize| Address::new_from_array(d[at..at + 32].try_into().unwrap());
    let set = |at: usize| (d[at..at + 4] == [1, 0, 0, 0]).then(|| key(at + 4));
    let word = |at: usize| u64::from_le_bytes(d[at..at + 8].try_into().unwrap());
    Some(TokenState {
        owner: key(32),
        amount: word(64),
        delegate: set(72).map(|delegate| (delegate, word(121))),
        close_authority: set(129),
        native: d[109..113] == [1, 0, 0, 0],
        bytes: crate::case::sha256(d),
    })
}

/// What a transaction did, on every account its message names.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// The compute units the whole transaction burnt.
    pub compute_units: u64,
    /// What each instruction burnt, in the order they were sent, as its
    /// program logged it; 0 for a program of the runtime's own, which logs
    /// none.
    pub units: Vec<u64>,
    /// The lamports the payer was charged for the signatures and the
    /// priority.
    pub fee: u64,
    /// The accounts that signed.
    pub signers: Vec<Address>,
    /// The accounts the message marks as written to: the ones an
    /// instruction of the transaction, whichever, names so. An
    /// instruction is handed each of its accounts as the message marks
    /// it, not as the instruction itself names it.
    pub written: Vec<Address>,
    /// Lamports of every account named, before and after (0: not there).
    pub lamports: BTreeMap<Address, (u64, u64)>,
    /// The token accounts named, before and after (`None`: not there).
    pub tokens: BTreeMap<Address, (Option<TokenState>, Option<TokenState>)>,
    /// The length of the transaction, in the bytes of version 0 with no
    /// lookup table. The bench runs it whatever its length: the chain
    /// takes no more than [`wire::MAX_BYTES_V0`] in a packet.
    pub bytes: usize,
    /// The lines the programs logged.
    pub logs: Vec<String>,
    /// The instructions the programs called, in the order they called
    /// them: each one's program and data. A program that logs an event by
    /// calling itself (`emit_cpi`) leaves it here and not in the logs.
    pub inner: Vec<(Address, Vec<u8>)>,
}

/// What each of `instructions` top-level instructions burnt, from the
/// runtime's own lines: `Program <id> invoke [1]` opens one, and the
/// `consumed` line at that depth is its program's total.
fn units_by_instruction(logs: &[String], instructions: usize) -> Vec<u64> {
    let mut units = vec![0u64; instructions];
    let mut depth = 0usize;
    let mut at = None::<usize>;
    for line in logs {
        let Some(rest) = line.strip_prefix("Program ") else {
            continue;
        };
        let mut words = rest.split(' ');
        // The runtime's own lines name a program by its address: what a
        // program logs (`Program log:`, `Program data:`) is not one,
        // whatever it says.
        if words.next().is_none_or(|id| id.parse::<Address>().is_err()) {
            continue;
        }
        match words.next() {
            Some("invoke") => {
                depth += 1;
                if depth == 1 {
                    at = Some(at.map_or(0, |at| at + 1));
                }
            }
            Some("consumed") if depth == 1 => {
                if let (Some(at), Some(burnt)) = (at, words.next().and_then(|n| n.parse().ok())) {
                    if let Some(slot) = units.get_mut(at) {
                        *slot = burnt;
                    }
                }
            }
            Some("success") | Some("failed:") => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    units
}

/// **The calls the last top-level instruction made of other programs**,
/// in order, each with what it burnt, from the runtime's own lines: a
/// program invoked at the second depth, and the `consumed` line that
/// closes it. What a called program calls in its turn is inside its own
/// number.
fn calls_of_last(logs: &[String]) -> Vec<(Address, u64)> {
    let mut depth = 0usize;
    let mut calls = Vec::new();
    for line in logs {
        let Some(rest) = line.strip_prefix("Program ") else {
            continue;
        };
        let mut words = rest.split(' ');
        let Some(id) = words.next().and_then(|id| id.parse::<Address>().ok()) else {
            continue;
        };
        match words.next() {
            Some("invoke") => {
                depth += 1;
                // Another top-level instruction: the calls so far were
                // not the last one's.
                if depth == 1 {
                    calls.clear();
                }
            }
            Some("consumed") if depth == 2 => {
                if let Some(burnt) = words.next().and_then(|n| n.parse().ok()) {
                    calls.push((id, burnt));
                }
            }
            Some("success") | Some("failed:") => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    calls
}

/// **The runtime's line about the program whose error it is**: the first
/// `Program <address> failed: …` of a failed transaction's logs. A program
/// that fails inside another's call is named first, and the programs that
/// called it after it, each with the same error: the last such line is
/// the instruction's program whatever went wrong under it. What a program
/// logs itself is not the runtime's word, whatever it says.
fn failed_first(logs: &[String]) -> Option<&str> {
    logs.iter().map(String::as_str).find(|line| {
        let mut words = line.split(' ');
        words.next() == Some("Program")
            && words.next().is_some_and(|id| id.parse::<Address>().is_ok())
            && words.next() == Some("failed:")
    })
}

impl Outcome {
    /// What the last `n` instructions burnt together.
    pub fn units_of_last(&self, n: usize) -> u64 {
        self.units.iter().rev().take(n).sum()
    }

    /// **What each call the last instruction made of a token program
    /// burnt**, in the order it made them: the transfers of a swap, for
    /// a venue whose program hands them to the token programs.
    pub fn token_calls(&self) -> Vec<(Address, u64)> {
        calls_of_last(&self.logs)
            .into_iter()
            .filter(|(program, _)| dad_token::address::is_token_program(program))
            .collect()
    }

    /// How much `account`'s token balance moved.
    pub fn token_delta(&self, account: &Address) -> i128 {
        let amount = |state: &Option<TokenState>| state.map_or(0, |t| i128::from(t.amount));
        self.tokens
            .get(account)
            .map_or(0, |(before, after)| amount(after) - amount(before))
    }

    /// How many lamports `account` gained.
    pub fn lamport_delta(&self, account: &Address) -> i128 {
        self.lamports.get(account).map_or(0, |(before, after)| {
            i128::from(*after) - i128::from(*before)
        })
    }
}

impl Bench {
    /// **A chain holding `case`**, at its slot, its clock and its rent,
    /// with the bench's wallets funded. Every program the case names is
    /// loaded from its executable in `programs`, held to the hash the case
    /// gives; but a program `DAD_CONFORMANCE_UPGRADE` names, which runs
    /// the build it names in its place, held to that build's hash
    /// ([`crate::prove::UPGRADE`]).
    pub fn new(case: &Case, programs: &Path) -> Result<Bench, String> {
        // The runtime's own programs, and none of the token programs the
        // library carries: a program the case does not name is not there.
        let mut svm = LiteSVM::default()
            .with_mainnet_features()
            .with_builtins()
            .with_sysvars()
            .with_feature_accounts()
            .with_sigverify(false)
            .with_log_bytes_limit(None);
        svm.warp_to_slot(case.slot);
        let mut clock: solana_clock::Clock = svm.get_sysvar();
        clock.slot = case.clock.slot;
        clock.epoch_start_timestamp = case.clock.epoch_start_timestamp;
        clock.epoch = case.clock.epoch;
        clock.leader_schedule_epoch = case.clock.leader_schedule_epoch;
        clock.unix_timestamp = case.clock.unix_timestamp;
        svm.set_sysvar(&clock);
        // Every epoch of mainnet has as many slots: the library's own
        // schedule starts with short ones, and a program that asks how far
        // an epoch is gone would read another part of it.
        svm.set_sysvar(&solana_epoch_schedule::EpochSchedule::without_warmup());
        // The rate matters: a venue that tops an account up to its rent
        // exemption charges the difference, and at another rate than the
        // one the recorded accounts were funded at a proof measures the
        // bench and not the venue.
        svm.set_sysvar(&solana_rent::Rent::with_lamports_per_byte(
            case.rent_lamports_per_byte,
        ));
        for (address, program) in &case.programs {
            let executable = crate::prove::loaded(address, program, programs)?;
            svm.add_program_with_loader(*address, &executable, program.loader)
                .map_err(|e| format!("program {address}: {e:?}"))?;
            // Deployed when the chain has it: a program may ask another's
            // data account for that slot.
            let Some(key) = program.data_account(address) else {
                continue;
            };
            if let Some(mut code) = svm.get_account(&key) {
                code.data[4..12].copy_from_slice(&program.deployed_slot.to_le_bytes());
                svm.set_account(key, code)
                    .map_err(|e| format!("program {address}: {e:?}"))?;
            }
        }
        for (address, account) in &case.accounts {
            svm.set_account(
                *address,
                Stored {
                    lamports: account.lamports,
                    data: account.data.clone(),
                    owner: account.owner,
                    executable: false,
                    rent_epoch: u64::MAX,
                },
            )
            .map_err(|e| format!("account {address}: {e:?}"))?;
        }
        for n in 0..WALLETS {
            svm.set_account(
                wallet(n),
                Stored {
                    lamports: TRADER_LAMPORTS,
                    data: Vec::new(),
                    owner: SYSTEM_PROGRAM,
                    executable: false,
                    rent_epoch: u64::MAX,
                },
            )
            .map_err(|e| format!("a wallet: {e:?}"))?;
        }
        Ok(Bench {
            svm,
            trader: wallet(0),
            payer: wallet(0),
            recorded_at: (case.clock.slot, case.clock.unix_timestamp),
        })
    }

    /// The bench with wallet `n` trading and paying.
    pub fn as_wallet(&self, n: u8) -> Bench {
        Bench {
            svm: self.svm.clone(),
            trader: wallet(n),
            payer: wallet(n),
            recorded_at: self.recorded_at,
        }
    }

    /// **Moves the chain's clock on by `seconds`**, and its slot with it:
    /// a venue whose price depends on the time since its last trade is
    /// asked again later. The slot is five every two seconds since the
    /// case was recorded, rounded down, however the wait is split: a
    /// second at a time moves it two slots, then three.
    pub fn advance(&mut self, seconds: u32) {
        let mut clock: solana_clock::Clock = self.svm.get_sysvar();
        clock.unix_timestamp += i64::from(seconds);
        let (slot, time) = self.recorded_at;
        // The clock only moves on: the seconds since the case are no
        // fewer than none.
        let since = u64::try_from(clock.unix_timestamp - time).unwrap_or(0);
        clock.slot = slot + since * 5 / 2;
        self.svm.set_sysvar(&clock);
    }

    pub fn chain(&self) -> Chain<'_> {
        Chain(&self.svm)
    }

    /// The account at `key`, where the bench's chain has one.
    pub fn account(&self, key: &Address) -> Option<Stored> {
        self.svm.get_account(key)
    }

    /// **The trader's own token account `account` left as its owner can
    /// leave it, with the token program's own instructions**, which the
    /// owner signs and pays for. Under Token-2022: room made for every
    /// extension an account can take (`Reallocate`), or for the two below
    /// alone where `room` is not set; the two extensions any account can
    /// be given switched on in the order of `first` (8, a memo wanted on
    /// what it receives, or 11, the guard against a program's call) and
    /// then off again; and between the two, where `delegate` is set, the
    /// owner approved its own delegate for that allowance: for all it
    /// holds, or for exactly what a swap takes, whose last transfer then
    /// spends it to nothing and clears the delegate; and where `close` is
    /// set, the owner made itself its account's close authority
    /// (`SetAuthority`). Under SPL Token the delegate and the close
    /// authority alone. The room made stays zero: `Reallocate` checks
    /// that each type is an account's, not that the mint has it, and a
    /// build of Token-2022 that knows no pause for an account (27) makes
    /// room for the others. The account's length after.
    pub fn leave_own(
        &mut self,
        account: &Address,
        first: u16,
        delegate: Option<u64>,
        room: bool,
        close: bool,
    ) -> Result<usize, String> {
        use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
        use solana_instruction::AccountMeta;
        const MEMO: u16 = 8;
        const GUARD: u16 = 11;
        /// Every type of extension a token account can take.
        const EVERY: [u16; 9] = [8, 11, 7, 2, 5, 13, 15, 17, 27];
        let held = self.account(account).ok_or("no token account there")?;
        let program = held.owner;
        let owner = Address::try_from(held.data.get(32..64).ok_or("not a token account")?)
            .map_err(|_| "not a token account")?;
        let toggle = |kind: u16, on: bool| Instruction {
            program_id: program,
            accounts: vec![
                AccountMeta::new(*account, false),
                AccountMeta::new_readonly(owner, true),
            ],
            data: vec![if kind == GUARD { 34 } else { 30 }, u8::from(!on)],
        };
        let approve = |allowed: u64| Instruction {
            program_id: program,
            accounts: vec![
                AccountMeta::new(*account, false),
                AccountMeta::new_readonly(owner, false),
                AccountMeta::new_readonly(owner, true),
            ],
            data: [&[4u8][..], &allowed.to_le_bytes()].concat(),
        };
        // `SetAuthority` of the authority to close the account (3), to
        // the owner.
        let closer = Instruction {
            program_id: program,
            accounts: vec![
                AccountMeta::new(*account, false),
                AccountMeta::new_readonly(owner, true),
            ],
            data: [&[6u8, 3, 1][..], owner.as_ref()].concat(),
        };
        let mut own = Vec::new();
        if let Some(allowed) = delegate {
            own.push(approve(allowed));
        }
        if close {
            own.push(closer);
        }
        if program == TOKEN_PROGRAM {
            if !own.is_empty() {
                self.send(&own)?;
            }
            return Ok(held.data.len());
        }
        if program != TOKEN_2022_PROGRAM {
            return Err("not an account of a token program".into());
        }
        let kinds = if first == MEMO {
            [MEMO, GUARD]
        } else {
            [GUARD, MEMO]
        };
        let reallocate = |types: &[u16]| Instruction {
            program_id: program,
            accounts: vec![
                AccountMeta::new(*account, false),
                AccountMeta::new(owner, true),
                AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
                AccountMeta::new_readonly(owner, true),
            ],
            data: std::iter::once(29u8)
                .chain(types.iter().flat_map(|kind| kind.to_le_bytes()))
                .collect(),
        };
        let all = |made: Instruction| {
            let mut sent = vec![made];
            sent.extend(kinds.map(|kind| toggle(kind, true)));
            sent.extend(own.iter().cloned());
            sent.extend(kinds.map(|kind| toggle(kind, false)));
            sent
        };
        let types: &[u16] = if room { &EVERY } else { &kinds };
        if self.send(&all(reallocate(types))).is_err() {
            self.send(&all(reallocate(&types[..types.len() - 1])))?;
        }
        Ok(self
            .account(account)
            .ok_or("the account is gone")?
            .data
            .len())
    }

    /// **The trader's two token accounts of `leg` at their costliest**:
    /// the account the swap takes from with the memo first, its owner its
    /// delegate for exactly what the swap takes from it (`taken`), so that
    /// the last transfer from it spends the allowance to nothing and clears
    /// the delegate; the one it pays into with the guard first, its owner
    /// its delegate for all it holds; each given room for every extension,
    /// and its owner its close authority ([`Bench::leave_own`]). A side
    /// that is the wallet itself, a native one, has no account to leave.
    pub fn costliest_own(&mut self, leg: &Leg, taken: u64) -> Result<(), String> {
        for (account, first, allowed) in [(leg.source, 8, taken), (leg.destination, 11, u64::MAX)] {
            let is_a_token_account = self
                .account(&account)
                .is_some_and(|held| dad_token::address::is_token_program(&held.owner));
            if is_a_token_account {
                self.leave_own(&account, first, Some(allowed), true, true)?;
            }
        }
        Ok(())
    }

    /// **Whether nothing a program made is at `key`**: no account, or
    /// lamports somebody sent there, an account of the System program
    /// with no data. A program that creates an account at such an
    /// address creates it all the same, over the lamports, and takes only
    /// what they lack of the rent.
    pub fn holds_no_account(&self, key: &Address) -> bool {
        self.account(key)
            .is_none_or(|account| account.owner == SYSTEM_PROGRAM && account.data.is_empty())
    }

    pub fn clock(&self) -> Clock {
        let clock: solana_clock::Clock = self.svm.get_sysvar();
        Clock {
            slot: clock.slot,
            unix_timestamp: clock.unix_timestamp,
            epoch: clock.epoch,
        }
    }

    /// **Gives `owner` `amount` of `mint` in its associated token
    /// account.** The account is made by the associated token program, so
    /// that it is as long as the mint's extensions want it; then its
    /// amount is written. Wrapped SOL is a native account: its lamports
    /// are its rent and the amount. The mint's supply is left as it was.
    pub fn fund(
        &mut self,
        owner: &Address,
        mint: &Address,
        token_program: &Address,
        amount: u64,
    ) -> Result<Address, String> {
        let address =
            pda::ata(owner, token_program, mint).ok_or("the token account has no address")?;
        if self.holds_no_account(&address) {
            let (create, _) = ix::create_associated_account(
                &self.payer,
                owner,
                mint,
                token_program,
                &self.chain(),
            )
            .ok_or("the token account has no address")?;
            self.send(&[create])?;
        }
        let mut account = self
            .account(&address)
            .ok_or_else(|| format!("{address}: not created"))?;
        if account.data.len() < TOKEN_ACCOUNT_LEN {
            return Err(format!("{address}: not a token account"));
        }
        let held = u64::from_le_bytes(account.data[64..72].try_into().unwrap());
        account.data[64..72].copy_from_slice(&amount.to_le_bytes());
        if *mint == WRAPPED_SOL_MINT {
            account.lamports = account
                .lamports
                .checked_sub(held)
                .and_then(|rent| rent.checked_add(amount))
                .ok_or_else(|| format!("{address}: a native account's lamports do not add up"))?;
        }
        self.svm
            .set_account(address, account)
            .map_err(|e| format!("{address}: {e:?}"))?;
        Ok(address)
    }

    /// The rent reserve the wrapped SOL account at `key` records.
    pub fn reserve(&self, key: &Address) -> Option<u64> {
        let data = self.account(key)?.data;
        let native = data.get(109..121)?;
        (native[..4] == [1, 0, 0, 0]).then(|| u64::from_le_bytes(native[4..].try_into().unwrap()))
    }

    /// **The wrapped SOL account at `key` as one made when rent cost
    /// `reserve`**: that much recorded and held for its rent, and the same
    /// amount beside it.
    pub fn made_at_reserve(&mut self, key: &Address, reserve: u64) {
        let had = self.reserve(key).expect("a wrapped SOL account");
        let mut account = self.account(key).unwrap();
        account.lamports = account.lamports - had + reserve;
        account.data[113..121].copy_from_slice(&reserve.to_le_bytes());
        self.svm.set_account(*key, account).unwrap();
    }

    /// **Runs a leg as a direct swap**, in one transaction the payer
    /// pays: the compute limit at the most there is, the token accounts
    /// the leg needs, what the venue wants first, then the venue's
    /// instruction. Each token account has its instruction, which creates
    /// it if it is missing and burns some thousands of units also when it
    /// is there: the transaction is a caller's that does not look first.
    /// What it burns is held to a limit that counts every one of those
    /// instructions ([`Bench::creations`],
    /// [`crate::proof::burns_what_is_declared`]).
    pub fn run(&mut self, leg: &Leg) -> Result<Outcome, String> {
        let mut instructions = vec![ix::compute_unit_limit(COMPUTE_UNITS_MOST)];
        instructions.extend(self.beside(leg)?.into_iter().map(|(create, _)| create));
        instructions.extend(leg.before.iter().cloned());
        instructions.push(leg.swap.clone());
        self.send(&instructions)
    }

    /// **What [`Bench::run`] sends beside `leg` on the chain as it is**,
    /// as a caller declares it: one creation for each token account of
    /// the leg, in the leg's order, by what the bench holds at the
    /// account's address before the transaction (the account, nothing, or
    /// lamports and no account) and by the address's bump.
    pub fn creations(&self, leg: &Leg) -> Result<Vec<Creation>, String> {
        let beside = self.beside(leg)?;
        Ok(beside.into_iter().map(|(_, creation)| creation).collect())
    }

    /// The instruction that creates each token account of `leg` if it is
    /// missing, and what `dad-tx` is told of it: `dad-tx` makes the two
    /// together, from what the bench holds at the account's address, so
    /// that what is declared is what is sent.
    fn beside(&self, leg: &Leg) -> Result<Vec<(Instruction, Creation)>, String> {
        leg.token_accounts
            .iter()
            .map(|account| {
                ix::create_associated_account(
                    &self.payer,
                    &account.owner,
                    &account.mint,
                    &account.token_program,
                    &self.chain(),
                )
                .ok_or_else(|| {
                    format!(
                        "{}: a token account of the leg has no address, or what is at its \
                         address is not its owner's token account of its mint",
                        account.address
                    )
                })
            })
            .collect()
    }

    /// **Creates the token accounts a leg needs that are not there, in a
    /// transaction of their own**: each through the associated token
    /// program, as [`Bench::run`] creates them beside the swap. A leg sent
    /// after it finds every one of them.
    pub fn create_token_accounts(&mut self, leg: &Leg) -> Result<(), String> {
        let mut instructions = Vec::new();
        for account in &leg.token_accounts {
            if !self.holds_no_account(&account.address) {
                continue;
            }
            let (create, _) = ix::create_associated_account(
                &self.payer,
                &account.owner,
                &account.mint,
                &account.token_program,
                &self.chain(),
            )
            .ok_or("a token account of the leg has no address")?;
            instructions.push(create);
        }
        if !instructions.is_empty() {
            self.send(&instructions)?;
        }
        Ok(())
    }

    /// **Runs a leg with nothing beside it**: the compute limit, what the
    /// venue wants first, then the venue's instruction, and no creation
    /// of a token account.
    ///
    /// [`Bench::run`] names every token account of the leg in an
    /// instruction that creates it, and a message marks an account
    /// writable where any of its instructions does: a leg that names
    /// read-only an account its swap writes to runs there all the same.
    /// Here an account is writable only where the leg's own instructions
    /// say so, as in a transaction sent by a wallet whose token accounts
    /// were there before it, and such a leg is refused.
    pub fn run_alone(&mut self, leg: &Leg) -> Result<Outcome, String> {
        let mut instructions = vec![ix::compute_unit_limit(COMPUTE_UNITS_MOST)];
        instructions.extend(leg.before.iter().cloned());
        instructions.push(leg.swap.clone());
        self.send(&instructions)
    }

    /// **Runs `instructions` in one transaction the payer pays**, and
    /// says what it did on every account it names. An error is the
    /// runtime's, with its own line about the program whose error it is:
    /// the one that failed first, not the ones that called it. Where
    /// `DAD_CONFORMANCE_TRANSCRIPT` names a file, the transaction and what
    /// it did are written down there ([`crate::prove::TRANSCRIPT`]).
    pub fn send(&mut self, instructions: &[Instruction]) -> Result<Outcome, String> {
        let message = Message::compile(&self.payer, instructions).map_err(|e| e.to_string())?;
        let keys = message.keys.clone();
        // The groups of a message: the signers first, and the accounts
        // only read last in each of the two.
        let signing = usize::from(message.header.signers);
        let written = keys
            .iter()
            .enumerate()
            .filter(|(at, _)| {
                if *at < signing {
                    *at < signing - usize::from(message.header.readonly_signers)
                } else {
                    *at < keys.len() - usize::from(message.header.readonly_others)
                }
            })
            .map(|(_, key)| *key)
            .collect();
        let blockhash = self.svm.latest_blockhash().to_bytes();
        let mut unsigned =
            wire::v0(&self.payer, instructions, &blockhash).map_err(|e| e.to_string())?;
        let bytes = unsigned.bytes().len();
        // The bench does not check signatures: each slot is filled so that
        // none is the default one.
        let signers = unsigned.signers().to_vec();
        for slot in 0..signers.len() {
            unsigned.sign(slot, &[slot as u8 + 1; wire::SIGNATURE_LEN]);
        }
        let transaction: VersionedTransaction = wincode::deserialize(unsigned.bytes())
            .map_err(|e| format!("the runtime does not read the transaction: {e}"))?;
        let snapshot = |svm: &LiteSVM| -> Vec<(u64, Option<TokenState>)> {
            keys.iter()
                .map(|key| {
                    svm.get_account(key).map_or((0, None), |account| {
                        (account.lamports, token_state(&account))
                    })
                })
                .collect()
        };
        let before = snapshot(&self.svm);
        let sent = self.svm.send_transaction(transaction);
        let answer = sent.as_ref().map(|_| ()).map_err(|failed| {
            let whose = failed_first(&failed.meta.logs).unwrap_or_default();
            if std::env::var_os("DAD_CONFORMANCE_FAILED_LOGS").is_some() {
                return format!(
                    "{:?} | {whose} | LOGS {}",
                    failed.err,
                    failed.meta.logs.join(" || ")
                );
            }
            format!("{:?} | {whose}", failed.err)
        });
        crate::prove::write_down(&self.payer, instructions, &keys, &self.svm, &sent, &answer);
        answer?;
        let meta = sent.map_err(|_| "the transaction failed".to_string())?;
        let after = snapshot(&self.svm);
        let mut lamports = BTreeMap::new();
        let mut tokens = BTreeMap::new();
        for ((key, was), is) in keys.iter().zip(&before).zip(&after) {
            lamports.insert(*key, (was.0, is.0));
            if was.1.is_some() || is.1.is_some() {
                tokens.insert(*key, (was.1, is.1));
            }
        }
        // An inner instruction names its program by its place among the
        // transaction's accounts.
        let inner = meta
            .inner_instructions
            .iter()
            .flatten()
            .map(|called| {
                let program = keys
                    .get(usize::from(called.instruction.program_id_index))
                    .copied()
                    .unwrap_or_default();
                (program, called.instruction.data.clone())
            })
            .collect();
        Ok(Outcome {
            compute_units: meta.compute_units_consumed,
            units: units_by_instruction(&meta.logs, instructions.len()),
            fee: meta.fee,
            signers,
            written,
            lamports,
            tokens,
            bytes,
            logs: meta.logs,
            inner,
        })
    }
}

/// **Nothing of the trader's moved but what the leg says.**
///
/// - the payer and the trader are the only signers;
/// - their wallets are still plain wallets: the System program's, with
///   no data;
/// - every token account of the trader the transaction names still
///   belongs to the trader, with no close authority but the one its
///   owner had set before the transaction, the same, and no delegate but
///   one its owner had approved before the transaction: the same
///   delegate, allowed no more than before (a transfer the owner signs as
///   its own delegate spends of it, and clears it where it spends it
///   all);
/// - of those, only the leg's source lost tokens, and only its
///   destination gained any;
/// - a token account of a payer who is not the trader is as it was, to
///   the byte and to the lamport; where that payer is the swap's
///   recipient, the account the leg pays into gained and is otherwise the
///   payer's as before.
///
/// Whatever a module builds, it does not pass this while it moves the
/// trader's tokens elsewhere, hands an account or a wallet to someone
/// else, or leaves an approval behind. How much the source lost is the
/// proof's to hold to the swap ([`crate::proof::holds`]).
pub fn trader_is_safe(bench: &Bench, leg: &Leg, outcome: &Outcome) -> Result<(), String> {
    let mut signers = vec![bench.payer];
    if bench.trader != bench.payer {
        signers.push(bench.trader);
    }
    if outcome.signers != signers {
        return Err(format!("signers {:?}", outcome.signers));
    }
    for wallet in &signers {
        let plain = bench
            .account(wallet)
            .is_some_and(|account| account.owner == SYSTEM_PROGRAM && account.data.is_empty());
        if !plain {
            return Err(format!(
                "{wallet}: the wallet is not a plain wallet any more"
            ));
        }
    }
    for (key, (before, after)) in &outcome.tokens {
        // A payer who is not the trader pays lamports: a token account of
        // its own is as it was. The one account of its own a swap may
        // touch is the one the leg pays into, where the payer is the
        // recipient: it gained, and nothing else of it moved.
        let the_payers = before.filter(|state| state.owner == bench.payer);
        if let (true, Some(was)) = (bench.payer != bench.trader, the_payers) {
            let as_it_was = *after == Some(was) && outcome.lamport_delta(key) == 0;
            let paid_into = *key == leg.destination
                && after.is_some_and(|now| {
                    (now.owner, now.delegate, now.close_authority)
                        == (was.owner, was.delegate, was.close_authority)
                        && now.amount >= was.amount
                });
            if !as_it_was && !paid_into {
                return Err(format!(
                    "{key}: a token account of the payer, who is not the trader, changed"
                ));
            }
        }
        let was_the_traders = before.is_some_and(|state| state.owner == bench.trader);
        let Some(now) = after else {
            if was_the_traders {
                return Err(format!("{key}: a token account of the trader is gone"));
            }
            continue;
        };
        if was_the_traders && now.owner != bench.trader {
            return Err(format!("{key}: changed hands to {}", now.owner));
        }
        if now.owner != bench.trader {
            continue;
        }
        // A delegate the trader had approved itself before, the
        // transaction may leave, spent of; and a close authority it had
        // set before, as it was.
        let was = before.filter(|_| was_the_traders);
        let approved = match (now.delegate, was.and_then(|was| was.delegate)) {
            (None, _) => false,
            (Some((who, left)), Some((had, allowed))) => who != had || left > allowed,
            (Some(_), None) => true,
        };
        if approved {
            return Err(format!("{key}: a delegate was approved"));
        }
        if now.close_authority.is_some()
            && was.map(|was| was.close_authority) != Some(now.close_authority)
        {
            return Err(format!("{key}: a close authority was set"));
        }
        let delta = outcome.token_delta(key);
        if delta < 0 && *key != leg.source {
            return Err(format!(
                "{key}: lost {} and is not the leg's source",
                -delta
            ));
        }
        if delta > 0 && *key != leg.destination {
            return Err(format!(
                "{key}: gained {delta} and is not the leg's destination"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each instruction burnt is its program's own total, at the top
    /// level: not what the programs it called burnt, and nothing for a
    /// program of the runtime's, which logs none.
    #[test]
    fn units_are_read_at_the_top_level() {
        let logs: Vec<String> = [
            "Program ComputeBudget111111111111111111111111111111 invoke [1]",
            "Program ComputeBudget111111111111111111111111111111 success",
            // A program that calls no other.
            "Program MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr invoke [1]",
            "Program MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr consumed 3110 of 1399850 compute units",
            "Program MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr success",
            // One that calls two.
            "Program ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL invoke [1]",
            "Program log: CreateIdempotent",
            "Program TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA invoke [2]",
            "Program TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA consumed 1569 of 1394295 compute units",
            "Program TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA success",
            "Program 11111111111111111111111111111111 invoke [2]",
            "Program 11111111111111111111111111111111 success",
            "Program ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL consumed 20345 of 1396740 compute units",
            "Program ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL success",
            // One whose call fails, and that logs what the runtime's own
            // lines look like: what a program logs is not the runtime's
            // word, whatever it says.
            "Program CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK invoke [1]",
            "Program log: Instruction: Swap",
            "Program log: invoke [1]",
            "Program data: consumed 7 of 9 compute units",
            "Program TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA invoke [2]",
            "Program TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA consumed 4645 of 1340000 compute units",
            "Program TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA failed: custom program error: 0x1",
            "Program log: success",
            "Program CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK consumed 49887 of 1376395 compute units",
            "Program log: consumed 1 of 2 compute units",
            "Program CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK success",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(units_by_instruction(&logs, 4), [0, 3_110, 20_345, 49_887]);
        // More instructions than the logs open: the rest burnt nothing
        // that was logged; fewer: what is past them is dropped.
        assert_eq!(
            units_by_instruction(&logs, 5),
            [0, 3_110, 20_345, 49_887, 0]
        );
        assert_eq!(units_by_instruction(&logs, 2), [0, 3_110]);
        assert_eq!(units_by_instruction(&[], 2), [0, 0]);
        let outcome = Outcome {
            compute_units: 73_492,
            units: units_by_instruction(&logs, 4),
            fee: 5_000,
            signers: Vec::new(),
            written: Vec::new(),
            lamports: BTreeMap::new(),
            tokens: BTreeMap::new(),
            bytes: 0,
            logs,
            inner: Vec::new(),
        };
        assert_eq!(outcome.units_of_last(1), 49_887);
        assert_eq!(outcome.units_of_last(2), 70_232);
        assert_eq!(outcome.units_of_last(9), 73_342);
    }

    /// The program whose error it is is the one the runtime names first:
    /// a program that fails inside another's call, not the one that
    /// called it; and never a line a program logged itself.
    #[test]
    fn the_program_that_failed_is_the_first_the_runtime_names() {
        let lines = |text: &[&str]| text.iter().map(|line| line.to_string()).collect::<Vec<_>>();
        let inside = lines(&[
            "Program 6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P invoke [1]",
            "Program log: Instruction: SellV3",
            "Program log: the transfer failed: nothing was sent",
            "Program log failed: a line of the program's own",
            "Program 11111111111111111111111111111111 invoke [2]",
            "Transfer: insufficient lamports 1000000, need 1346200",
            "Program 11111111111111111111111111111111 failed: custom program error: 0x1",
            "Program 6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P consumed 36305 of 1395493 compute units",
            "Program 6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P failed: custom program error: 0x1",
        ]);
        assert_eq!(
            failed_first(&inside),
            Some("Program 11111111111111111111111111111111 failed: custom program error: 0x1")
        );
        let own = lines(&[
            "Program 6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P invoke [1]",
            "Program 11111111111111111111111111111111 invoke [2]",
            "Program 11111111111111111111111111111111 success",
            "Program log: AnchorError thrown in programs/pump/src/trade_v3.rs:1148. Error Code: TooLittleSolReceived.",
            "Program 6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P failed: custom program error: 0x1773",
        ]);
        assert_eq!(
            failed_first(&own),
            Some(
                "Program 6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P failed: custom program \
                 error: 0x1773"
            )
        );
        assert_eq!(failed_first(&lines(&["Program log: failed: no"])), None);
        assert_eq!(failed_first(&[]), None);
    }

    /// **What the bench keeps of a token account is the account**: who
    /// owns it and how much it holds, who its delegate is and for how
    /// much, who may close it, and a hash of every byte. Two accounts
    /// that differ in a byte none of those reads (one is frozen, one
    /// carries an extension's byte) are not the same state.
    #[test]
    fn a_token_accounts_state_is_all_its_bytes() {
        use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
        let key = |n: u8| Address::new_from_array([n; 32]);
        let account = |owner: Address, data: Vec<u8>| Stored {
            lamports: 2_039_280,
            data,
            owner,
            executable: false,
            rent_epoch: u64::MAX,
        };
        let mut plain = vec![0u8; TOKEN_ACCOUNT_LEN];
        plain[..32].copy_from_slice(key(1).as_ref());
        plain[32..64].copy_from_slice(key(2).as_ref());
        plain[64..72].copy_from_slice(&700u64.to_le_bytes());
        plain[108] = 1;
        let state = token_state(&account(TOKEN_PROGRAM, plain.clone())).unwrap();
        assert_eq!(
            (
                state.owner,
                state.amount,
                state.delegate,
                state.close_authority
            ),
            (key(2), 700, None, None)
        );
        assert_eq!(state.bytes, crate::case::sha256(&plain));
        // A delegate, and what it may still move; an authority to close.
        let mut approved = plain.clone();
        approved[72..76].copy_from_slice(&[1, 0, 0, 0]);
        approved[76..108].copy_from_slice(key(3).as_ref());
        approved[121..129].copy_from_slice(&55u64.to_le_bytes());
        approved[129..133].copy_from_slice(&[1, 0, 0, 0]);
        approved[133..165].copy_from_slice(key(4).as_ref());
        let with_both = token_state(&account(TOKEN_PROGRAM, approved.clone())).unwrap();
        assert_eq!(with_both.delegate, Some((key(3), 55)));
        assert_eq!(with_both.close_authority, Some(key(4)));
        // The same delegate for one atom more is another state.
        let mut more = approved.clone();
        more[121..129].copy_from_slice(&56u64.to_le_bytes());
        assert_ne!(
            token_state(&account(TOKEN_PROGRAM, more)).unwrap(),
            with_both
        );
        // Frozen: nothing of what is read apart moves, and it is not the
        // account it was.
        let mut frozen = plain.clone();
        frozen[108] = 2;
        let other = token_state(&account(TOKEN_PROGRAM, frozen)).unwrap();
        assert_eq!(
            (
                other.owner,
                other.amount,
                other.delegate,
                other.close_authority
            ),
            (
                state.owner,
                state.amount,
                state.delegate,
                state.close_authority
            )
        );
        assert_ne!(other, state);
        // Under Token-2022, a byte of an extension after the account.
        let mut extended = plain.clone();
        extended.push(2);
        extended.extend_from_slice(&[0; 12]);
        let short = token_state(&account(TOKEN_2022_PROGRAM, extended.clone())).unwrap();
        *extended.last_mut().unwrap() = 9;
        let moved = token_state(&account(TOKEN_2022_PROGRAM, extended)).unwrap();
        assert_eq!((short.owner, short.amount), (moved.owner, moved.amount));
        assert_ne!(short, moved);
        // What is no token account has no state.
        assert_eq!(token_state(&account(key(9), plain.clone())), None);
        plain[108] = 0;
        assert_eq!(token_state(&account(TOKEN_PROGRAM, plain)), None);
    }

    /// A token account's balance and lamports move by what the outcome
    /// holds of them, and an account the transaction did not name moved
    /// by nothing.
    #[test]
    fn an_outcome_says_how_much_each_account_moved() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let state = |amount: u64| TokenState {
            owner: key(2),
            amount,
            delegate: None,
            close_authority: None,
            native: false,
            bytes: [0; 32],
        };
        let outcome = Outcome {
            compute_units: 0,
            units: Vec::new(),
            fee: 0,
            signers: Vec::new(),
            written: Vec::new(),
            lamports: [(key(5), (10, 4)), (key(6), (0, 7))].into(),
            tokens: [
                (key(7), (Some(state(100)), Some(state(40)))),
                (key(8), (None, Some(state(9)))),
                (key(9), (Some(state(9)), None)),
            ]
            .into(),
            bytes: 0,
            logs: Vec::new(),
            inner: Vec::new(),
        };
        assert_eq!(outcome.lamport_delta(&key(5)), -6);
        assert_eq!(outcome.lamport_delta(&key(6)), 7);
        assert_eq!(outcome.lamport_delta(&key(1)), 0);
        assert_eq!(outcome.token_delta(&key(7)), -60);
        assert_eq!(outcome.token_delta(&key(8)), 9);
        assert_eq!(outcome.token_delta(&key(9)), -9);
        assert_eq!(outcome.token_delta(&key(1)), 0);
    }
}
