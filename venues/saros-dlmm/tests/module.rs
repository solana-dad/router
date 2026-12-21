//! The module, from the outside: a pair opened from recorded accounts
//! (`tests/data/README.md`), and its declaration as a registry reads it.
//! The proof of the program is the conformance bench
//! (`conformance/tests/saros_dlmm.rs`); these hold what the module does
//! with what it holds.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, Image, Inverse, Kind, LegReq, Mode,
    PinsOutput, Pool, Query, Refusal, Registry, Role, SignerBound, Venue, VenueId, Walk,
};
use dad_venue_saros_dlmm::program::{self, instruction, HOOKS_PROGRAM, MEMO_PROGRAM, PROGRAM};
use dad_venue_saros_dlmm::MODULE;

const PAIR: &[u8] = include_bytes!("data/pair.bin");
const MINT_SOL: &[u8] = include_bytes!("data/mint-sol.bin");
const MINT_USDC: &[u8] = include_bytes!("data/mint-usdc.bin");
const PAIR_KEY: Address = Address::from_str_const("8vZHTVMdYvcPFUoHBEbcFyfSKnjWtvbNgYpXg1aiC2uS");
const USDC_MINT: Address = Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");

/// The three arrays around the active bin: their index and their bytes.
const ARRAYS: [(u32, &[u8]); 3] = [
    (32_766, include_bytes!("data/array-32766.bin")),
    (32_767, include_bytes!("data/array-32767.bin")),
    (32_768, include_bytes!("data/array-32768.bin")),
];

fn array_key(index: u32) -> Address {
    program::bin_array(&PAIR_KEY, index).expect("an array address")
}

/// The clock of the slot the accounts were recorded at.
const CLOCK: Clock = Clock {
    slot: 484_313_264,
    unix_timestamp: 1_797_871_501,
    epoch: 1_121,
};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);

/// What a caller holds: accounts, and those it knows are not there.
#[derive(Default, Clone)]
struct Chain {
    held: HashMap<Address, Option<Account>>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        match self.held.get(key) {
            Some(Some(account)) => Held::Present(account.clone()),
            Some(None) => Held::Absent,
            None => Held::NotHeld,
        }
    }
}

impl Chain {
    fn with(mut self, key: Address, owner: Address, data: &[u8]) -> Chain {
        self.held.insert(
            key,
            Some(Account {
                data: Arc::from(data),
                owner,
                lamports: 1,
            }),
        );
        self
    }

    fn without(mut self, key: Address) -> Chain {
        self.held.insert(key, None);
        self
    }
}

/// **A swap each way the pair fills, and the request of its leg**: a
/// tenth of a USDC in, or, selling SOL, one atom of USDC out (the pair
/// holds a few atoms of USDC, in its active bin, and none below it within
/// the bins a swap may come to).
fn modest(pool: &Arc<dyn Pool>, chain: &Chain, input: Address) -> LegReq {
    let mode = if input == WRAPPED_SOL_MINT {
        Mode::ExactOut
    } else {
        Mode::ExactIn
    };
    let amount = if mode == Mode::ExactIn { 100_000 } else { 1 };
    let quoted = pool.quote(&query(chain, input, amount, mode)).unwrap();
    assert_eq!(quoted.fee_mint, input);
    let mut req = match mode {
        Mode::ExactIn => request(pool, input, amount, quoted.amount),
        Mode::ExactOut => request(pool, input, quoted.amount, amount),
    };
    req.mode = mode;
    req.walk_steps = quoted.walk_steps;
    req
}

/// The recorded pair with everything recorded of it; the array below the
/// three known not to be there.
fn real_chain() -> Chain {
    let mut chain = Chain::default()
        .with(PAIR_KEY, PROGRAM, PAIR)
        .with(WRAPPED_SOL_MINT, TOKEN_PROGRAM, MINT_SOL)
        .with(USDC_MINT, TOKEN_PROGRAM, MINT_USDC)
        .without(array_key(32_765));
    for (index, bytes) in ARRAYS {
        chain = chain.with(array_key(index), PROGRAM, bytes);
    }
    chain
}

fn open(chain: &Chain) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(PAIR_KEY), chain)
        .unwrap_or_else(|r| panic!("{r}"))
}

fn query(chain: &Chain, input: Address, amount: u64, mode: Mode) -> Query<'_> {
    Query {
        accounts: chain,
        clock: &CLOCK,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

fn request(pool: &Arc<dyn Pool>, input: Address, amount_in: u64, amount_out: u64) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input,
        output: pool.pair().other(&input).unwrap().mint,
        amount_in,
        amount_out,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

// --- the module in a registry ---------------------------------------------------

/// **The row the module declares** for the config of a `swap` program names
/// its program and the swap whose minimum it reads.
#[test]
fn the_declared_row_names_its_program_and_its_swap() {
    let row = MODULE.row().of(MODULE.info()).unwrap();
    let bytes = row.encode();
    assert!(bytes.windows(32).any(|w| w == PROGRAM.as_ref()));
    assert!(bytes.windows(8).any(|w| w == instruction::SWAP));
}

#[test]
fn the_module_registers_and_is_found_by_what_it_declares() {
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    assert_eq!(MODULE.info().id, VenueId(173));
    for spelling in ["SarosDlmm", "Saros DLMM"] {
        assert!(registry.by_name(spelling).is_some(), "{spelling}");
    }
    assert!(registry.by_program(&PROGRAM).is_some());
    // The accounts a feed sends: a pair and its arrays.
    let role = |owner: &Address, data: &[u8]| registry.roles(owner, data).next().map(|(_, r)| r);
    assert_eq!(role(&PROGRAM, PAIR), Some(Role::Pool));
    assert_eq!(role(&PROGRAM, ARRAYS[0].1), Some(Role::Array));
    assert_eq!(role(&key(9), PAIR), None);
    assert_eq!(role(&PROGRAM, MINT_SOL), None);
    // An array names its pair; a pair names none.
    assert_eq!(MODULE.pool_of(Role::Array, ARRAYS[0].1), Some(PAIR_KEY));
    assert_eq!(MODULE.pool_of(Role::Pool, PAIR), None);
    assert_eq!(MODULE.pool_of(Role::Other, ARRAYS[0].1), None);
    assert_eq!(MODULE.pool_of(Role::Array, &[1, 2, 3]), None);
    // A pair names its mints, not its vaults: they are addresses its
    // mints' programs derive.
    let named = MODULE.names(Role::Pool, PAIR).unwrap();
    assert_eq!(named.mints, [WRAPPED_SOL_MINT, USDC_MINT]);
    assert_eq!(named.vaults, [None, None]);
    assert_eq!(MODULE.trading(Role::Pool, PAIR), Some(true));
}

/// **What the module says of its venue**, spelled out: a registry, a
/// search and an assembler read these and nothing else. The images are the
/// lengths mainnet holds: the program's data account, the memo program, an
/// account of the older loader, and the rewarder hook's data account.
#[test]
fn the_descriptor_says_what_the_venue_is() {
    let info = MODULE.info();
    assert_eq!(
        (info.id, info.name, info.label),
        (VenueId(173), "SarosDlmm", "Saros DLMM")
    );
    assert!(info.aliases.is_empty());
    assert_eq!(
        info.program.to_string(),
        "1qbkdrr3z4ryLA7pZykqxvxWPoeifcVKo6ZG9CfkvVE"
    );
    assert_eq!(info.image, Image::Upgradeable(743_149));
    assert_eq!(
        info.also_loads.to_vec(),
        vec![
            (MEMO_PROGRAM, Image::Account(74_800)),
            (HOOKS_PROGRAM, Image::Upgradeable(509_469))
        ]
    );
    assert_eq!((info.kind, info.inverse), (Kind::Walk, Inverse::Closed));
    assert_eq!(
        info.pins_output,
        PinsOutput {
            buy: true,
            sell: true
        }
    );
    assert_eq!(info.signer_bound_output, SignerBound::NEITHER);
    assert_eq!(info.proved.len(), 1);
    assert_eq!(info.proved[0].program, PROGRAM);
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    for (discriminator, len, role) in [
        ([85, 72, 49, 176, 182, 228, 141, 82], 204, Role::Pool),
        ([92, 142, 92, 220, 5, 148, 70, 181], 8_248, Role::Array),
    ] {
        let mut data = discriminator.to_vec();
        data.resize(len, 0);
        assert_eq!(
            registry
                .roles(&PROGRAM, &data)
                .map(|(_, role)| role)
                .collect::<Vec<_>>(),
            vec![role],
            "{discriminator:?}"
        );
    }
    assert_eq!(info.watch.len(), 2);
}

// --- a pair ---------------------------------------------------------------------

/// **A swap names the two arrays the active bin sits in the middle of**:
/// the 31st bin of array 32,767 is in its lower half, so the array below
/// and its own. Both ways, every quote reads them and the leg names them,
/// with the pair's vaults and the hook's place standing for none.
#[test]
fn a_pair_names_the_two_arrays_around_its_active_bin() {
    let chain = real_chain();
    let pool = open(&chain);
    assert_eq!(pool.key(), PAIR_KEY);
    for input in [WRAPPED_SOL_MINT, USDC_MINT] {
        assert_eq!(
            pool.reads(&input, Walk::WIDEST, &chain),
            [array_key(32_766), array_key(32_767)]
        );
        let leg = pool
            .leg(&modest(&pool, &chain, input), &chain, &CLOCK)
            .unwrap();
        let swap = &leg.swap;
        assert_eq!(swap.program_id, PROGRAM);
        assert_eq!(swap.accounts.len(), 17);
        assert_eq!(swap.accounts[3].pubkey, array_key(32_766));
        assert_eq!(swap.accounts[4].pubkey, array_key(32_767));
        assert_eq!(swap.accounts[13].pubkey, PAIR_KEY);
        assert_eq!(swap.accounts[14].pubkey, HOOKS_PROGRAM);
        assert_eq!(swap.data[24], u8::from(input == WRAPPED_SOL_MINT));
        assert_eq!(swap.data[25], u8::from(input == WRAPPED_SOL_MINT));
    }
}

/// **Where an array of the two is not there, the swap names the other two
/// that hold the active bin**, and a quote reads and walks those; where
/// neither pair is there, the pair has no depth.
#[test]
fn a_missing_array_moves_the_swap_to_the_other_two() {
    let chain = real_chain().without(array_key(32_766));
    let pool = open(&chain);
    let reads = pool.reads(&USDC_MINT, Walk::WIDEST, &chain);
    assert_eq!(
        reads,
        [array_key(32_766), array_key(32_767), array_key(32_768)]
    );
    let quoted = pool
        .quote(&query(&chain, USDC_MINT, 100_000, Mode::ExactIn))
        .unwrap();
    let leg = pool
        .leg(
            &request(&pool, USDC_MINT, 100_000, quoted.amount),
            &chain,
            &CLOCK,
        )
        .unwrap();
    assert_eq!(leg.swap.accounts[3].pubkey, array_key(32_767));
    assert_eq!(leg.swap.accounts[4].pubkey, array_key(32_768));
    // The bins the two pairs of arrays share are the same bins.
    let all = real_chain();
    let plain = open(&all);
    for (input, amount, mode) in [
        (USDC_MINT, 100_000, Mode::ExactIn),
        (WRAPPED_SOL_MINT, 1, Mode::ExactOut),
    ] {
        assert_eq!(
            pool.quote(&query(&chain, input, amount, mode)).unwrap(),
            plain.quote(&query(&all, input, amount, mode)).unwrap()
        );
    }
    let gone = chain.clone().without(array_key(32_768));
    let pool = open(&gone);
    assert_eq!(
        pool.quote(&query(&gone, USDC_MINT, 100_000, Mode::ExactIn)),
        Err(Refusal::NoDepth)
    );
    // An array not held is asked for, not taken for absent.
    let unheld = Chain {
        held: real_chain()
            .held
            .into_iter()
            .filter(|(key, _)| *key != array_key(32_767))
            .collect(),
    };
    let pool = open(&unheld);
    assert_eq!(
        pool.quote(&query(&unheld, USDC_MINT, 10_000_000, Mode::ExactIn)),
        Err(Refusal::NotHeld(array_key(32_767)))
    );
}

/// **An account at an array's address that is not the pair's array of that
/// index is refused**, not walked.
#[test]
fn an_array_of_another_pair_or_index_is_refused() {
    let chain = real_chain().with(array_key(32_766), PROGRAM, ARRAYS[1].1);
    let pool = open(&chain);
    assert!(matches!(
        pool.quote(&query(&chain, USDC_MINT, 1_000_000, Mode::ExactIn)),
        Err(Refusal::Degenerate(_))
    ));
    let chain = real_chain().with(array_key(32_766), key(9), ARRAYS[0].1);
    let pool = open(&chain);
    assert!(matches!(
        pool.quote(&query(&chain, USDC_MINT, 1_000_000, Mode::ExactIn)),
        Err(Refusal::Degenerate(_))
    ));
}

/// The module keeps to its descriptor on the pair, buying SOL (the check
/// asks an exact input, which selling SOL here does not fill), and its
/// quotes after it worked out the bins are what they were before.
#[test]
fn the_pair_keeps_to_the_descriptor_and_works_out_its_bins() {
    let chain = real_chain();
    let pool = open(&chain);
    for input in [USDC_MINT] {
        let req = modest(&pool, &chain, input);
        assert_eq!(
            check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK),
            Ok(()),
            "{input}"
        );
    }
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
    check::worked_out(
        &*pool,
        &[1, 1_000, 1_000_000, 1_000_000_000],
        &chain,
        &CLOCK,
    )
    .unwrap();
}
