//! The repository's public protocol modules, in one list.
//!
//! A build starts its router with [`public`], then adds its own modules:
//!
//! ```no_run
//! # fn mine() -> Vec<dad_router::Module> { Vec::new() }
//! let modules: Vec<dad_router::Module> = dad_modules::public().into_iter().chain(mine()).collect();
//! # let _ = modules;
//! ```
//!
//! # Guarantees
//!
//! - This is the only crate outside `venues/` that names the modules. A module
//!   added under `venues/` must add its line here; this crate's tests fail
//!   until it does.
//! - Every module listed is stable but those its line marks `.experimental()`.
//!
//! # Limits
//!
//! - A newly merged module is listed as `.experimental()`: it is off unless a
//!   router's `profile.experimental` names it, until the maintainers make it
//!   stable.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use dad_router::{Module, Named, Partner, Shared, SideByte, Stop, SwapCalls, Waived};

/// **Every public module**, in the order of their folders under `venues/`,
/// each with its decoder where its folder has one: what the self-check
/// reads the venue's fills with; and with what its swaps say to the
/// check ([`SwapCalls`]): the side each pins, and those the module's quote
/// does not price.
pub fn public() -> Vec<Module> {
    vec![
        Module::new(&dad_venue_add_decimals::MODULE)
            .swap_calls(WRAPPERS)
            .experimental(),
        Module::new(&dad_venue_aldrin::MODULE)
            .decoder(&dad_venue_aldrin::decode::DECODER)
            .swap_calls(ONE_SWAP)
            .experimental(),
        Module::new(&dad_venue_archer::MODULE)
            .swap_calls(ARCHER_SWAP)
            .experimental(),
        Module::new(&dad_venue_bankineco::MODULE)
            .swap_calls(STAR_VAULTS)
            .experimental(),
        Module::new(&dad_venue_bonkswap::MODULE)
            .decoder(&dad_venue_bonkswap::DECODER)
            .swap_calls(REFERRED_SWAP)
            .experimental(),
        Module::new(&dad_venue_boop_fun::MODULE)
            .decoder(&dad_venue_boop_fun::decode::DECODER)
            .swap_calls(BOOP)
            .experimental(),
        Module::new(&dad_venue_byreal::MODULE)
            .decoder(&dad_venue_byreal::decode::DECODER)
            .swap_calls(BYREAL),
        Module::new(&dad_venue_crema::MODULE)
            .decoder(&dad_venue_crema::decode::DECODER)
            .swap_calls(AMOUNT_SIDE)
            .experimental(),
        Module::new(&dad_venue_deriverse::MODULE)
            .swap_calls(DERIVERSE)
            .experimental(),
        Module::new(&dad_venue_dexlab::MODULE)
            .decoder(&dad_venue_dexlab::DECODER)
            .swap_calls(TAGGED_SWAP)
            .experimental(),
        Module::new(&dad_venue_dlmm_pro::MODULE)
            .decoder(&dad_venue_dlmm_pro::decode::DECODER)
            .swap_calls(TICKS),
        Module::new(&dad_venue_fluxbeam::MODULE).swap_calls(TAGGED_SWAP),
        Module::new(&dad_venue_gavel::MODULE)
            .swap_calls(SIDE_AND_TYPE)
            .experimental(),
        Module::new(&dad_venue_guacswap::MODULE)
            .decoder(&dad_venue_guacswap::DECODER)
            .swap_calls(REFERRED_SWAP)
            .experimental(),
        Module::new(&dad_venue_heaven::MODULE).decoder(&dad_venue_heaven::decode::DECODER),
        Module::new(&dad_venue_helium::MODULE)
            .swap_calls(REDEMPTION)
            .experimental(),
        Module::new(&dad_venue_huma::MODULE)
            .swap_calls(LENDERS)
            .experimental(),
        Module::new(&dad_venue_hylo_exchange::MODULE)
            .swap_calls(DOLLAR_MINTS)
            .experimental(),
        Module::new(&dad_venue_jup_earn::MODULE)
            .swap_calls(LENDINGS)
            .experimental(),
        Module::new(&dad_venue_juplend::MODULE).swap_calls(MARKET_POOLS),
        Module::new(&dad_venue_m_swap::MODULE)
            .swap_calls(DOLLAR_SWAPS)
            .experimental(),
        Module::new(&dad_venue_manifest::MODULE)
            .swap_calls(MANIFEST_SWAP)
            .experimental(),
        Module::new(&dad_venue_memefun::MODULE)
            .decoder(&dad_venue_memefun::decode::DECODER)
            .swap_calls(MEMEFUN)
            .experimental(),
        Module::new(&dad_venue_metadao::MODULE)
            .decoder(&dad_venue_metadao::decode::DECODER)
            .swap_calls(METADAO)
            .experimental(),
        Module::new(&dad_venue_meteora_damm_v1::MODULE)
            .decoder(&dad_venue_meteora_damm_v1::decode::DECODER)
            .swap_calls(ONE_SWAP),
        Module::new(&dad_venue_meteora_damm_v2::MODULE)
            .decoder(&dad_venue_meteora_damm_v2::decode::DECODER)
            .swap_calls(SWAP_THEN_SWAP2[0]),
        Module::new(&dad_venue_meteora_dbc::MODULE)
            .decoder(&dad_venue_meteora_dbc::decode::DECODER)
            .swap_calls(SWAP_THEN_SWAP2[1]),
        Module::new(&dad_venue_meteora_dlmm::MODULE)
            .decoder(&dad_venue_meteora_dlmm::decode::DECODER)
            .swap_calls(BINS),
        Module::new(&dad_venue_moonit::MODULE).decoder(&dad_venue_moonit::decode::DECODER),
        Module::new(&dad_venue_omnipair::MODULE)
            .decoder(&dad_venue_omnipair::DECODER)
            .swap_calls(ONE_SWAP)
            .experimental(),
        Module::new(&dad_venue_openbook_v2::MODULE)
            .swap_calls(LOTS_TAKEN)
            .experimental(),
        Module::new(&dad_venue_orca_v1::MODULE)
            .decoder(&dad_venue_orca_v1::DECODER)
            .swap_calls(TAGGED_SWAP)
            .experimental(),
        Module::new(&dad_venue_orca_v2::MODULE)
            .decoder(&dad_venue_orca_v2::DECODER)
            .swap_calls(TAGGED_SWAP)
            .experimental(),
        Module::new(&dad_venue_orca_whirlpool::MODULE)
            .decoder(&dad_venue_orca_whirlpool::decode::DECODER)
            .swap_calls(WHIRLPOOLS),
        Module::new(&dad_venue_pancakeswap::MODULE)
            .decoder(&dad_venue_pancakeswap::decode::DECODER)
            .swap_calls(PANCAKESWAP),
        Module::new(&dad_venue_penguin::MODULE)
            .decoder(&dad_venue_penguin::DECODER)
            .swap_calls(TAGGED_SWAP)
            .experimental(),
        Module::new(&dad_venue_perena::MODULE)
            .swap_calls(NUMERAIRE)
            .experimental(),
        Module::new(&dad_venue_pumpfun::MODULE)
            .decoder(&dad_venue_pumpfun::decode::DECODER)
            .swap_calls(CURVES),
        Module::new(&dad_venue_pumpswap::MODULE)
            .decoder(&dad_venue_pumpswap::decode::DECODER)
            .swap_calls(CURVE_POOLS),
        Module::new(&dad_venue_raydium_clmm::MODULE)
            .decoder(&dad_venue_raydium_clmm::decode::DECODER)
            .swap_calls(CONCENTRATED),
        Module::new(&dad_venue_raydium_cpmm::MODULE)
            .decoder(&dad_venue_raydium_cpmm::decode::DECODER)
            .swap_calls(BASE_INPUT_OUTPUT),
        Module::new(&dad_venue_raydium_launchlab::MODULE)
            .decoder(&dad_venue_raydium_launchlab::decode::DECODER)
            .swap_calls(BUYS_AND_SALES),
        Module::new(&dad_venue_raydium_v4::MODULE)
            .decoder(&dad_venue_raydium_v4::decode::DECODER)
            .swap_calls(ONE_BYTE_SWAPS),
        Module::new(&dad_venue_rise::MODULE)
            .decoder(&dad_venue_rise::decode::DECODER)
            .swap_calls(RISE)
            .experimental(),
        Module::new(&dad_venue_saber::MODULE)
            .swap_calls(STABLE_SWAP)
            .experimental(),
        Module::new(&dad_venue_sanctum_infinity::MODULE)
            .swap_calls(INFINITY_SWAPS)
            .experimental(),
        Module::new(&dad_venue_sanctum_multi::MODULE)
            .swap_calls(STAKE_POOLS)
            .experimental(),
        Module::new(&dad_venue_sanctum_single::MODULE)
            .swap_calls(STAKE_POOLS)
            .experimental(),
        Module::new(&dad_venue_sanctum_sols::MODULE)
            .swap_calls(SOL_CLAIMS)
            .experimental(),
        Module::new(&dad_venue_saros::MODULE)
            .decoder(&dad_venue_saros::DECODER)
            .swap_calls(TAGGED_SWAP)
            .experimental(),
        Module::new(&dad_venue_saros_dlmm::MODULE)
            .decoder(&dad_venue_saros_dlmm::decode::DECODER)
            .swap_calls(BOOK_SIDE)
            .experimental(),
        Module::new(&dad_venue_scale_amm::MODULE)
            .decoder(&dad_venue_scale_amm::decode::DECODER)
            .swap_calls(BUY_AND_SELL)
            .experimental(),
        Module::new(&dad_venue_sendfun_amm::MODULE)
            .decoder(&dad_venue_sendfun_amm::decode::DECODER)
            .swap_calls(SENDFUN_AMM)
            .experimental(),
        Module::new(&dad_venue_sendfun_launchpad::MODULE)
            .decoder(&dad_venue_sendfun_launchpad::decode::DECODER)
            .swap_calls(SENDFUN_LAUNCHPAD)
            .experimental(),
        Module::new(&dad_venue_solayer::MODULE)
            .swap_calls(WRAPPED_STAKE)
            .experimental(),
        Module::new(&dad_venue_stabble_clmm::MODULE)
            .decoder(&dad_venue_stabble_clmm::decode::DECODER)
            .swap_calls(CONCENTRATED)
            .experimental(),
        Module::new(&dad_venue_stabble_stable::MODULE)
            .swap_calls(STABBLE_SWAPS)
            .experimental(),
        Module::new(&dad_venue_stabble_weighted::MODULE)
            .swap_calls(STABBLE_SWAPS)
            .experimental(),
        Module::new(&dad_venue_stableswap::MODULE)
            .swap_calls(STABLESWAP)
            .experimental(),
        Module::new(&dad_venue_stake_pool::MODULE)
            .swap_calls(STAKE_POOLS)
            .experimental(),
        Module::new(&dad_venue_stepn::MODULE)
            .decoder(&dad_venue_stepn::DECODER)
            .swap_calls(TAGGED_SWAP)
            .experimental(),
        Module::new(&dad_venue_token_swap::MODULE)
            .decoder(&dad_venue_token_swap::DECODER)
            .swap_calls(TAGGED_SWAP)
            .experimental(),
        Module::new(&dad_venue_trends::MODULE)
            .decoder(&dad_venue_trends::decode::DECODER)
            .swap_calls(TRENDS)
            .experimental(),
        Module::new(&dad_venue_vault_liquid::MODULE)
            .swap_calls(UNSTAKER)
            .experimental(),
        Module::new(&dad_venue_virtuals::MODULE)
            .decoder(&dad_venue_virtuals::decode::DECODER)
            .swap_calls(VIRTUALS)
            .experimental(),
        Module::new(&dad_venue_voltr::MODULE)
            .swap_calls(SHARE_VAULTS)
            .experimental(),
        Module::new(&dad_venue_xorca::MODULE)
            .swap_calls(STAKE_XORCA)
            .experimental(),
    ]
}

/// No swap stated: what each list is not given.
const NONE: SwapCalls = SwapCalls::NONE;

/// **A launch curve's `buy_token` and `sell_token`**: each pins its
/// input. The program has no exact-out shape.
const BOOP: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_boop_fun::program::instruction::BUY,
        &dad_venue_boop_fun::program::instruction::SELL,
    ],
    ..NONE
};

/// **A hybrid book and pool's `swap`**: it pins its input. The program
/// takes no exact-out shape the module prices.
const DERIVERSE: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_deriverse::program::instruction::SWAP],
    ..NONE
};

/// **The pools of a token-swap program**: `Swap`, told by its one-byte
/// tag, pins its input.
const TAGGED_SWAP: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_fluxbeam::program::instruction::SWAP],
    ..NONE
};

/// **A constant product's `Swap` that says its side and its type in two
/// bytes**, told by its one-byte tag: the type, past the side, is 0 where
/// it pins the input and 1 where it pins the output.
const SIDE_AND_TYPE: SwapCalls = SwapCalls {
    by_byte: &[SideByte {
        call: &dad_venue_gavel::program::instruction::SWAP,
        at: dad_venue_gavel::trade::MODE_AT as usize,
        exact_in: dad_venue_gavel::trade::EXACT_IN,
        exact_out: dad_venue_gavel::trade::EXACT_OUT,
        partial: None,
    }],
    ..NONE
};

/// **Concentrated pools' `swap` that says the side it pins in a byte**, past
/// the direction: 1 where the amount is the input and 0 where it is the
/// output.
const AMOUNT_SIDE: SwapCalls = {
    use dad_venue_crema::{program::instruction, trade};
    SwapCalls {
        by_byte: &[SideByte {
            call: &instruction::SWAP,
            at: trade::MODE_AT as usize,
            exact_in: trade::MODE_EXACT_IN,
            exact_out: trade::MODE_EXACT_OUT,
            partial: None,
        }],
        ..NONE
    }
};

/// **A liquidity book's `swap` that says the side it pins in a byte**: the
/// type, past the direction, is 0 where it pins the input and 1 where it
/// pins the output.
const BOOK_SIDE: SwapCalls = {
    use dad_venue_saros_dlmm::{program::instruction, trade};
    SwapCalls {
        by_byte: &[SideByte {
            call: &instruction::SWAP,
            at: trade::MODE_AT as usize,
            exact_in: trade::MODE_EXACT_IN,
            exact_out: trade::MODE_EXACT_OUT,
            partial: None,
        }],
        ..NONE
    }
};

/// **A pool's `buy` and `sell` that both pin their input**, told by their
/// first eight bytes.
const BUY_AND_SELL: SwapCalls = {
    use dad_venue_scale_amm::program::instruction;
    SwapCalls {
        exact_in: &[&instruction::BUY, &instruction::SELL],
        ..NONE
    }
};

/// **A stable-swap pool**: the one-byte `Swap` tag pins the input.
const STABLE_SWAP: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_saber::program::instruction::SWAP],
    ..NONE
};

/// **stabble's pool swaps**: `swap` and `swap_v2`, told by their Anchor
/// discriminators, each pinning its input; the weighted pools' program's
/// are the same.
const STABBLE_SWAPS: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_stabble_stable::program::instruction::SWAP,
        &dad_venue_stabble_stable::program::instruction::SWAP_V2,
    ],
    ..NONE
};

/// **A pair of stablecoins at a fixed rate**: `swap`, told by its Anchor
/// discriminator, pins its input. One that carries a proof signed by the
/// exchange's router runs at the fee the proof names: the module quotes the
/// one that carries none, at the pair's.
const STABLESWAP: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_stableswap::program::instruction::SWAP],
    partner: Some(Partner {
        at: dad_venue_stableswap::trade::PROOF_AT,
        none: dad_venue_stableswap::trade::NO_PROOF,
    }),
    ..NONE
};

/// **Pools of a unit of account**: a pair of swaps for each side pinned,
/// with the caller's guess of the curve's answers and without, told by
/// their Anchor discriminators.
const NUMERAIRE: SwapCalls = {
    use dad_venue_perena::program::instruction as i;
    SwapCalls {
        exact_in: &[&i::SWAP_EXACT_IN, &i::SWAP_EXACT_IN_HINTED],
        exact_out: &[&i::SWAP_EXACT_OUT, &i::SWAP_EXACT_OUT_HINTED],
        ..NONE
    }
};

/// **Vaults of a savings dollar**: a deposit that mints shares and a
/// withdrawal that burns them, told by their Anchor discriminators; both
/// pin their input.
const STAR_VAULTS: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_bankineco::program::instruction::DEPOSIT,
        &dad_venue_bankineco::program::instruction::WITHDRAW,
    ],
    ..NONE
};

/// **Claims on SOL**: wrapped SOL in for the pool's token, and the token
/// burnt for wrapped SOL, told by their first byte; both pin their input.
const SOL_CLAIMS: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_sanctum_sols::program::instruction::DEPOSIT,
        &dad_venue_sanctum_sols::program::instruction::WITHDRAW,
    ],
    ..NONE
};

/// **The pools of the stake pool program**: SOL in for the pool's token,
/// and the token in for SOL, each with a least output or none, told by
/// their first byte; all pin their input. A deposit names its referrer,
/// who gets a share of the fee: the module's own trades name the account
/// they pay. A withdrawal out of the account of the fees pays none.
const STAKE_POOLS: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_stake_pool::program::instruction::DEPOSIT,
        &dad_venue_stake_pool::program::instruction::WITHDRAW,
        &dad_venue_stake_pool::program::instruction::DEPOSIT_UNBOUND,
        &dad_venue_stake_pool::program::instruction::WITHDRAW_UNBOUND,
    ],
    shared: &[
        Shared {
            call: &dad_venue_stake_pool::program::instruction::DEPOSIT,
            to: 6,
            paid: 4,
        },
        Shared {
            call: &dad_venue_stake_pool::program::instruction::DEPOSIT_UNBOUND,
            to: 6,
            paid: 4,
        },
    ],
    waived: &[
        Waived {
            call: &dad_venue_stake_pool::program::instruction::WITHDRAW,
            from: 3,
            fee: 6,
        },
        Waived {
            call: &dad_venue_stake_pool::program::instruction::WITHDRAW_UNBOUND,
            from: 3,
            fee: 6,
        },
    ],
    ..NONE
};

/// **Wrapped stake**: a vault's asset in for its own token, and the token
/// burnt for the asset, told by their Anchor discriminators; both pin
/// their input.
const WRAPPED_STAKE: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_solayer::program::instruction::DELEGATE,
        &dad_venue_solayer::program::instruction::UNDELEGATE,
    ],
    ..NONE
};

/// **A stake of ORCA**, told by its first byte; it pins its input. The way
/// back is no swap.
const STAKE_XORCA: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_xorca::program::instruction::STAKE],
    ..NONE
};

/// **An unstaker**: a stake pool's token sold with its input pinned, and
/// bought with its output pinned, told by their Anchor discriminators.
const UNSTAKER: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_vault_liquid::program::instruction::SELL],
    exact_out: &[&dad_venue_vault_liquid::program::instruction::BUY],
    ..NONE
};

/// **A treasury's redemption**, told by its Anchor discriminator; it pins
/// its input. There is no way back.
const REDEMPTION: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_helium::program::instruction::REDEEM],
    ..NONE
};

/// **The lenders**: a token lent and its interest-bearing one redeemed,
/// each pinning its input, and a withdrawal that pins its output.
const LENDINGS: SwapCalls = {
    use dad_venue_jup_earn::program::instruction as i;
    SwapCalls {
        exact_in: &[&i::DEPOSIT, &i::REDEEM],
        exact_out: &[&i::WITHDRAW],
        ..NONE
    }
};

/// **Infinity's swaps**, each side pinned, the earlier ones and
/// those that mint and burn INF with them.
const INFINITY_SWAPS: SwapCalls = {
    use dad_venue_sanctum_infinity::program::instruction as i;
    SwapCalls {
        exact_in: &[
            &i::SWAP_EXACT_IN,
            &i::SWAP_EXACT_IN_V1,
            &i::ADD_LIQUIDITY,
            &i::REMOVE_LIQUIDITY,
        ],
        exact_out: &[&i::SWAP_EXACT_OUT, &i::SWAP_EXACT_OUT_V1],
        ..NONE
    }
};

/// **A swap of one dollar for another**, which pins an amount of dollars:
/// the input, but where that is worth more than a dollar an atom.
const DOLLAR_SWAPS: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_m_swap::program::instruction::SWAP],
    ..NONE
};

/// **Hylo's swaps**, each pinning its input: hyUSD and the leveraged tokens
/// minted, redeemed and swapped, and the swaps that rebalance a pair.
const DOLLAR_MINTS: SwapCalls = {
    use dad_venue_hylo_exchange::program::instruction as i;
    SwapCalls {
        exact_in: &[
            &i::MINT_STABLE,
            &i::REDEEM_STABLE,
            &i::MINT_LEVER,
            &i::REDEEM_LEVER,
            &i::STABLE_TO_LEVER,
            &i::LEVER_TO_STABLE,
            &i::MINT_STABLE_STAKED,
            &i::REDEEM_STABLE_STAKED,
            &i::MINT_LEVER_STAKED,
            &i::REDEEM_LEVER_STAKED,
            &i::STABLE_TO_LEVER_STAKED,
            &i::LEVER_TO_STABLE_STAKED,
            &i::SWAP_STAKED,
            &i::MINT_STABLE_USDC,
            &i::REDEEM_STABLE_USDC,
            &i::BUY,
            &i::BUY_ALL,
            &i::SELL,
            &i::BUY_STAKED,
            &i::BUY_ALL_STAKED,
            &i::SELL_STAKED,
        ],
        ..NONE
    }
};

/// **A lending pool's modes**: a deposit and a withdrawal at once, each
/// pinning its input.
const LENDERS: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_huma::program::instruction::DEPOSIT,
        &dad_venue_huma::program::instruction::INSTANT_WITHDRAW,
    ],
    ..NONE
};

/// **Share vaults**: a deposit and a withdrawal at once, each pinning its
/// input.
const SHARE_VAULTS: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_voltr::program::instruction::DEPOSIT,
        &dad_venue_voltr::program::instruction::INSTANT_WITHDRAW,
    ],
    ..NONE
};

/// **The decimal wrappers**: `deposit` wraps and `withdraw` unwraps, each
/// pinning its input; what is no whole atom of the token given back stays
/// with the trader.
const WRAPPERS: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_add_decimals::program::instruction::DEPOSIT,
        &dad_venue_add_decimals::program::instruction::WITHDRAW,
    ],
    ..NONE
};

/// **An order book's `Swap` that names lots**, told by its one-byte tag:
/// it pins its input.
const ARCHER_SWAP: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_archer::program::instruction::SWAP],
    ..NONE
};

/// **An order book's `Swap` that names atoms**, told by its one-byte tag:
/// it pins its input.
const MANIFEST_SWAP: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_manifest::program::instruction::SWAP],
    ..NONE
};

/// **An order book's take that settles in the call**, in lots: it pins its
/// input.
const LOTS_TAKEN: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_openbook_v2::program::instruction::PLACE_TAKE_ORDER],
    ..NONE
};

/// **The first stable and constant-product pools**: `swap`, their one
/// swap, pins its input, the amount past its first eight bytes; a trader
/// that names its own account for a host's share of the fee is paid that
/// share back, and sends less than the program priced.
const ONE_SWAP: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_meteora_damm_v1::program::instruction::SWAP],
    named: &[Named {
        call: &dad_venue_meteora_damm_v1::program::instruction::SWAP,
        at: 8,
    }],
    ..NONE
};

/// **The constant-product pools whose swap names a referrer**: [`ONE_SWAP`],
/// a share of the fee taken out of the output for the referrer's account of
/// it. The module's own trades name the trader's: a swap that paid it to
/// another is not the module's to quote.
const REFERRED_SWAP: SwapCalls = {
    use dad_venue_bonkswap::{program::instruction, trade};
    SwapCalls {
        shared: &[
            Shared {
                call: &instruction::SWAP,
                to: trade::REFERRER_X_AT,
                paid: trade::TRADER_X_AT,
            },
            Shared {
                call: &instruction::SWAP,
                to: trade::REFERRER_Y_AT,
                paid: trade::TRADER_Y_AT,
            },
        ],
        ..ONE_SWAP
    }
};

/// **The pools of price bins**: `swap` and `swap2` pin the input,
/// `swap_exact_out` and `swap_exact_out2` the output.
const BINS: SwapCalls = {
    use dad_venue_meteora_dlmm::program::instruction as i;
    SwapCalls {
        exact_in: &[&i::SWAP, &i::SWAP2],
        exact_out: &[&i::SWAP_EXACT_OUT, &i::SWAP_EXACT_OUT2],
        ..NONE
    }
};

/// **The pools that are positions in a lending market**: `swap_in` pins the
/// input, `swap_out` the output.
const MARKET_POOLS: SwapCalls = {
    use dad_venue_juplend::program::instruction as i;
    SwapCalls {
        exact_in: &[&i::SWAP_IN],
        exact_out: &[&i::SWAP_OUT],
        ..NONE
    }
};

/// **The pools of ticks and limit orders**: `swap` pins the input.
const TICKS: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_dlmm_pro::program::instruction::SWAP],
    ..NONE
};

/// **The launch curves quoted in a token or SOL that move to pools of
/// their own**: `buy_exact_in` and `sell_exact_in` pin the input,
/// `buy_exact_out` and `sell_exact_out` the output. Each names a sharer's
/// rate, a cut on top of the curve's fees that the trader's front end
/// sets and the module's legs leave at zero: a swap whose rate is more
/// than nothing is not the module's to quote.
const BUYS_AND_SALES: SwapCalls = {
    use dad_venue_raydium_launchlab::program::instruction as i;
    use dad_venue_raydium_launchlab::trade::SHARE_FEE_RATE_AT;
    const AT: usize = SHARE_FEE_RATE_AT as usize;
    SwapCalls {
        exact_in: &[&i::BUY_EXACT_IN, &i::SELL_EXACT_IN],
        exact_out: &[&i::BUY_EXACT_OUT, &i::SELL_EXACT_OUT],
        surcharged: &[
            Named {
                call: &i::BUY_EXACT_IN,
                at: AT,
            },
            Named {
                call: &i::SELL_EXACT_IN,
                at: AT,
            },
            Named {
                call: &i::BUY_EXACT_OUT,
                at: AT,
            },
            Named {
                call: &i::SELL_EXACT_OUT,
                at: AT,
            },
        ],
        ..NONE
    }
};

/// **The pools whose swaps are told by one byte**: `swap_base_in` and
/// `swap_base_in_v2` pin the input, `swap_base_out` and
/// `swap_base_out_v2` the output.
const ONE_BYTE_SWAPS: SwapCalls = {
    use dad_venue_raydium_v4::program::instruction as i;
    SwapCalls {
        exact_in: &[&[i::SWAP_BASE_IN], &[i::SWAP_BASE_IN_V2]],
        exact_out: &[&[i::SWAP_BASE_OUT], &[i::SWAP_BASE_OUT_V2]],
        ..NONE
    }
};

/// **The two venues whose `swap` pins its input**, and whose `swap2`
/// says its side in its mode, the byte past its two amounts: 0 pins the
/// input, 2 the output, 1 what the pool can fill of the input, which may
/// end before the amount it names. The curves' `swap2_with_transfer_hook`
/// is judged on the side its fill matches: its mode is not read.
const SWAP_THEN_SWAP2: [SwapCalls; 2] = [
    SwapCalls {
        exact_in: &[&dad_venue_meteora_damm_v2::program::instruction::SWAP],
        by_byte: &[SideByte {
            call: &dad_venue_meteora_damm_v2::program::instruction::SWAP2,
            at: 24,
            exact_in: 0,
            exact_out: 2,
            partial: Some(1),
        }],
        stops: &[Stop {
            call: &dad_venue_meteora_damm_v2::program::instruction::SWAP2,
            amount: 8,
            limit: None,
        }],
        ..NONE
    },
    SwapCalls {
        exact_in: &[&dad_venue_meteora_dbc::program::instruction::SWAP],
        by_byte: &[SideByte {
            call: &dad_venue_meteora_dbc::program::instruction::SWAP2,
            at: 24,
            exact_in: 0,
            exact_out: 2,
            partial: Some(1),
        }],
        stops: &[Stop {
            call: &dad_venue_meteora_dbc::program::instruction::SWAP2,
            amount: 8,
            limit: None,
        }],
        ..NONE
    },
];

/// **The concentrated pools' `swap` and `swap_v2`**, `swap` and
/// `swap_v2` the first bytes of the program's two: each says which amount
/// is pinned in one byte past its amount, its threshold and its price
/// limit, 1 where it is the input, 0 where it is the output.
const fn sides_by_byte(swap: &'static [u8], swap_v2: &'static [u8]) -> [SideByte; 2] {
    const fn side(call: &'static [u8]) -> SideByte {
        SideByte {
            call,
            at: 40,
            exact_in: 1,
            exact_out: 0,
            partial: None,
        }
    }
    [side(swap), side(swap_v2)]
}

/// The amount each of the two pins is the first, and a swap that reached
/// its price limit stopped short of it.
const fn named_first(swap: &'static [u8], swap_v2: &'static [u8]) -> [Named; 2] {
    [
        Named { call: swap, at: 8 },
        Named {
            call: swap_v2,
            at: 8,
        },
    ]
}

/// Each of the two may end at its price limit, on an input that rounds up
/// to all of its amount.
const fn limited(swap: &'static [u8], swap_v2: &'static [u8]) -> [Stop; 2] {
    const fn stop(call: &'static [u8]) -> Stop {
        Stop {
            call,
            amount: 8,
            limit: Some(24),
        }
    }
    [stop(swap), stop(swap_v2)]
}

/// **The pools of ticks of the first concentrated program**.
const WHIRLPOOLS: SwapCalls = {
    use dad_venue_orca_whirlpool::program::instruction as i;
    const SIDES: [SideByte; 2] = sides_by_byte(&i::SWAP, &i::SWAP_V2);
    const NAMED: [Named; 2] = named_first(&i::SWAP, &i::SWAP_V2);
    const STOPS: [Stop; 2] = limited(&i::SWAP, &i::SWAP_V2);
    SwapCalls {
        by_byte: &SIDES,
        named: &NAMED,
        stops: &STOPS,
        ..NONE
    }
};

/// **The concentrated pools of the second program**.
const BYREAL: SwapCalls = {
    use dad_venue_byreal::program::instruction as i;
    const SIDES: [SideByte; 2] = sides_by_byte(&i::SWAP, &i::SWAP_V2);
    const NAMED: [Named; 2] = named_first(&i::SWAP, &i::SWAP_V2);
    const STOPS: [Stop; 2] = limited(&i::SWAP, &i::SWAP_V2);
    SwapCalls {
        by_byte: &SIDES,
        named: &NAMED,
        stops: &STOPS,
        ..NONE
    }
};

/// **The concentrated pools of the fourth program**.
const PANCAKESWAP: SwapCalls = {
    use dad_venue_pancakeswap::program::instruction as i;
    const SIDES: [SideByte; 2] = sides_by_byte(&i::SWAP, &i::SWAP_V2);
    const NAMED: [Named; 2] = named_first(&i::SWAP, &i::SWAP_V2);
    const STOPS: [Stop; 2] = limited(&i::SWAP, &i::SWAP_V2);
    SwapCalls {
        by_byte: &SIDES,
        named: &NAMED,
        stops: &STOPS,
        ..NONE
    }
};

/// **The concentrated pools of the third program**.
const CONCENTRATED: SwapCalls = {
    use dad_venue_raydium_clmm::program::instruction as i;
    const SIDES: [SideByte; 2] = sides_by_byte(&i::SWAP, &i::SWAP_V2);
    const NAMED: [Named; 2] = named_first(&i::SWAP, &i::SWAP_V2);
    const STOPS: [Stop; 2] = limited(&i::SWAP, &i::SWAP_V2);
    SwapCalls {
        by_byte: &SIDES,
        named: &NAMED,
        stops: &STOPS,
        ..NONE
    }
};

/// A curve's buy of an amount of quote that gets the last tokens left takes
/// what they cost and no more, on an input the curve rounds up.
const fn last_buy(call: &'static [u8]) -> Stop {
    Stop {
        call,
        amount: 8,
        limit: None,
    }
}

/// **The launch curves**: a buy of an amount of quote and every sale pin
/// the input, a buy of an amount of tokens the output; a curve hop of the
/// pool program's route (`multi_hop_curve_swap`), and a trade the Mayhem
/// program makes for its agent, are charged on rules the module does not
/// quote.
const CURVES: SwapCalls = {
    use dad_venue_pumpfun::decode::discriminator as d;
    use dad_venue_pumpfun::program::instruction as i;
    SwapCalls {
        exact_in: &[
            &d::BUY_EXACT_SOL_IN,
            &d::SELL,
            &i::BUY_EXACT_QUOTE_IN_V2,
            &i::SELL_V2,
            &i::BUY_EXACT_QUOTE_IN_V3,
            &i::SELL_V3,
        ],
        exact_out: &[&d::BUY, &i::BUY_V2, &i::BUY_V3],
        by_byte: &[],
        named: &[],
        stops: &[
            last_buy(&d::BUY_EXACT_SOL_IN),
            last_buy(&i::BUY_EXACT_QUOTE_IN_V2),
            last_buy(&i::BUY_EXACT_QUOTE_IN_V3),
        ],
        unquoted: &[&d::MULTI_HOP_CURVE_SWAP],
        surcharged: &[],
        unquoted_routes: &[dad_venue_pumpfun::program::MAYHEM_PROGRAM],
        partner: None,
        shared: &[],
        waived: &[],
    }
};

/// **The curves' pools**: a buy of an amount of quote and every sale pin
/// the input, a buy of an amount of base the output; the hops of the
/// program's own route (`multi_hop_swap`), a buy whose coins the program
/// burns (`boost_buy_and_burn`), which pays no fee, and a trade the Mayhem
/// program makes for its agent are not judged, as on the curves.
const CURVE_POOLS: SwapCalls = {
    use dad_venue_pumpswap::decode::discriminator as d;
    use dad_venue_pumpswap::program::instruction as i;
    SwapCalls {
        exact_in: &[
            &i::BUY_EXACT_QUOTE_IN,
            &i::SELL,
            &i::BUY_EXACT_QUOTE_IN_V2,
            &i::SELL_V2,
        ],
        exact_out: &[&i::BUY, &i::BUY_V2],
        by_byte: &[],
        named: &[],
        stops: &[],
        unquoted: &[&d::MULTI_HOP_SWAP, &d::BOOST_BUY_AND_BURN],
        surcharged: &[],
        unquoted_routes: &[dad_venue_pumpfun::program::MAYHEM_PROGRAM],
        partner: None,
        shared: &[],
        waived: &[],
    }
};

/// **The constant-product pools of the last folder decoded**:
/// `swap_base_input` pins the input, `swap_base_output` the output.
const BASE_INPUT_OUTPUT: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_raydium_cpmm::program::instruction::SWAP_BASE_INPUT],
    exact_out: &[&dad_venue_raydium_cpmm::program::instruction::SWAP_BASE_OUTPUT],
    ..NONE
};

/// **A launch curve's `swap`, `buy` and `sell`**: each pins its input. The
/// program has no exact-out shape.
const MEMEFUN: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_memefun::program::instruction::SWAP,
        &dad_venue_memefun::program::instruction::BUY,
        &dad_venue_memefun::program::instruction::SELL,
    ],
    ..NONE
};

/// **A floor-price market's `buy` and `sell`**: their input is pinned. The
/// program has no exact-out shape.
const RISE: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_rise::program::instruction::BUY,
        &dad_venue_rise::program::instruction::SELL,
    ],
    ..NONE
};

/// **A pool's `buy_exact_in` and `sell_exact_in`**: their input is
/// pinned. The module builds no exact-out trade, and quotes the one that
/// names no partner: a partner's is charged at the partner's rates.
const SENDFUN_AMM: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_sendfun_amm::program::instruction::BUY_EXACT_IN,
        &dad_venue_sendfun_amm::program::instruction::SELL_EXACT_IN,
    ],
    partner: Some(Partner {
        at: dad_venue_sendfun_amm::program::PARTNER_AT,
        none: dad_venue_sendfun_amm::program::NO_PARTNER,
    }),
    ..NONE
};

/// **A launch curve's `buy_exact_in` and `sell_exact_in`**: their input
/// is pinned. The module builds no exact-out trade, and quotes the one
/// that names no partner: a partner's is charged at the partner's rates.
const SENDFUN_LAUNCHPAD: SwapCalls = SwapCalls {
    exact_in: &[
        &dad_venue_sendfun_launchpad::program::instruction::BUY_EXACT_IN,
        &dad_venue_sendfun_launchpad::program::instruction::SELL_EXACT_IN,
    ],
    partner: Some(Partner {
        at: dad_venue_sendfun_launchpad::program::PARTNER_AT,
        none: dad_venue_sendfun_launchpad::program::NO_PARTNER,
    }),
    ..NONE
};

/// **A launch curve's `swap`**, either way: its input is pinned. The
/// program has no exact-out shape.
const TRENDS: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_trends::program::instruction::SWAP],
    ..NONE
};

/// **A launch curve's `sell` and `buy`**: the first pins its input, the
/// second its output.
const VIRTUALS: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_virtuals::program::instruction::SELL],
    exact_out: &[&dad_venue_virtuals::program::instruction::BUY],
    ..NONE
};

/// **A DAO's `spot_swap`**: it pins its input. The program has no
/// exact-out shape; a swap on a proposal's own market is none of the
/// pool's.
const METADAO: SwapCalls = SwapCalls {
    exact_in: &[&dad_venue_metadao::program::instruction::SPOT_SWAP],
    ..NONE
};

#[cfg(test)]
mod tests {
    use super::public;

    /// **Every public module states its swaps**: at least one, none twice,
    /// each the start of an instruction's data. A module that states none
    /// has no trade the self-check sees.
    #[test]
    fn every_public_module_states_its_swaps() {
        for module in public() {
            let venue = module.venue();
            let swaps = venue.swaps();
            let name = venue.info().name;
            assert!(!swaps.is_empty(), "{name} states no swap");
            for (at, swap) in swaps.iter().enumerate() {
                assert!(!swap.is_empty(), "{name}: an empty swap");
                assert!(
                    !swaps[at + 1..].contains(swap),
                    "{name}: a swap stated twice"
                );
            }
        }
    }

    /// **The modules whose folders have a decoder are given it**, each
    /// reading its venue's program, and all of them can be in one build.
    #[test]
    fn every_decoder_of_a_public_module_is_given_and_reads_its_program() {
        let modules = public();
        let decoded: Vec<&str> = modules
            .iter()
            .filter_map(|m| {
                let d = m.decoded()?;
                assert!(
                    d.identity().programs.contains(&m.venue().info().program),
                    "{} reads another program",
                    d.identity().name
                );
                Some(m.venue().info().name)
            })
            .collect();
        assert_eq!(decoded.len(), 39, "{decoded:?}");
        assert!(dad_decode::Decoders::new(modules.iter().filter_map(|m| m.decoded())).is_ok());
    }
}
