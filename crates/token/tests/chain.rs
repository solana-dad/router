//! The crate, held to accounts recorded from mainnet (`data/README.md`).
//!
//! The unit tests build their bytes by hand, from the same reading of the
//! layouts as the code they test. These bytes were written by the token
//! programs and by the runtime, and what the tests expect of them is what
//! a node's own parser says of the same accounts: a layout read wrong
//! fails here.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{RENT_SYSVAR, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::mint::MintError;
use dad_token::{account, mint, pda, rent};
use dad_venue::{Account, Address};

const USDC_MINT: &[u8] = include_bytes!("data/usdc-mint.bin");
const PYUSD_MINT: &[u8] = include_bytes!("data/pyusd-mint.bin");
const PYUSD_ACCOUNT: &[u8] = include_bytes!("data/pyusd-token-account.bin");
const FEE_MINT: &[u8] = include_bytes!("data/fee-mint.bin");
const XSTOCK_MINT: &[u8] = include_bytes!("data/xstock-mint.bin");
const XSTOCK_ACCOUNT: &[u8] = include_bytes!("data/xstock-token-account.bin");
const RENT: &[u8] = include_bytes!("data/rent-sysvar.bin");

const PYUSD: Address = Address::from_str_const("2b1kV6DkPAnxd5ixfnxCpjxmKwqjjaYmCZfHsFu24GXo");
const XSTOCK: Address = Address::from_str_const("XsCPL9dNWBMvFtTmwcCA5v3xWPSMEBCszbQdiLLq6aN");
/// Where the chain holds [`XSTOCK_ACCOUNT`].
const XSTOCK_ACCOUNT_KEY: Address =
    Address::from_str_const("DTx6gvP1wfMQDK7ybJNgBAnUsJgp8YgCD1Y6RhKrZ1Pc");
/// Its owner: an account of a program, derived, with no key of its own.
const XSTOCK_ACCOUNT_OWNER: Address =
    Address::from_str_const("8Vm2r2Z7NCEd9nuR2FN3eQQJLxZ9DgufiKstbwEs9MpN");

fn held(key: Address, owner: Address, data: &[u8]) -> HashMap<Address, Account> {
    [(
        key,
        Account {
            data: Arc::from(data),
            owner,
            lamports: 1,
        },
    )]
    .into()
}

fn extension_types(mint: &[u8]) -> Result<Vec<u16>, MintError> {
    mint::extensions(mint)?
        .map(|entry| entry.map(|(kind, _)| kind))
        .collect()
}

/// Mints of both token programs read as mints, with the decimals and the
/// extensions the node's parser reports, in the order it lists them.
#[test]
fn the_mints_read_as_mints() {
    assert_eq!(USDC_MINT.len(), mint::MINT_LEN);
    assert_eq!(mint::decimals(USDC_MINT), Ok(6));
    assert_eq!(extension_types(USDC_MINT), Ok(vec![]));
    assert_eq!(mint::decimals(PYUSD_MINT), Ok(6));
    // Mint close authority, permanent delegate, transfer fee config,
    // confidential transfer mint, confidential transfer fee config, transfer
    // hook, metadata pointer, token metadata.
    assert_eq!(
        extension_types(PYUSD_MINT),
        Ok(vec![3, 12, 1, 4, 16, 14, 18, 19])
    );
    assert_eq!(mint::decimals(FEE_MINT), Ok(5));
    assert_eq!(extension_types(FEE_MINT), Ok(vec![1]));
    // What exists of each, in atoms: 8.79 billion USDC, 747 million PYUSD.
    assert_eq!(mint::supply(USDC_MINT), Ok(8_790_586_310_128_532));
    assert_eq!(mint::supply(PYUSD_MINT), Ok(747_050_393_569_308));
    assert_eq!(mint::supply(FEE_MINT), Ok(94_322_057_274_595));
    // Metadata pointer, permanent delegate, default account state, scaled
    // UI amount, pausable, confidential transfer mint, transfer hook, token
    // metadata.
    assert_eq!(
        extension_types(XSTOCK_MINT),
        Ok(vec![18, 12, 6, 25, 26, 4, 14, 19])
    );
    // A token account is not a mint, with or without an immutable owner.
    for not_a_mint in [PYUSD_ACCOUNT, XSTOCK_ACCOUNT] {
        assert_eq!(
            mint::extensions(not_a_mint).map(|_| ()),
            Err(MintError::NotAMint)
        );
        assert_eq!(mint::supply(not_a_mint), Err(MintError::NotAMint));
    }
}

/// **A transfer fee with two schedules**: 420 basis points from epoch 624
/// and 269 from epoch 698, each capped at 3,906,250,000,000,000,000 atoms.
/// Every field of both schedules is read from its own place.
#[test]
fn a_real_transfer_fee_is_read_schedule_by_schedule() {
    let fee = mint::transfer_fee_config(FEE_MINT).unwrap().unwrap();
    assert_eq!(
        (
            fee.older.epoch,
            fee.older.maximum_fee,
            fee.older.transfer_fee_basis_points
        ),
        (624, 3_906_250_000_000_000_000, 420)
    );
    assert_eq!(
        (
            fee.newer.epoch,
            fee.newer.maximum_fee,
            fee.newer.transfer_fee_basis_points
        ),
        (698, 3_906_250_000_000_000_000, 269)
    );
    assert!(fee.epoch_matters());
    // One million atoms sent: 42,000 withheld before epoch 698, 26,900 from
    // it, and the larger of the two where the epoch is not known.
    assert_eq!(fee.fee(1_000_000, 697), Some(42_000));
    assert_eq!(fee.fee(1_000_000, 698), Some(26_900));
    assert_eq!(fee.fee_at(1_000_000, None), Some(42_000));
    let key = Address::new_from_array([1; 32]);
    let chain = held(key, TOKEN_2022_PROGRAM, FEE_MINT);
    assert_eq!(
        mint::transfer_fee(&chain, &key, &TOKEN_2022_PROGRAM),
        Ok(Some(fee))
    );
    assert_eq!(
        mint::transfer_guards(FEE_MINT),
        Ok(mint::TransferGuards::default())
    );
}

/// A fee extension whose schedules withhold nothing, a hook with no
/// program, a pause that is off, accounts that start initialized: a
/// transfer delivers what is sent and nothing stops it. Both mints can be
/// armed by their issuer: they are guarded.
#[test]
fn what_is_there_and_not_armed_is_read_as_such() {
    let fee = mint::transfer_fee_config(PYUSD_MINT).unwrap().unwrap();
    assert_eq!((fee.older.epoch, fee.newer.epoch), (605, 605));
    assert!(!fee.charges(None));
    let chain = held(PYUSD, TOKEN_2022_PROGRAM, PYUSD_MINT);
    assert_eq!(
        mint::transfer_fee(&chain, &PYUSD, &TOKEN_2022_PROGRAM),
        Ok(None)
    );
    for guarded in [PYUSD_MINT, XSTOCK_MINT] {
        let guards = mint::transfer_guards(guarded).unwrap();
        assert!(!guards.blocks_transfer());
        assert!(guards.guarded);
        assert_eq!(guards.transfer_hook, None);
        assert!(!guards.paused && !guards.non_transferable && !guards.frozen_by_default);
    }
    assert_eq!(mint::transfer_fee_config(XSTOCK_MINT), Ok(None));
    assert_eq!(mint::transfer_guards(USDC_MINT), Ok(Default::default()));
    assert_eq!(mint::transfer_fee_config(USDC_MINT), Ok(None));
}

/// **The length of a token account is what the chain made it.**
///
/// The associated account of the xStock mint is 179 bytes: the 165 of any
/// token account, the byte that says "account", and three extensions, each
/// after four bytes of type and length: an empty immutable owner, an empty
/// pausable account, one byte for the hook. Six of the mint's eight
/// extensions oblige its accounts to nothing.
///
/// The other account, of the fee-and-hook mint, is not an associated one
/// and has no immutable owner: 183 bytes, with eight bytes of withheld fee
/// and one for the hook. The associated account of that mint is four bytes
/// longer.
#[test]
fn the_account_of_a_mint_is_as_long_as_the_mint_obliges() {
    assert_eq!(XSTOCK_ACCOUNT.len(), 179);
    assert_eq!(
        mint::token_account_len(XSTOCK_MINT, &TOKEN_2022_PROGRAM),
        Ok(Some(XSTOCK_ACCOUNT.len()))
    );
    assert_eq!(PYUSD_ACCOUNT.len(), 183);
    assert_eq!(
        mint::token_account_len(PYUSD_MINT, &TOKEN_2022_PROGRAM),
        Ok(Some(PYUSD_ACCOUNT.len() + 4))
    );
    assert_eq!(
        mint::token_account_len(FEE_MINT, &TOKEN_2022_PROGRAM),
        Ok(Some(182))
    );
    assert_eq!(
        mint::token_account_len(USDC_MINT, &TOKEN_PROGRAM),
        Ok(Some(account::TOKEN_ACCOUNT_LEN))
    );
}

/// The address the chain holds this account at is the one derived from its
/// owner, the token program and the mint: the derivation, checked against
/// the chain itself and not against another implementation of it.
#[test]
fn the_associated_account_is_where_the_chain_has_it() {
    let read = account::decode(XSTOCK_ACCOUNT, &TOKEN_2022_PROGRAM).unwrap();
    assert_eq!((read.mint, read.owner), (XSTOCK, XSTOCK_ACCOUNT_OWNER));
    assert_eq!(
        pda::ata(&read.owner, &TOKEN_2022_PROGRAM, &read.mint),
        Some(XSTOCK_ACCOUNT_KEY)
    );
    // Under the other token program it is another address.
    assert_ne!(
        pda::ata(&read.owner, &TOKEN_PROGRAM, &read.mint),
        Some(XSTOCK_ACCOUNT_KEY)
    );
}

/// The balances and the states the node's parser reports for the two
/// accounts, to the atom.
#[test]
fn a_token_account_reads_as_the_node_reports_it() {
    let vault = account::decode(PYUSD_ACCOUNT, &TOKEN_2022_PROGRAM).unwrap();
    assert_eq!(vault.mint, PYUSD);
    assert_eq!(vault.amount, 345_590_553_253);
    assert!(!vault.frozen);
    let empty = account::decode(XSTOCK_ACCOUNT, &TOKEN_2022_PROGRAM).unwrap();
    assert_eq!(empty.amount, 0);
    assert!(!empty.frozen);
    let chain = held(XSTOCK_ACCOUNT_KEY, TOKEN_2022_PROGRAM, PYUSD_ACCOUNT);
    assert_eq!(
        account::balance(&chain, &XSTOCK_ACCOUNT_KEY),
        Ok(345_590_553_253)
    );
    // An account with extensions is not one of SPL Token's, and a mint is
    // not an account.
    assert_eq!(account::decode(PYUSD_ACCOUNT, &TOKEN_PROGRAM), None);
    for mint in [USDC_MINT, PYUSD_MINT, FEE_MINT, XSTOCK_MINT] {
        assert_eq!(account::decode(mint, &TOKEN_2022_PROGRAM), None);
        assert_eq!(account::decode(mint, &TOKEN_PROGRAM), None);
    }
}

/// Mainnet's `Rent` sysvar: 5,080 lamports a byte, with a threshold of one.
/// An associated token account of SPL Token costs 1,488,440 lamports.
#[test]
fn rent_is_what_the_sysvar_says() {
    assert_eq!(rent::lamports_per_byte(RENT), Some(5_080));
    let chain = held(RENT_SYSVAR, Address::default(), RENT);
    assert_eq!(rent::lamports_per_byte_or_ceiling(&chain), Some(5_080));
    assert_eq!(rent::exempt(account::TOKEN_ACCOUNT_LEN, 5_080), 1_488_440);
    assert_eq!(rent::exempt(XSTOCK_ACCOUNT.len(), 5_080), 1_559_560);
}
