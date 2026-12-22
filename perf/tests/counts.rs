//! **What each call allocates, reads and derives, exactly.**
//!
//! Time is a machine's and cannot be asserted where other work runs.
//! These four numbers are the code's: the same on every run and under
//! either profile, however fast or busy the machine is, for the toolchain
//! the repository pins and a 64-bit target (the standard library decides
//! how a list grows and how wide a pointer is). They are most of what a
//! call's time is made of: a derived address costs more than the
//! arithmetic of a quote, an allocation more than a read. A change that
//! adds one to a call fails here, and says where.
//!
//! All four are counted where they happen: the allocations and their
//! bytes by the allocator, the reads on the accounts a call is handed,
//! the derivations in `dad_token::pda`. None is a number somebody read
//! off the source.
//!
//! The table is every operation of [`dad_perf::ops`]. A number that
//! changes is changed here on purpose, with the reason in the commit: a
//! lower one is a gain to keep, a higher one a cost somebody decided to
//! pay.

#![forbid(unsafe_code)]

use std::path::Path;

use dad_perf::chain::Chain;
use dad_perf::ops::{self, Counts, Op, MODULE_OPS};
use dad_venue_raydium_clmm::accounts::TickArray;

/// The operation, its allocations, their bytes, the accounts it reads,
/// the addresses it derives.
static HELD: [(&str, u64, u64, u64, u64); 1453] = [
    ("pda.find", 0, 0, 0, 1),
    ("pda.create", 0, 0, 0, 1),
    ("account.read", 0, 0, 1, 0),
    ("registry.derive", 8, 2340, 0, 20),
    ("registry.successors", 2, 1300, 0, 20),
    ("add-decimals.open", 1, 256, 1, 1),
    ("add-decimals.reopen", 1, 256, 1, 0),
    ("add-decimals.reads", 1, 64, 0, 0),
    ("add-decimals.quote.buy", 0, 0, 2, 0),
    ("add-decimals.quote.buy.opened", 0, 0, 2, 0),
    ("add-decimals.leg.buy.warm", 3, 510, 0, 0),
    ("add-decimals.leg.buy", 3, 510, 0, 2),
    ("add-decimals.quote.sell", 0, 0, 1, 0),
    ("add-decimals.quote.sell.opened", 0, 0, 1, 0),
    ("add-decimals.leg.sell.warm", 3, 510, 0, 0),
    ("add-decimals.leg.sell", 3, 510, 0, 2),
    ("add-decimals.row", 0, 0, 0, 0),
    ("add-decimals.at_spot.buy", 0, 0, 2, 0),
    ("add-decimals.at_spot.sell", 0, 0, 1, 0),
    ("add-decimals.work_out", 0, 0, 2, 0),
    ("add-decimals.quote.buy.worked", 0, 0, 0, 0),
    ("add-decimals.at_spot.buy.worked", 0, 0, 0, 0),
    ("add-decimals.quote.sell.worked", 0, 0, 0, 0),
    ("add-decimals.at_spot.sell.worked", 0, 0, 0, 0),
    ("add-decimals.shape.buy", 21, 5717, 18, 0),
    ("add-decimals.build.buy", 17, 6095, 18, 0),
    ("add-decimals.build.new-wallet", 17, 6095, 18, 2),
    ("add-decimals.shape.sell", 21, 5717, 18, 0),
    ("add-decimals.build.sell", 17, 6095, 18, 0),
    ("aldrin.open", 1, 528, 1, 0),
    ("aldrin.reopen", 1, 528, 1, 0),
    ("aldrin.reads", 1, 96, 0, 0),
    ("aldrin.quote.buy", 0, 0, 3, 0),
    ("aldrin.quote.buy.opened", 0, 0, 3, 0),
    ("aldrin.leg.buy.warm", 3, 621, 0, 0),
    ("aldrin.leg.buy", 3, 621, 0, 2),
    ("aldrin.quote.sell", 0, 0, 3, 0),
    ("aldrin.quote.sell.opened", 0, 0, 3, 0),
    ("aldrin.leg.sell.warm", 3, 621, 0, 0),
    ("aldrin.leg.sell", 3, 621, 0, 2),
    ("aldrin.row", 0, 0, 0, 0),
    ("aldrin.at_spot.buy", 0, 0, 3, 0),
    ("aldrin.at_spot.sell", 0, 0, 3, 0),
    ("aldrin.work_out", 0, 0, 3, 0),
    ("aldrin.quote.buy.worked", 0, 0, 0, 0),
    ("aldrin.at_spot.buy.worked", 0, 0, 0, 0),
    ("aldrin.quote.sell.worked", 0, 0, 0, 0),
    ("aldrin.at_spot.sell.worked", 0, 0, 0, 0),
    ("aldrin.shape.buy", 24, 6283, 28, 0),
    ("aldrin.build.buy", 20, 6661, 28, 0),
    ("aldrin.build.new-wallet", 20, 6661, 28, 2),
    ("aldrin.shape.sell", 29, 7038, 28, 0),
    ("aldrin.build.sell", 24, 6776, 28, 0),
    ("archer.open", 1, 32424, 4, 1),
    ("archer.reopen", 1, 32424, 4, 1),
    ("archer.reads", 1, 160, 0, 0),
    ("archer.quote.buy", 0, 0, 5, 0),
    ("archer.quote.buy.opened", 0, 0, 5, 0),
    ("archer.leg.buy.warm", 4, 815, 3, 0),
    ("archer.leg.buy", 4, 815, 3, 2),
    ("archer.quote.sell", 0, 0, 5, 0),
    ("archer.quote.sell.opened", 0, 0, 5, 0),
    ("archer.leg.sell.warm", 4, 815, 3, 0),
    ("archer.leg.sell", 4, 815, 3, 2),
    ("archer.row", 0, 0, 0, 0),
    ("archer.at_spot.buy", 0, 0, 5, 0),
    ("archer.at_spot.sell", 0, 0, 5, 0),
    ("archer.work_out", 0, 0, 5, 0),
    ("archer.quote.buy.worked", 0, 0, 0, 0),
    ("archer.at_spot.buy.worked", 0, 0, 0, 0),
    ("archer.quote.sell.worked", 0, 0, 0, 0),
    ("archer.at_spot.sell.worked", 0, 0, 0, 0),
    ("archer.shape.buy", 21, 3683, 17, 0),
    ("archer.build.buy", 17, 4061, 17, 0),
    ("archer.build.new-wallet", 17, 4061, 17, 2),
    ("archer.shape.sell", 26, 4438, 17, 0),
    ("archer.build.sell", 21, 4176, 17, 0),
    ("bankineco.open", 1, 632, 3, 5),
    ("bankineco.reopen", 1, 632, 1, 0),
    ("bankineco.reads", 2, 160, 0, 0),
    ("bankineco.quote.buy", 0, 0, 2, 0),
    ("bankineco.quote.buy.opened", 0, 0, 2, 0),
    ("bankineco.leg.buy.warm", 3, 714, 0, 0),
    ("bankineco.leg.buy", 3, 714, 0, 2),
    ("bankineco.quote.sell", 0, 0, 2, 0),
    ("bankineco.quote.sell.opened", 0, 0, 2, 0),
    ("bankineco.leg.sell.warm", 3, 714, 0, 0),
    ("bankineco.leg.sell", 3, 714, 0, 2),
    ("bankineco.row", 0, 0, 0, 0),
    ("bankineco.at_spot.buy", 0, 0, 2, 0),
    ("bankineco.at_spot.sell", 0, 0, 2, 0),
    ("bankineco.work_out", 0, 0, 2, 0),
    ("bankineco.quote.buy.worked", 0, 0, 0, 0),
    ("bankineco.at_spot.buy.worked", 0, 0, 0, 0),
    ("bankineco.quote.sell.worked", 0, 0, 0, 0),
    ("bankineco.at_spot.sell.worked", 0, 0, 0, 0),
    ("bankineco.shape.buy", 21, 5945, 28, 0),
    ("bankineco.build.buy", 17, 6323, 28, 0),
    ("bankineco.build.new-wallet", 17, 6323, 28, 2),
    ("bankineco.shape.sell", 21, 5945, 28, 0),
    ("bankineco.build.sell", 17, 6323, 28, 0),
    ("bonkswap.open", 1, 528, 1, 0),
    ("bonkswap.reopen", 1, 528, 1, 0),
    ("bonkswap.reads", 0, 0, 0, 0),
    ("bonkswap.quote.buy", 0, 0, 0, 0),
    ("bonkswap.quote.buy.opened", 0, 0, 0, 0),
    ("bonkswap.leg.buy.warm", 3, 867, 0, 0),
    ("bonkswap.leg.buy", 3, 867, 0, 2),
    ("bonkswap.quote.sell", 0, 0, 0, 0),
    ("bonkswap.quote.sell.opened", 0, 0, 0, 0),
    ("bonkswap.leg.sell.warm", 3, 867, 0, 0),
    ("bonkswap.leg.sell", 3, 867, 0, 2),
    ("bonkswap.row", 0, 0, 0, 0),
    ("bonkswap.at_spot.buy", 0, 0, 0, 0),
    ("bonkswap.at_spot.sell", 0, 0, 0, 0),
    ("bonkswap.work_out", 0, 0, 0, 0),
    ("bonkswap.quote.buy.worked", 0, 0, 0, 0),
    ("bonkswap.at_spot.buy.worked", 0, 0, 0, 0),
    ("bonkswap.quote.sell.worked", 0, 0, 0, 0),
    ("bonkswap.at_spot.sell.worked", 0, 0, 0, 0),
    ("bonkswap.shape.buy", 29, 7309, 32, 0),
    ("bonkswap.build.buy", 24, 7047, 32, 0),
    ("bonkswap.build.new-wallet", 24, 7047, 32, 2),
    ("bonkswap.shape.sell", 24, 6554, 32, 0),
    ("bonkswap.build.sell", 20, 6932, 32, 0),
    ("byreal.open", 2, 4824, 3, 1),
    ("byreal.reopen", 8, 2760, 7, 0),
    ("byreal.reads", 3, 704, 3, 0),
    ("byreal.quote.buy", 0, 0, 2, 0),
    ("byreal.quote.buy.opened", 0, 0, 2, 1),
    ("byreal.leg.buy.warm", 5, 1321, 3, 0),
    ("byreal.leg.buy", 5, 1321, 3, 2),
    ("byreal.quote.sell", 0, 0, 3, 0),
    ("byreal.quote.sell.opened", 0, 0, 3, 2),
    ("byreal.leg.sell.warm", 5, 1321, 3, 0),
    ("byreal.leg.sell", 5, 1321, 3, 2),
    ("byreal.row", 0, 0, 0, 0),
    ("byreal.at_spot.buy", 0, 0, 2, 0),
    ("byreal.at_spot.sell", 0, 0, 3, 0),
    ("byreal.work_out", 5, 1856, 8, 0),
    ("byreal.quote.buy.worked", 0, 0, 0, 0),
    ("byreal.at_spot.buy.worked", 0, 0, 0, 0),
    ("byreal.quote.sell.worked", 0, 0, 0, 0),
    ("byreal.at_spot.sell.worked", 0, 0, 0, 0),
    ("byreal.shape.buy", 26, 7023, 36, 0),
    ("byreal.build.buy", 22, 7401, 36, 0),
    ("byreal.build.new-wallet", 22, 7401, 36, 2),
    ("byreal.shape.sell", 31, 7778, 36, 0),
    ("byreal.build.sell", 26, 7516, 36, 0),
    ("crema.open", 3, 920, 1, 1),
    ("crema.reopen", 1, 464, 1, 0),
    ("crema.reads", 1, 224, 1, 0),
    ("crema.quote.buy", 0, 0, 2, 0),
    ("crema.quote.buy.opened", 0, 0, 2, 1),
    ("crema.leg.buy.warm", 3, 876, 7, 0),
    ("crema.leg.buy", 3, 876, 7, 2),
    ("crema.quote.sell", 0, 0, 3, 0),
    ("crema.quote.sell.opened", 0, 0, 3, 2),
    ("crema.leg.sell.warm", 3, 876, 7, 0),
    ("crema.leg.sell", 3, 876, 7, 2),
    ("crema.row", 0, 0, 0, 0),
    ("crema.at_spot.buy", 0, 0, 2, 0),
    ("crema.at_spot.sell", 0, 0, 3, 0),
    ("crema.work_out", 10, 15872, 14, 0),
    ("crema.quote.buy.worked", 0, 0, 0, 0),
    ("crema.at_spot.buy.worked", 0, 0, 0, 0),
    ("crema.quote.sell.worked", 0, 0, 0, 0),
    ("crema.at_spot.sell.worked", 0, 0, 0, 0),
    ("crema.shape.buy", 24, 6583, 44, 0),
    ("crema.build.buy", 20, 6961, 44, 0),
    ("crema.build.new-wallet", 20, 6961, 44, 2),
    ("crema.shape.sell", 29, 7338, 44, 0),
    ("crema.build.sell", 25, 9124, 44, 0),
    ("deriverse.open", 1, 608, 6, 9),
    ("deriverse.reopen", 1, 608, 6, 9),
    ("deriverse.reads", 1, 96, 0, 0),
    ("deriverse.quote.buy", 0, 0, 4, 0),
    ("deriverse.quote.buy.opened", 0, 0, 4, 0),
    ("deriverse.leg.buy.warm", 3, 764, 0, 0),
    ("deriverse.leg.buy", 3, 764, 0, 2),
    ("deriverse.quote.sell", 0, 0, 4, 0),
    ("deriverse.quote.sell.opened", 0, 0, 4, 0),
    ("deriverse.leg.sell.warm", 3, 764, 0, 0),
    ("deriverse.leg.sell", 3, 764, 0, 2),
    ("deriverse.row", 0, 0, 0, 0),
    ("deriverse.at_spot.buy", 0, 0, 4, 0),
    ("deriverse.at_spot.sell", 0, 0, 4, 0),
    ("deriverse.work_out", 0, 0, 4, 0),
    ("deriverse.quote.buy.worked", 0, 0, 0, 0),
    ("deriverse.at_spot.buy.worked", 0, 0, 0, 0),
    ("deriverse.quote.sell.worked", 0, 0, 0, 0),
    ("deriverse.at_spot.sell.worked", 0, 0, 0, 0),
    ("deriverse.shape.buy", 24, 6449, 31, 0),
    ("deriverse.build.buy", 20, 6827, 31, 0),
    ("deriverse.build.new-wallet", 20, 6827, 31, 2),
    ("deriverse.shape.sell", 29, 7204, 31, 0),
    ("deriverse.build.sell", 24, 6942, 31, 0),
    ("dexlab.open", 1, 704, 3, 1),
    ("dexlab.reopen", 1, 704, 3, 0),
    ("dexlab.reads", 1, 128, 0, 0),
    ("dexlab.quote.buy", 0, 0, 2, 0),
    ("dexlab.quote.buy.opened", 0, 0, 2, 0),
    ("dexlab.leg.buy.warm", 3, 749, 0, 0),
    ("dexlab.leg.buy", 3, 749, 0, 2),
    ("dexlab.quote.sell", 0, 0, 2, 0),
    ("dexlab.quote.sell.opened", 0, 0, 2, 0),
    ("dexlab.leg.sell.warm", 3, 749, 0, 0),
    ("dexlab.leg.sell", 3, 749, 0, 2),
    ("dexlab.row", 0, 0, 0, 0),
    ("dexlab.at_spot.buy", 0, 0, 2, 0),
    ("dexlab.small_trade_bound.buy", 0, 0, 2, 0),
    ("dexlab.at_spot.sell", 0, 0, 2, 0),
    ("dexlab.small_trade_bound.sell", 0, 0, 2, 0),
    ("dexlab.work_out", 0, 0, 2, 0),
    ("dexlab.quote.buy.worked", 0, 0, 0, 0),
    ("dexlab.at_spot.buy.worked", 0, 0, 0, 0),
    ("dexlab.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("dexlab.quote.sell.worked", 0, 0, 0, 0),
    ("dexlab.at_spot.sell.worked", 0, 0, 0, 0),
    ("dexlab.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("dexlab.shape.buy", 24, 6419, 31, 0),
    ("dexlab.build.buy", 20, 6797, 31, 0),
    ("dexlab.build.new-wallet", 20, 6797, 31, 2),
    ("dexlab.shape.sell", 29, 7174, 31, 0),
    ("dexlab.build.sell", 24, 6912, 31, 0),
    ("dlmm-pro.open", 4, 1792, 1, 0),
    ("dlmm-pro.reopen", 1, 1040, 1, 0),
    ("dlmm-pro.reads", 1, 416, 0, 0),
    ("dlmm-pro.quote.buy", 0, 0, 2, 0),
    ("dlmm-pro.quote.buy.opened", 0, 0, 2, 1),
    ("dlmm-pro.leg.buy.warm", 4, 1456, 10, 0),
    ("dlmm-pro.leg.buy", 4, 1456, 10, 2),
    ("dlmm-pro.quote.sell", 0, 0, 2, 0),
    ("dlmm-pro.quote.sell.opened", 0, 0, 2, 1),
    ("dlmm-pro.leg.sell.warm", 4, 1354, 7, 0),
    ("dlmm-pro.leg.sell", 4, 1354, 7, 2),
    ("dlmm-pro.row", 0, 0, 0, 0),
    ("dlmm-pro.at_spot.buy", 0, 0, 2, 0),
    ("dlmm-pro.at_spot.sell", 0, 0, 2, 0),
    ("dlmm-pro.work_out", 15, 24256, 14, 0),
    ("dlmm-pro.quote.buy.worked", 0, 0, 0, 0),
    ("dlmm-pro.at_spot.buy.worked", 0, 0, 0, 0),
    ("dlmm-pro.quote.sell.worked", 0, 0, 0, 0),
    ("dlmm-pro.at_spot.sell.worked", 0, 0, 0, 0),
    ("dlmm-pro.shape.buy", 25, 7185, 60, 0),
    ("dlmm-pro.build.buy", 22, 9611, 60, 0),
    ("dlmm-pro.build.new-wallet", 22, 9611, 60, 2),
    ("dlmm-pro.shape.sell", 30, 7826, 51, 0),
    ("dlmm-pro.build.sell", 26, 9612, 51, 0),
    ("fluxbeam.open", 1, 704, 3, 1),
    ("fluxbeam.reopen", 1, 704, 3, 0),
    ("fluxbeam.reads", 1, 128, 0, 0),
    ("fluxbeam.quote.buy", 0, 0, 3, 0),
    ("fluxbeam.quote.buy.opened", 0, 0, 3, 0),
    ("fluxbeam.leg.buy.warm", 3, 749, 0, 0),
    ("fluxbeam.leg.buy", 3, 749, 0, 2),
    ("fluxbeam.quote.sell", 0, 0, 3, 0),
    ("fluxbeam.quote.sell.opened", 0, 0, 3, 0),
    ("fluxbeam.leg.sell.warm", 3, 749, 0, 0),
    ("fluxbeam.leg.sell", 3, 749, 0, 2),
    ("fluxbeam.row", 0, 0, 0, 0),
    ("fluxbeam.at_spot.buy", 0, 0, 3, 0),
    ("fluxbeam.small_trade_bound.buy", 0, 0, 3, 0),
    ("fluxbeam.at_spot.sell", 0, 0, 3, 0),
    ("fluxbeam.small_trade_bound.sell", 0, 0, 3, 0),
    ("fluxbeam.work_out", 0, 0, 3, 0),
    ("fluxbeam.quote.buy.worked", 0, 0, 0, 0),
    ("fluxbeam.at_spot.buy.worked", 0, 0, 0, 0),
    ("fluxbeam.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("fluxbeam.quote.sell.worked", 0, 0, 0, 0),
    ("fluxbeam.at_spot.sell.worked", 0, 0, 0, 0),
    ("fluxbeam.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("fluxbeam.shape.buy", 29, 7174, 33, 0),
    ("fluxbeam.build.buy", 24, 6912, 33, 0),
    ("fluxbeam.build.new-wallet", 24, 6912, 33, 2),
    ("fluxbeam.shape.sell", 24, 6419, 33, 0),
    ("fluxbeam.build.sell", 20, 6797, 33, 0),
    ("gavel.open", 1, 520, 1, 0),
    ("gavel.reopen", 1, 520, 1, 0),
    ("gavel.reads", 0, 0, 0, 0),
    ("gavel.quote.buy", 0, 0, 0, 0),
    ("gavel.quote.buy.opened", 0, 0, 0, 0),
    ("gavel.leg.buy.warm", 3, 581, 0, 0),
    ("gavel.leg.buy", 3, 581, 0, 2),
    ("gavel.quote.sell", 0, 0, 0, 0),
    ("gavel.quote.sell.opened", 0, 0, 0, 0),
    ("gavel.leg.sell.warm", 3, 581, 0, 0),
    ("gavel.leg.sell", 3, 581, 0, 2),
    ("gavel.row", 0, 0, 0, 0),
    ("gavel.at_spot.buy", 0, 0, 0, 0),
    ("gavel.small_trade_bound.buy", 0, 0, 0, 0),
    ("gavel.at_spot.sell", 0, 0, 0, 0),
    ("gavel.small_trade_bound.sell", 0, 0, 0, 0),
    ("gavel.work_out", 0, 0, 0, 0),
    ("gavel.quote.buy.worked", 0, 0, 0, 0),
    ("gavel.at_spot.buy.worked", 0, 0, 0, 0),
    ("gavel.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("gavel.quote.sell.worked", 0, 0, 0, 0),
    ("gavel.at_spot.sell.worked", 0, 0, 0, 0),
    ("gavel.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("gavel.shape.buy", 29, 6_988, 22, 0),
    ("gavel.build.buy", 24, 6_726, 22, 0),
    ("gavel.build.new-wallet", 24, 6_726, 22, 2),
    ("gavel.shape.sell", 24, 6_233, 22, 0),
    ("gavel.build.sell", 20, 6_611, 22, 0),
    ("guacswap.open", 1, 528, 1, 0),
    ("guacswap.reopen", 1, 528, 1, 0),
    ("guacswap.reads", 0, 0, 0, 0),
    ("guacswap.quote.buy", 0, 0, 0, 0),
    ("guacswap.quote.buy.opened", 0, 0, 0, 0),
    ("guacswap.leg.buy.warm", 3, 867, 0, 0),
    ("guacswap.leg.buy", 3, 867, 0, 2),
    ("guacswap.quote.sell", 0, 0, 0, 0),
    ("guacswap.quote.sell.opened", 0, 0, 0, 0),
    ("guacswap.leg.sell.warm", 3, 867, 0, 0),
    ("guacswap.leg.sell", 3, 867, 0, 2),
    ("guacswap.row", 0, 0, 0, 0),
    ("guacswap.at_spot.buy", 0, 0, 0, 0),
    ("guacswap.at_spot.sell", 0, 0, 0, 0),
    ("guacswap.work_out", 0, 0, 0, 0),
    ("guacswap.quote.buy.worked", 0, 0, 0, 0),
    ("guacswap.at_spot.buy.worked", 0, 0, 0, 0),
    ("guacswap.quote.sell.worked", 0, 0, 0, 0),
    ("guacswap.at_spot.sell.worked", 0, 0, 0, 0),
    ("guacswap.shape.buy", 24, 6554, 32, 0),
    ("guacswap.build.buy", 20, 6932, 32, 0),
    ("guacswap.build.new-wallet", 20, 6932, 32, 2),
    ("guacswap.shape.sell", 29, 7309, 32, 0),
    ("guacswap.build.sell", 24, 7047, 32, 0),
    ("heaven.open", 1, 840, 1, 0),
    ("heaven.reopen", 1, 840, 1, 0),
    ("heaven.reads", 1, 128, 0, 0),
    ("heaven.quote.buy", 0, 0, 4, 0),
    ("heaven.quote.buy.opened", 0, 0, 4, 0),
    ("heaven.leg.buy.warm", 3, 828, 2, 0),
    ("heaven.leg.buy", 3, 828, 2, 2),
    ("heaven.quote.sell", 0, 0, 4, 0),
    ("heaven.quote.sell.opened", 0, 0, 4, 0),
    ("heaven.leg.sell.warm", 3, 828, 2, 0),
    ("heaven.leg.sell", 3, 828, 2, 2),
    ("heaven.row", 0, 0, 0, 0),
    ("heaven.at_spot.buy", 0, 0, 4, 0),
    ("heaven.at_spot.sell", 0, 0, 4, 0),
    ("heaven.small_trade_bound.buy", 0, 0, 4, 0),
    ("heaven.small_trade_bound.sell", 0, 0, 4, 0),
    ("heaven.work_out", 1, 256, 8, 0),
    ("heaven.quote.buy.worked", 0, 0, 0, 0),
    ("heaven.at_spot.buy.worked", 0, 0, 0, 0),
    ("heaven.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("heaven.quote.sell.worked", 0, 0, 0, 0),
    ("heaven.at_spot.sell.worked", 0, 0, 0, 0),
    ("heaven.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("heaven.shape.buy", 29, 7272, 33, 0),
    ("heaven.build.buy", 24, 7010, 33, 0),
    ("heaven.build.new-wallet", 24, 7010, 33, 2),
    ("heaven.shape.sell", 24, 6517, 33, 0),
    ("heaven.build.sell", 20, 6895, 33, 0),
    ("helium.open", 1, 400, 5, 1),
    ("helium.reopen", 1, 400, 1, 0),
    ("helium.reads", 1, 96, 0, 0),
    ("helium.quote.sell", 0, 0, 3, 0),
    ("helium.quote.sell.opened", 0, 0, 3, 0),
    ("helium.leg.sell.warm", 3, 620, 0, 0),
    ("helium.leg.sell", 3, 620, 0, 2),
    ("helium.row", 0, 0, 0, 0),
    ("helium.at_spot.sell", 0, 0, 3, 0),
    ("helium.work_out", 0, 0, 3, 0),
    ("helium.quote.sell.worked", 0, 0, 0, 0),
    ("helium.at_spot.sell.worked", 0, 0, 0, 0),
    ("helium.shape.sell", 21, 5847, 22, 0),
    ("helium.build.sell", 17, 6225, 22, 0),
    ("helium.build.new-wallet", 17, 6225, 22, 2),
    ("huma.open", 1, 2864, 6, 3),
    ("huma.reopen", 1, 2864, 2, 0),
    ("huma.reads", 4, 1024, 0, 0),
    ("huma.quote.buy", 0, 0, 7, 0),
    ("huma.quote.buy.opened", 0, 0, 7, 0),
    ("huma.leg.buy.warm", 6, 818, 0, 0),
    ("huma.leg.buy", 6, 818, 0, 2),
    ("huma.quote.sell", 0, 0, 7, 0),
    ("huma.quote.sell.opened", 0, 0, 7, 0),
    ("huma.leg.sell.warm", 14, 2936, 4, 1),
    ("huma.leg.sell", 14, 2936, 4, 4),
    ("huma.row", 0, 0, 0, 0),
    ("huma.at_spot.buy", 0, 0, 7, 0),
    ("huma.at_spot.sell", 0, 0, 7, 0),
    ("huma.work_out", 0, 0, 11, 0),
    ("huma.quote.buy.worked", 0, 0, 0, 0),
    ("huma.at_spot.buy.worked", 0, 0, 0, 0),
    ("huma.quote.sell.worked", 0, 0, 0, 0),
    ("huma.at_spot.sell.worked", 0, 0, 0, 0),
    ("huma.shape.buy", 24, 6067, 28, 0),
    ("huma.build.buy", 20, 6445, 28, 0),
    ("huma.build.new-wallet", 20, 6445, 28, 2),
    ("huma.shape.sell", 37, 9508, 65, 1),
    ("huma.build.sell", 31, 11089, 64, 1),
    ("jup-earn.open", 1, 992, 3, 1),
    ("jup-earn.reopen", 1, 992, 1, 0),
    ("jup-earn.reads", 1, 128, 0, 0),
    ("jup-earn.quote.buy", 0, 0, 4, 0),
    ("jup-earn.quote.buy.opened", 0, 0, 4, 0),
    ("jup-earn.leg.buy.warm", 3, 892, 1, 0),
    ("jup-earn.leg.buy", 3, 892, 1, 2),
    ("jup-earn.quote.sell", 0, 0, 4, 0),
    ("jup-earn.quote.sell.opened", 0, 0, 4, 0),
    ("jup-earn.leg.sell.warm", 3, 892, 1, 0),
    ("jup-earn.leg.sell", 3, 892, 1, 2),
    ("jup-earn.row", 0, 0, 0, 0),
    ("jup-earn.at_spot.buy", 0, 0, 4, 0),
    ("jup-earn.at_spot.sell", 0, 0, 4, 0),
    ("jup-earn.work_out", 0, 0, 4, 0),
    ("jup-earn.quote.buy.worked", 0, 0, 0, 0),
    ("jup-earn.at_spot.buy.worked", 0, 0, 0, 0),
    ("jup-earn.quote.sell.worked", 0, 0, 0, 0),
    ("jup-earn.at_spot.sell.worked", 0, 0, 0, 0),
    ("jup-earn.shape.buy", 21, 6158, 35, 0),
    ("jup-earn.build.buy", 17, 6536, 35, 0),
    ("jup-earn.build.new-wallet", 17, 6536, 35, 2),
    ("jup-earn.shape.sell", 21, 6162, 36, 0),
    ("jup-earn.build.sell", 17, 6540, 36, 0),
    ("juplend.open", 2, 1968, 3, 8),
    ("juplend.reopen", 1, 1696, 3, 0),
    ("juplend.reads", 1, 256, 0, 0),
    ("juplend.quote.buy", 0, 0, 6, 0),
    ("juplend.quote.buy.opened", 0, 0, 6, 0),
    ("juplend.leg.buy.warm", 3, 1131, 6, 0),
    ("juplend.leg.buy", 3, 1131, 6, 2),
    ("juplend.quote.sell", 0, 0, 6, 0),
    ("juplend.quote.sell.opened", 0, 0, 6, 0),
    ("juplend.leg.sell.warm", 3, 1131, 6, 0),
    ("juplend.leg.sell", 3, 1131, 6, 2),
    ("juplend.row", 0, 0, 0, 0),
    ("juplend.at_spot.buy", 0, 0, 6, 0),
    ("juplend.at_spot.sell", 0, 0, 6, 0),
    ("juplend.work_out", 0, 0, 6, 0),
    ("juplend.quote.buy.worked", 0, 0, 0, 0),
    ("juplend.at_spot.buy.worked", 0, 0, 0, 0),
    ("juplend.quote.sell.worked", 0, 0, 0, 0),
    ("juplend.at_spot.sell.worked", 0, 0, 0, 0),
    ("juplend.shape.buy", 21, 6430, 52, 0),
    ("juplend.build.buy", 18, 8856, 52, 0),
    ("juplend.build.new-wallet", 18, 8856, 52, 2),
    ("juplend.shape.sell", 21, 6430, 52, 0),
    ("juplend.build.sell", 18, 8856, 52, 0),
    ("manifest.open", 1, 280, 3, 0),
    ("manifest.reopen", 1, 280, 3, 0),
    ("manifest.reads", 0, 0, 0, 0),
    ("manifest.quote.buy", 0, 0, 1, 0),
    ("manifest.quote.buy.opened", 0, 0, 1, 0),
    ("manifest.leg.buy.warm", 3, 547, 0, 0),
    ("manifest.leg.buy", 3, 547, 1, 2),
    ("manifest.quote.sell", 0, 0, 1, 0),
    ("manifest.quote.sell.opened", 0, 0, 1, 0),
    ("manifest.leg.sell.warm", 3, 547, 0, 0),
    ("manifest.leg.sell", 3, 547, 1, 2),
    ("manifest.row", 0, 0, 0, 0),
    ("manifest.at_spot.buy", 0, 0, 1, 0),
    ("manifest.at_spot.sell", 0, 0, 1, 0),
    ("manifest.work_out", 0, 0, 1, 0),
    ("manifest.quote.buy.worked", 0, 0, 0, 0),
    ("manifest.at_spot.buy.worked", 0, 0, 0, 0),
    ("manifest.quote.sell.worked", 0, 0, 0, 0),
    ("manifest.at_spot.sell.worked", 0, 0, 0, 0),
    ("manifest.shape.buy", 24, 6195, 21, 0),
    ("manifest.build.buy", 20, 6573, 21, 0),
    ("manifest.build.new-wallet", 20, 6573, 21, 2),
    ("manifest.shape.sell", 29, 6950, 21, 0),
    ("manifest.build.sell", 24, 6688, 21, 0),
    ("meteora-damm-v1.open", 1, 928, 3, 0),
    ("meteora-damm-v1.reopen", 1, 928, 3, 0),
    ("meteora-damm-v1.reads", 1, 288, 0, 0),
    ("meteora-damm-v1.quote.buy", 0, 0, 7, 0),
    ("meteora-damm-v1.quote.buy.opened", 0, 0, 7, 0),
    ("meteora-damm-v1.leg.buy.warm", 3, 790, 0, 0),
    ("meteora-damm-v1.leg.buy", 3, 790, 0, 2),
    ("meteora-damm-v1.quote.sell", 0, 0, 7, 0),
    ("meteora-damm-v1.quote.sell.opened", 0, 0, 7, 0),
    ("meteora-damm-v1.leg.sell.warm", 3, 790, 0, 0),
    ("meteora-damm-v1.leg.sell", 3, 790, 0, 2),
    ("meteora-damm-v1.row", 0, 0, 0, 0),
    ("meteora-damm-v1.at_spot.buy", 0, 0, 7, 0),
    ("meteora-damm-v1.at_spot.sell", 0, 0, 7, 0),
    ("meteora-damm-v1.small_trade_bound.buy", 0, 0, 7, 0),
    ("meteora-damm-v1.small_trade_bound.sell", 0, 0, 7, 0),
    ("meteora-damm-v1.work_out", 1, 464, 8, 0),
    ("meteora-damm-v1.quote.buy.worked", 0, 0, 0, 0),
    ("meteora-damm-v1.at_spot.buy.worked", 0, 0, 0, 0),
    ("meteora-damm-v1.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("meteora-damm-v1.quote.sell.worked", 0, 0, 0, 0),
    ("meteora-damm-v1.at_spot.sell.worked", 0, 0, 0, 0),
    ("meteora-damm-v1.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("meteora-damm-v1.quote.stable.buy.worked", 0, 0, 0, 0),
    ("meteora-damm-v1.quote.stable.buy", 0, 0, 7, 0),
    ("meteora-damm-v1.at_spot.stable.buy", 0, 0, 7, 0),
    ("meteora-damm-v1.quote.stable.sell.worked", 0, 0, 0, 0),
    ("meteora-damm-v1.quote.stable.sell", 0, 0, 7, 0),
    ("meteora-damm-v1.at_spot.stable.sell", 0, 0, 7, 0),
    ("meteora-damm-v1.shape.buy", 29, 7215, 34, 0),
    ("meteora-damm-v1.build.buy", 24, 6953, 34, 0),
    ("meteora-damm-v1.build.new-wallet", 24, 6953, 34, 2),
    ("meteora-damm-v1.shape.sell", 24, 6460, 34, 0),
    ("meteora-damm-v1.build.sell", 20, 6838, 34, 0),
    ("meteora-damm-v2.open", 1, 752, 3, 0),
    ("meteora-damm-v2.reopen", 1, 752, 3, 0),
    ("meteora-damm-v2.reads", 1, 64, 0, 0),
    ("meteora-damm-v2.quote.buy", 0, 0, 0, 0),
    ("meteora-damm-v2.quote.buy.opened", 0, 0, 0, 0),
    ("meteora-damm-v2.leg.buy.warm", 3, 757, 0, 0),
    ("meteora-damm-v2.leg.buy", 3, 757, 0, 2),
    ("meteora-damm-v2.quote.sell", 0, 0, 0, 0),
    ("meteora-damm-v2.quote.sell.opened", 0, 0, 0, 0),
    ("meteora-damm-v2.leg.sell.warm", 3, 757, 0, 0),
    ("meteora-damm-v2.leg.sell", 3, 757, 0, 2),
    ("meteora-damm-v2.row", 0, 0, 0, 0),
    ("meteora-damm-v2.at_spot.buy", 0, 0, 0, 0),
    ("meteora-damm-v2.at_spot.sell", 0, 0, 0, 0),
    ("meteora-damm-v2.work_out", 0, 0, 0, 0),
    ("meteora-damm-v2.quote.buy.worked", 0, 0, 0, 0),
    ("meteora-damm-v2.at_spot.buy.worked", 0, 0, 0, 0),
    ("meteora-damm-v2.quote.sell.worked", 0, 0, 0, 0),
    ("meteora-damm-v2.at_spot.sell.worked", 0, 0, 0, 0),
    ("meteora-damm-v2.successors", 1, 910, 0, 14),
    ("meteora-damm-v2.quote.constant_product.buy", 0, 0, 0, 0),
    ("meteora-damm-v2.quote.constant_product.sell", 0, 0, 0, 0),
    (
        "meteora-damm-v2.quote.constant_product_dynamic.buy",
        0,
        0,
        0,
        0,
    ),
    (
        "meteora-damm-v2.quote.constant_product_dynamic.sell",
        0,
        0,
        0,
        0,
    ),
    ("meteora-damm-v2.quote.product", 0, 0, 0, 0),
    ("meteora-damm-v2.at_spot.product", 0, 0, 0, 0),
    ("meteora-damm-v2.quote.withheld", 0, 0, 1, 0),
    ("meteora-damm-v2.at_spot.withheld", 0, 0, 1, 0),
    ("meteora-damm-v2.shape.buy", 21, 6012, 28, 0),
    ("meteora-damm-v2.build.buy", 17, 6390, 28, 0),
    ("meteora-damm-v2.build.new-wallet", 17, 6390, 28, 2),
    ("meteora-damm-v2.shape.sell", 21, 6012, 28, 0),
    ("meteora-damm-v2.build.sell", 17, 6390, 28, 0),
    ("meteora-dbc.open", 1, 1456, 4, 0),
    ("meteora-dbc.reopen", 1, 1456, 4, 0),
    ("meteora-dbc.reads", 1, 128, 0, 0),
    ("meteora-dbc.quote.buy", 0, 0, 0, 0),
    ("meteora-dbc.quote.buy.opened", 0, 0, 0, 0),
    ("meteora-dbc.leg.buy.warm", 3, 825, 0, 0),
    ("meteora-dbc.leg.buy", 3, 825, 0, 2),
    ("meteora-dbc.quote.sell", 0, 0, 0, 0),
    ("meteora-dbc.quote.sell.opened", 0, 0, 0, 0),
    ("meteora-dbc.leg.sell.warm", 3, 825, 0, 0),
    ("meteora-dbc.leg.sell", 3, 825, 0, 2),
    ("meteora-dbc.row", 0, 0, 0, 0),
    ("meteora-dbc.at_spot.buy", 0, 0, 0, 0),
    ("meteora-dbc.at_spot.sell", 0, 0, 0, 0),
    ("meteora-dbc.work_out", 0, 0, 1, 0),
    ("meteora-dbc.quote.buy.worked", 0, 0, 0, 0),
    ("meteora-dbc.at_spot.buy.worked", 0, 0, 0, 0),
    ("meteora-dbc.quote.sell.worked", 0, 0, 0, 0),
    ("meteora-dbc.at_spot.sell.worked", 0, 0, 0, 0),
    ("meteora-dbc.shape.buy", 29, 7262, 30, 0),
    ("meteora-dbc.build.buy", 24, 7000, 30, 0),
    ("meteora-dbc.build.new-wallet", 24, 7000, 30, 2),
    ("meteora-dbc.shape.sell", 24, 6507, 30, 0),
    ("meteora-dbc.build.sell", 20, 6885, 30, 0),
    ("meteora-dlmm.open", 2, 1864, 1, 1),
    ("meteora-dlmm.reopen", 1, 1072, 1, 0),
    ("meteora-dlmm.reads", 1, 384, 0, 0),
    ("meteora-dlmm.quote.buy", 0, 0, 1, 0),
    ("meteora-dlmm.quote.buy.opened", 0, 0, 1, 1),
    ("meteora-dlmm.leg.buy.warm", 3, 1134, 10, 0),
    ("meteora-dlmm.leg.buy", 3, 1134, 10, 2),
    ("meteora-dlmm.quote.sell", 0, 0, 1, 0),
    ("meteora-dlmm.quote.sell.opened", 0, 0, 1, 1),
    ("meteora-dlmm.leg.sell.warm", 3, 1134, 10, 0),
    ("meteora-dlmm.leg.sell", 3, 1134, 10, 2),
    ("meteora-dlmm.row", 0, 0, 0, 0),
    ("meteora-dlmm.at_spot.buy", 0, 0, 1, 0),
    ("meteora-dlmm.at_spot.sell", 0, 0, 1, 0),
    ("meteora-dlmm.work_out", 4, 8432, 16, 0),
    ("meteora-dlmm.quote.buy.worked", 0, 0, 0, 0),
    ("meteora-dlmm.at_spot.buy.worked", 0, 0, 0, 0),
    ("meteora-dlmm.quote.sell.worked", 0, 0, 0, 0),
    ("meteora-dlmm.at_spot.sell.worked", 0, 0, 0, 0),
    ("meteora-dlmm.shape.buy", 24, 6851, 58, 0),
    ("meteora-dlmm.build.buy", 21, 9277, 58, 0),
    ("meteora-dlmm.build.new-wallet", 21, 9277, 58, 2),
    ("meteora-dlmm.shape.sell", 29, 7606, 58, 0),
    ("meteora-dlmm.build.sell", 25, 9392, 58, 0),
    ("moonit.open", 1, 496, 2, 0),
    ("moonit.reopen", 1, 496, 2, 0),
    ("moonit.reads", 1, 32, 0, 0),
    ("moonit.quote.buy", 0, 0, 1, 0),
    ("moonit.quote.buy.opened", 0, 0, 1, 0),
    ("moonit.leg.buy.warm", 3, 535, 1, 0),
    ("moonit.leg.buy", 3, 535, 1, 2),
    ("moonit.quote.sell", 0, 0, 1, 0),
    ("moonit.quote.sell.opened", 0, 0, 1, 0),
    ("moonit.leg.sell.warm", 3, 535, 1, 0),
    ("moonit.leg.sell", 3, 535, 1, 2),
    ("moonit.row", 0, 0, 0, 0),
    ("moonit.at_spot.buy", 0, 0, 1, 0),
    ("moonit.at_spot.sell", 0, 0, 1, 0),
    ("moonit.small_trade_bound.buy", 0, 0, 1, 0),
    ("moonit.small_trade_bound.sell", 0, 0, 1, 0),
    ("moonit.work_out", 0, 0, 1, 0),
    ("moonit.quote.buy.worked", 0, 0, 0, 0),
    ("moonit.at_spot.buy.worked", 0, 0, 0, 0),
    ("moonit.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("moonit.quote.sell.worked", 0, 0, 0, 0),
    ("moonit.at_spot.sell.worked", 0, 0, 0, 0),
    ("moonit.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("moonit.shape.buy", 19, 5569, 23, 0),
    ("moonit.build.buy", 17, 6152, 23, 0),
    ("moonit.build.new-wallet", 17, 6152, 23, 1),
    ("moonit.shape.sell", 19, 5569, 23, 0),
    ("moonit.build.sell", 17, 6152, 23, 0),
    ("omnipair.open", 1, 376, 1, 2),
    ("omnipair.reopen", 1, 376, 1, 0),
    ("omnipair.reads", 1, 64, 0, 0),
    ("omnipair.quote.buy", 0, 0, 2, 0),
    ("omnipair.quote.buy.opened", 0, 0, 2, 0),
    ("omnipair.leg.buy.warm", 3, 756, 0, 0),
    ("omnipair.leg.buy", 3, 756, 0, 2),
    ("omnipair.quote.sell", 0, 0, 2, 0),
    ("omnipair.quote.sell.opened", 0, 0, 2, 0),
    ("omnipair.leg.sell.warm", 3, 756, 0, 0),
    ("omnipair.leg.sell", 3, 756, 0, 2),
    ("omnipair.row", 0, 0, 0, 0),
    ("omnipair.at_spot.buy", 0, 0, 2, 0),
    ("omnipair.at_spot.sell", 0, 0, 2, 0),
    ("omnipair.work_out", 0, 0, 2, 0),
    ("omnipair.quote.buy.worked", 0, 0, 0, 0),
    ("omnipair.at_spot.buy.worked", 0, 0, 0, 0),
    ("omnipair.quote.sell.worked", 0, 0, 0, 0),
    ("omnipair.at_spot.sell.worked", 0, 0, 0, 0),
    ("omnipair.shape.buy", 21, 6010, 29, 0),
    ("omnipair.build.buy", 17, 6388, 29, 0),
    ("omnipair.build.new-wallet", 17, 6388, 29, 2),
    ("omnipair.shape.sell", 21, 6010, 29, 0),
    ("omnipair.build.sell", 17, 6388, 29, 0),
    ("openbook-v2.open", 1, 584, 1, 0),
    ("openbook-v2.reopen", 1, 584, 1, 0),
    ("openbook-v2.reads", 1, 64, 0, 0),
    ("openbook-v2.quote.buy", 0, 0, 2, 0),
    ("openbook-v2.quote.buy.opened", 0, 0, 2, 0),
    ("openbook-v2.leg.buy.warm", 3, 835, 2, 0),
    ("openbook-v2.leg.buy", 3, 835, 2, 2),
    ("openbook-v2.quote.sell", 0, 0, 2, 0),
    ("openbook-v2.quote.sell.opened", 0, 0, 2, 0),
    ("openbook-v2.leg.sell.warm", 3, 835, 2, 0),
    ("openbook-v2.leg.sell", 3, 835, 2, 2),
    ("openbook-v2.row", 0, 0, 0, 0),
    ("openbook-v2.at_spot.buy", 0, 0, 2, 0),
    ("openbook-v2.at_spot.sell", 0, 0, 2, 0),
    ("openbook-v2.work_out", 0, 0, 3, 0),
    ("openbook-v2.quote.buy.worked", 0, 0, 0, 0),
    ("openbook-v2.at_spot.buy.worked", 0, 0, 0, 0),
    ("openbook-v2.quote.sell.worked", 0, 0, 0, 0),
    ("openbook-v2.at_spot.sell.worked", 0, 0, 0, 0),
    ("openbook-v2.shape.buy", 21, 6105, 34, 0),
    ("openbook-v2.build.buy", 17, 6483, 34, 0),
    ("openbook-v2.build.new-wallet", 17, 6483, 34, 2),
    ("openbook-v2.shape.sell", 21, 6105, 34, 0),
    ("openbook-v2.build.sell", 17, 6483, 34, 0),
    ("orca-v1.open", 1, 768, 1, 1),
    ("orca-v1.reopen", 1, 768, 1, 0),
    ("orca-v1.reads", 1, 96, 0, 0),
    ("orca-v1.quote.buy", 0, 0, 3, 0),
    ("orca-v1.quote.buy.opened", 0, 0, 3, 0),
    ("orca-v1.leg.buy.warm", 3, 613, 3, 0),
    ("orca-v1.leg.buy", 3, 613, 3, 2),
    ("orca-v1.quote.sell", 0, 0, 3, 0),
    ("orca-v1.quote.sell.opened", 0, 0, 3, 0),
    ("orca-v1.leg.sell.warm", 3, 613, 3, 0),
    ("orca-v1.leg.sell", 3, 613, 3, 2),
    ("orca-v1.row", 0, 0, 0, 0),
    ("orca-v1.at_spot.buy", 0, 0, 3, 0),
    ("orca-v1.small_trade_bound.buy", 0, 0, 3, 0),
    ("orca-v1.at_spot.sell", 0, 0, 3, 0),
    ("orca-v1.small_trade_bound.sell", 0, 0, 3, 0),
    ("orca-v1.work_out", 0, 0, 3, 0),
    ("orca-v1.quote.buy.worked", 0, 0, 0, 0),
    ("orca-v1.at_spot.buy.worked", 0, 0, 0, 0),
    ("orca-v1.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("orca-v1.quote.sell.worked", 0, 0, 0, 0),
    ("orca-v1.at_spot.sell.worked", 0, 0, 0, 0),
    ("orca-v1.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("orca-v1.shape.buy", 24, 6267, 31, 0),
    ("orca-v1.build.buy", 20, 6645, 31, 0),
    ("orca-v1.build.new-wallet", 20, 6645, 31, 2),
    ("orca-v1.shape.sell", 29, 7022, 31, 0),
    ("orca-v1.build.sell", 24, 6760, 31, 0),
    ("orca-v2.open", 1, 768, 1, 1),
    ("orca-v2.reopen", 1, 768, 1, 0),
    ("orca-v2.reads", 1, 96, 0, 0),
    ("orca-v2.quote.buy", 0, 0, 3, 0),
    ("orca-v2.quote.buy.opened", 0, 0, 3, 0),
    ("orca-v2.leg.buy.warm", 3, 613, 3, 0),
    ("orca-v2.leg.buy", 3, 613, 3, 2),
    ("orca-v2.quote.sell", 0, 0, 3, 0),
    ("orca-v2.quote.sell.opened", 0, 0, 3, 0),
    ("orca-v2.leg.sell.warm", 3, 613, 3, 0),
    ("orca-v2.leg.sell", 3, 613, 3, 2),
    ("orca-v2.row", 0, 0, 0, 0),
    ("orca-v2.at_spot.buy", 0, 0, 3, 0),
    ("orca-v2.small_trade_bound.buy", 0, 0, 3, 0),
    ("orca-v2.at_spot.sell", 0, 0, 3, 0),
    ("orca-v2.small_trade_bound.sell", 0, 0, 3, 0),
    ("orca-v2.work_out", 0, 0, 3, 0),
    ("orca-v2.quote.buy.worked", 0, 0, 0, 0),
    ("orca-v2.at_spot.buy.worked", 0, 0, 0, 0),
    ("orca-v2.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("orca-v2.quote.sell.worked", 0, 0, 0, 0),
    ("orca-v2.at_spot.sell.worked", 0, 0, 0, 0),
    ("orca-v2.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("orca-v2.shape.buy", 24, 6267, 31, 0),
    ("orca-v2.build.buy", 20, 6645, 31, 0),
    ("orca-v2.build.new-wallet", 20, 6645, 31, 2),
    ("orca-v2.shape.sell", 29, 7022, 31, 0),
    ("orca-v2.build.sell", 24, 6760, 31, 0),
    ("orca-whirlpool.open", 2, 1544, 3, 1),
    ("orca-whirlpool.reopen", 12, 22296, 8, 0),
    ("orca-whirlpool.reads", 1, 192, 0, 0),
    ("orca-whirlpool.quote.buy", 0, 0, 1, 0),
    ("orca-whirlpool.quote.buy.opened", 0, 0, 1, 1),
    ("orca-whirlpool.leg.buy.warm", 3, 673, 3, 0),
    ("orca-whirlpool.leg.buy", 3, 673, 3, 2),
    ("orca-whirlpool.quote.sell", 0, 0, 1, 0),
    ("orca-whirlpool.quote.sell.opened", 0, 0, 1, 1),
    ("orca-whirlpool.leg.sell.warm", 3, 673, 3, 0),
    ("orca-whirlpool.leg.sell", 3, 673, 3, 2),
    ("orca-whirlpool.row", 0, 0, 0, 0),
    ("orca-whirlpool.at_spot.buy", 0, 0, 1, 0),
    ("orca-whirlpool.at_spot.sell", 0, 0, 1, 0),
    ("orca-whirlpool.work_out", 3, 2512, 6, 0),
    ("orca-whirlpool.quote.buy.worked", 0, 0, 0, 0),
    ("orca-whirlpool.at_spot.buy.worked", 0, 0, 0, 0),
    ("orca-whirlpool.quote.sell.worked", 0, 0, 0, 0),
    ("orca-whirlpool.at_spot.sell.worked", 0, 0, 0, 0),
    ("orca-whirlpool.quote.buy.followed", 0, 0, 1, 0),
    ("orca-whirlpool.quote.sell.followed", 0, 0, 1, 0),
    ("orca-whirlpool.reopen.followed", 2, 992, 8, 0),
    ("orca-whirlpool.shape.buy", 24, 6356, 30, 0),
    ("orca-whirlpool.build.buy", 20, 6734, 30, 0),
    ("orca-whirlpool.build.new-wallet", 20, 6734, 30, 2),
    ("orca-whirlpool.shape.sell", 29, 7111, 30, 0),
    ("orca-whirlpool.build.sell", 24, 6849, 30, 0),
    ("pancakeswap.open", 2, 4824, 3, 1),
    ("pancakeswap.reopen", 60, 40296, 33, 0),
    ("pancakeswap.reads", 7, 7296, 21, 0),
    ("pancakeswap.quote.buy", 0, 0, 3, 0),
    ("pancakeswap.quote.buy.opened", 0, 0, 3, 1),
    ("pancakeswap.leg.buy.warm", 8, 8333, 21, 0),
    ("pancakeswap.leg.buy", 8, 8333, 21, 2),
    ("pancakeswap.quote.sell", 0, 0, 3, 0),
    ("pancakeswap.quote.sell.opened", 0, 0, 3, 1),
    ("pancakeswap.leg.sell.warm", 7, 4345, 11, 0),
    ("pancakeswap.leg.sell", 7, 4345, 11, 2),
    ("pancakeswap.row", 0, 0, 0, 0),
    ("pancakeswap.at_spot.buy", 0, 0, 3, 0),
    ("pancakeswap.at_spot.sell", 0, 0, 3, 0),
    ("pancakeswap.work_out", 4, 3168, 35, 0),
    ("pancakeswap.quote.buy.worked", 0, 0, 0, 0),
    ("pancakeswap.at_spot.buy.worked", 0, 0, 0, 0),
    ("pancakeswap.quote.sell.worked", 0, 0, 0, 0),
    ("pancakeswap.at_spot.sell.worked", 0, 0, 0, 0),
    ("pancakeswap.shape.buy", 29, 14107, 90, 0),
    ("pancakeswap.build.buy", 26, 16533, 90, 0),
    ("pancakeswap.build.new-wallet", 26, 16533, 90, 2),
    ("pancakeswap.shape.sell", 33, 10834, 60, 0),
    ("pancakeswap.build.sell", 29, 12620, 60, 0),
    ("penguin.open", 1, 768, 1, 1),
    ("penguin.reopen", 1, 768, 1, 0),
    ("penguin.reads", 1, 96, 0, 0),
    ("penguin.quote.buy", 0, 0, 3, 0),
    ("penguin.quote.buy.opened", 0, 0, 3, 0),
    ("penguin.leg.buy.warm", 3, 613, 3, 0),
    ("penguin.leg.buy", 3, 613, 3, 2),
    ("penguin.quote.sell", 0, 0, 3, 0),
    ("penguin.quote.sell.opened", 0, 0, 3, 0),
    ("penguin.leg.sell.warm", 3, 613, 3, 0),
    ("penguin.leg.sell", 3, 613, 3, 2),
    ("penguin.row", 0, 0, 0, 0),
    ("penguin.at_spot.buy", 0, 0, 3, 0),
    ("penguin.small_trade_bound.buy", 0, 0, 3, 0),
    ("penguin.at_spot.sell", 0, 0, 3, 0),
    ("penguin.small_trade_bound.sell", 0, 0, 3, 0),
    ("penguin.work_out", 0, 0, 3, 0),
    ("penguin.quote.buy.worked", 0, 0, 0, 0),
    ("penguin.at_spot.buy.worked", 0, 0, 0, 0),
    ("penguin.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("penguin.quote.sell.worked", 0, 0, 0, 0),
    ("penguin.at_spot.sell.worked", 0, 0, 0, 0),
    ("penguin.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("penguin.shape.buy", 24, 6267, 31, 0),
    ("penguin.build.buy", 20, 6645, 31, 0),
    ("penguin.build.new-wallet", 20, 6645, 31, 2),
    ("penguin.shape.sell", 29, 7022, 31, 0),
    ("penguin.build.sell", 24, 6760, 31, 0),
    ("perena.open", 1, 848, 3, 0),
    ("perena.reopen", 1, 848, 1, 0),
    ("perena.reads", 1, 128, 0, 0),
    ("perena.quote.buy", 0, 0, 2, 0),
    ("perena.quote.buy.opened", 0, 0, 2, 0),
    ("perena.leg.buy.warm", 3, 656, 0, 0),
    ("perena.leg.buy", 3, 656, 0, 2),
    ("perena.quote.sell", 0, 0, 2, 0),
    ("perena.quote.sell.opened", 0, 0, 2, 0),
    ("perena.leg.sell.warm", 3, 656, 0, 0),
    ("perena.leg.sell", 3, 656, 0, 2),
    ("perena.row", 0, 0, 0, 0),
    ("perena.at_spot.buy", 0, 0, 2, 0),
    ("perena.at_spot.sell", 0, 0, 2, 0),
    ("perena.work_out", 0, 0, 2, 0),
    ("perena.quote.buy.worked", 0, 0, 0, 0),
    ("perena.at_spot.buy.worked", 0, 0, 0, 0),
    ("perena.quote.sell.worked", 0, 0, 0, 0),
    ("perena.at_spot.sell.worked", 0, 0, 0, 0),
    ("perena.shape.buy", 21, 5900, 25, 0),
    ("perena.build.buy", 17, 6278, 25, 0),
    ("perena.build.new-wallet", 17, 6278, 25, 2),
    ("perena.shape.sell", 21, 5900, 25, 0),
    ("perena.build.sell", 17, 6278, 25, 0),
    ("pumpfun.open", 1, 864, 2, 3),
    ("pumpfun.reopen", 1, 864, 2, 0),
    ("pumpfun.reads", 2, 192, 0, 0),
    ("pumpfun.quote.buy", 0, 0, 1, 0),
    ("pumpfun.quote.buy.opened", 0, 0, 1, 0),
    ("pumpfun.leg.buy.warm", 8, 1406, 4, 0),
    ("pumpfun.leg.buy", 8, 1406, 4, 4),
    ("pumpfun.quote.sell", 0, 0, 1, 0),
    ("pumpfun.quote.sell.opened", 0, 0, 1, 0),
    ("pumpfun.leg.sell.warm", 8, 1406, 4, 0),
    ("pumpfun.leg.sell", 8, 1406, 4, 4),
    ("pumpfun.row", 0, 0, 0, 0),
    ("pumpfun.at_spot.buy", 0, 0, 1, 0),
    ("pumpfun.at_spot.sell", 0, 0, 1, 0),
    ("pumpfun.work_out", 2, 384, 3, 0),
    ("pumpfun.quote.buy.worked", 0, 0, 0, 0),
    ("pumpfun.at_spot.buy.worked", 0, 0, 0, 0),
    ("pumpfun.quote.sell.worked", 0, 0, 0, 0),
    ("pumpfun.at_spot.sell.worked", 0, 0, 0, 0),
    ("pumpfun.derive", 1, 65, 0, 1),
    ("pumpfun.quote.buy_exact_out", 0, 0, 1, 0),
    ("pumpfun.quote_after.buy", 1, 864, 1, 0),
    ("pumpfun.leg.buy_cashback.warm", 9, 2766, 4, 0),
    ("pumpfun.leg.buy_cashback", 9, 2766, 4, 6),
    ("pumpfun.leg.buy_token_quote.warm", 9, 1918, 4, 0),
    ("pumpfun.leg.buy_token_quote", 9, 1918, 4, 4),
    ("pumpfun.shape.buy_cashback", 27, 8075, 56, 0),
    ("pumpfun.build.buy_cashback", 26, 10706, 56, 0),
    ("pumpfun.shape.buy_token_quote", 32, 8241, 41, 0),
    ("pumpfun.build.buy_token_quote", 25, 7774, 40, 0),
    ("pumpfun.shape.buy", 26, 6675, 38, 0),
    ("pumpfun.build.buy", 24, 7258, 38, 0),
    ("pumpfun.build.new-wallet", 24, 7258, 38, 4),
    ("pumpfun.shape.sell", 26, 6667, 38, 0),
    ("pumpfun.build.sell", 24, 7250, 38, 0),
    ("pumpswap.open", 1, 880, 4, 2),
    ("pumpswap.reopen", 1, 880, 4, 0),
    ("pumpswap.reads", 1, 224, 0, 0),
    ("pumpswap.quote.buy", 0, 0, 5, 0),
    ("pumpswap.quote.buy.opened", 0, 0, 5, 0),
    ("pumpswap.leg.buy.warm", 6, 2037, 3, 0),
    ("pumpswap.leg.buy", 6, 2037, 3, 3),
    ("pumpswap.quote.sell", 0, 0, 5, 0),
    ("pumpswap.quote.sell.opened", 0, 0, 5, 0),
    ("pumpswap.leg.sell.warm", 6, 2037, 3, 0),
    ("pumpswap.leg.sell", 6, 2037, 3, 3),
    ("pumpswap.row", 0, 0, 0, 0),
    ("pumpswap.at_spot.buy", 0, 0, 5, 0),
    ("pumpswap.at_spot.sell", 0, 0, 5, 0),
    ("pumpswap.work_out", 0, 0, 5, 0),
    ("pumpswap.quote.buy.worked", 0, 0, 0, 0),
    ("pumpswap.at_spot.buy.worked", 0, 0, 0, 0),
    ("pumpswap.quote.sell.worked", 0, 0, 0, 0),
    ("pumpswap.at_spot.sell.worked", 0, 0, 0, 0),
    ("pumpswap.shape.buy", 34, 8693, 38, 0),
    ("pumpswap.build.buy", 30, 9071, 38, 0),
    ("pumpswap.build.new-wallet", 30, 9071, 38, 3),
    ("pumpswap.shape.sell", 30, 8578, 38, 0),
    ("pumpswap.build.sell", 25, 8316, 38, 0),
    ("raydium-clmm.open", 2, 4824, 3, 1),
    ("raydium-clmm.reopen", 80, 155816, 43, 0),
    ("raydium-clmm.reads", 7, 7296, 21, 0),
    ("raydium-clmm.quote.buy", 0, 0, 3, 0),
    ("raydium-clmm.quote.buy.opened", 0, 0, 3, 1),
    ("raydium-clmm.leg.buy.warm", 8, 8333, 21, 0),
    ("raydium-clmm.leg.buy", 8, 8333, 21, 2),
    ("raydium-clmm.quote.sell", 0, 0, 3, 0),
    ("raydium-clmm.quote.sell.opened", 0, 0, 3, 1),
    ("raydium-clmm.leg.sell.warm", 8, 8333, 21, 0),
    ("raydium-clmm.leg.sell", 8, 8333, 21, 2),
    ("raydium-clmm.row", 0, 0, 0, 0),
    ("raydium-clmm.at_spot.buy", 0, 0, 3, 0),
    ("raydium-clmm.at_spot.sell", 0, 0, 3, 0),
    ("raydium-clmm.work_out", 3, 3008, 45, 0),
    ("raydium-clmm.quote.buy.worked", 0, 0, 0, 0),
    ("raydium-clmm.at_spot.buy.worked", 0, 0, 0, 0),
    ("raydium-clmm.quote.sell.worked", 0, 0, 0, 0),
    ("raydium-clmm.at_spot.sell.worked", 0, 0, 0, 0),
    ("raydium-clmm.quote.1", 0, 0, 3, 0),
    ("raydium-clmm.quote.1.followed", 0, 0, 3, 0),
    ("raydium-clmm.quote.10", 0, 0, 3, 0),
    ("raydium-clmm.quote.10.followed", 0, 0, 3, 0),
    ("raydium-clmm.quote.50", 0, 0, 4, 0),
    ("raydium-clmm.quote.50.followed", 0, 0, 4, 0),
    ("raydium-clmm.quote.most", 0, 0, 21, 0),
    ("raydium-clmm.quote.most.followed", 0, 0, 21, 0),
    ("raydium-clmm.derive.array", 0, 0, 0, 1),
    ("raydium-clmm.quote.1.opened", 0, 0, 3, 1),
    ("raydium-clmm.quote.1.reopened", 0, 0, 3, 0),
    ("raydium-clmm.leg.narrow.warm", 5, 1321, 3, 0),
    ("raydium-clmm.leg.narrow", 5, 1321, 3, 2),
    ("raydium-clmm.reopen.followed", 2, 1632, 43, 0),
    ("raydium-clmm.shape.buy", 29, 14107, 90, 0),
    ("raydium-clmm.build.buy", 26, 16533, 90, 0),
    ("raydium-clmm.build.new-wallet", 26, 16533, 90, 2),
    ("raydium-clmm.shape.sell", 34, 14862, 90, 0),
    ("raydium-clmm.build.sell", 30, 16648, 90, 0),
    ("raydium-cpmm.open", 1, 728, 1, 0),
    ("raydium-cpmm.reopen", 1, 728, 1, 0),
    ("raydium-cpmm.reads", 2, 160, 0, 0),
    ("raydium-cpmm.quote.buy", 0, 0, 3, 0),
    ("raydium-cpmm.quote.buy.opened", 0, 0, 3, 0),
    ("raydium-cpmm.leg.buy.warm", 3, 722, 0, 0),
    ("raydium-cpmm.leg.buy", 3, 722, 0, 2),
    ("raydium-cpmm.quote.sell", 0, 0, 3, 0),
    ("raydium-cpmm.quote.sell.opened", 0, 0, 3, 0),
    ("raydium-cpmm.leg.sell.warm", 3, 722, 0, 0),
    ("raydium-cpmm.leg.sell", 3, 722, 0, 2),
    ("raydium-cpmm.row", 0, 0, 0, 0),
    ("raydium-cpmm.at_spot.buy", 0, 0, 3, 0),
    ("raydium-cpmm.at_spot.sell", 0, 0, 3, 0),
    ("raydium-cpmm.work_out", 0, 0, 4, 0),
    ("raydium-cpmm.quote.buy.worked", 0, 0, 0, 0),
    ("raydium-cpmm.at_spot.buy.worked", 0, 0, 0, 0),
    ("raydium-cpmm.quote.sell.worked", 0, 0, 0, 0),
    ("raydium-cpmm.at_spot.sell.worked", 0, 0, 0, 0),
    ("raydium-cpmm.quote.buy_exact_out", 0, 0, 3, 0),
    ("raydium-cpmm.successors", 1, 390, 0, 6),
    ("raydium-cpmm.open.withheld", 1, 728, 3, 0),
    ("raydium-cpmm.quote.withheld", 0, 0, 5, 0),
    ("raydium-cpmm.quote.withheld_exact_out", 0, 0, 5, 0),
    ("raydium-cpmm.leg.withheld.warm", 3, 722, 0, 0),
    ("raydium-cpmm.leg.withheld", 3, 722, 0, 2),
    ("raydium-cpmm.shape.buy", 24, 6395, 28, 0),
    ("raydium-cpmm.build.buy", 20, 6773, 28, 0),
    ("raydium-cpmm.build.new-wallet", 20, 6773, 28, 2),
    ("raydium-cpmm.shape.sell", 29, 7150, 28, 0),
    ("raydium-cpmm.build.sell", 24, 6888, 28, 0),
    ("raydium-launchlab.open", 1, 792, 5, 4),
    ("raydium-launchlab.reopen", 1, 792, 5, 0),
    ("raydium-launchlab.reads", 1, 224, 0, 0),
    ("raydium-launchlab.quote.buy", 0, 0, 2, 0),
    ("raydium-launchlab.quote.buy.opened", 0, 0, 2, 0),
    ("raydium-launchlab.leg.buy.warm", 3, 900, 4, 0),
    ("raydium-launchlab.leg.buy", 3, 900, 4, 2),
    ("raydium-launchlab.quote.sell", 0, 0, 2, 0),
    ("raydium-launchlab.quote.sell.opened", 0, 0, 2, 0),
    ("raydium-launchlab.leg.sell.warm", 3, 900, 4, 0),
    ("raydium-launchlab.leg.sell", 3, 900, 4, 2),
    ("raydium-launchlab.row", 0, 0, 0, 0),
    ("raydium-launchlab.at_spot.buy", 0, 0, 2, 0),
    ("raydium-launchlab.at_spot.sell", 0, 0, 2, 0),
    ("raydium-launchlab.work_out", 0, 0, 2, 0),
    ("raydium-launchlab.quote.buy.worked", 0, 0, 0, 0),
    ("raydium-launchlab.at_spot.buy.worked", 0, 0, 0, 0),
    ("raydium-launchlab.quote.sell.worked", 0, 0, 0, 0),
    ("raydium-launchlab.at_spot.sell.worked", 0, 0, 0, 0),
    ("raydium-launchlab.shape.buy", 21, 6178, 40, 0),
    ("raydium-launchlab.build.buy", 17, 6556, 40, 0),
    ("raydium-launchlab.build.new-wallet", 17, 6556, 40, 2),
    ("raydium-launchlab.shape.sell", 21, 6178, 40, 0),
    ("raydium-launchlab.build.sell", 17, 6556, 40, 0),
    ("raydium-v4.open", 1, 496, 1, 0),
    ("raydium-v4.reopen", 1, 496, 1, 0),
    ("raydium-v4.reads", 1, 64, 0, 0),
    ("raydium-v4.quote.buy", 0, 0, 2, 0),
    ("raydium-v4.quote.buy.opened", 0, 0, 2, 0),
    ("raydium-v4.leg.buy.warm", 3, 545, 0, 0),
    ("raydium-v4.leg.buy", 3, 545, 0, 2),
    ("raydium-v4.quote.sell", 0, 0, 2, 0),
    ("raydium-v4.quote.sell.opened", 0, 0, 2, 0),
    ("raydium-v4.leg.sell.warm", 3, 545, 0, 0),
    ("raydium-v4.leg.sell", 3, 545, 0, 2),
    ("raydium-v4.row", 0, 0, 0, 0),
    ("raydium-v4.at_spot.buy", 0, 0, 2, 0),
    ("raydium-v4.at_spot.sell", 0, 0, 2, 0),
    ("raydium-v4.work_out", 0, 0, 2, 0),
    ("raydium-v4.quote.buy.worked", 0, 0, 0, 0),
    ("raydium-v4.at_spot.buy.worked", 0, 0, 0, 0),
    ("raydium-v4.quote.sell.worked", 0, 0, 0, 0),
    ("raydium-v4.at_spot.sell.worked", 0, 0, 0, 0),
    ("raydium-v4.shape.buy", 24, 6191, 21, 0),
    ("raydium-v4.build.buy", 20, 6569, 21, 0),
    ("raydium-v4.build.new-wallet", 20, 6569, 21, 2),
    ("raydium-v4.shape.sell", 29, 6946, 21, 0),
    ("raydium-v4.build.sell", 24, 6684, 21, 0),
    ("saber.open", 1, 768, 1, 1),
    ("saber.reopen", 1, 768, 1, 0),
    ("saber.reads", 1, 96, 0, 0),
    ("saber.quote.buy", 0, 0, 4, 0),
    ("saber.quote.buy.opened", 0, 0, 4, 0),
    ("saber.leg.buy.warm", 3, 579, 4, 0),
    ("saber.leg.buy", 3, 579, 4, 2),
    ("saber.quote.sell", 0, 0, 4, 0),
    ("saber.quote.sell.opened", 0, 0, 4, 0),
    ("saber.leg.sell.warm", 3, 579, 4, 0),
    ("saber.leg.sell", 3, 579, 4, 2),
    ("saber.row", 0, 0, 0, 0),
    ("saber.at_spot.buy", 0, 0, 4, 0),
    ("saber.at_spot.sell", 0, 0, 4, 0),
    ("saber.small_trade_bound.buy", 0, 0, 4, 0),
    ("saber.small_trade_bound.sell", 0, 0, 4, 0),
    ("saber.work_out", 0, 0, 4, 0),
    ("saber.quote.buy.worked", 0, 0, 0, 0),
    ("saber.at_spot.buy.worked", 0, 0, 0, 0),
    ("saber.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("saber.quote.sell.worked", 0, 0, 0, 0),
    ("saber.at_spot.sell.worked", 0, 0, 0, 0),
    ("saber.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("saber.shape.buy", 21, 5806, 27, 0),
    ("saber.build.buy", 17, 6184, 27, 0),
    ("saber.build.new-wallet", 17, 6184, 27, 2),
    ("saber.shape.sell", 21, 5806, 27, 0),
    ("saber.build.sell", 17, 6184, 27, 0),
    ("sanctum-multi.open", 1, 480, 2, 1),
    ("sanctum-multi.reopen", 1, 480, 2, 0),
    ("sanctum-multi.reads", 1, 32, 0, 0),
    ("sanctum-multi.quote.buy", 0, 0, 1, 0),
    ("sanctum-multi.quote.buy.opened", 0, 0, 1, 0),
    ("sanctum-multi.leg.buy.warm", 3, 485, 0, 0),
    ("sanctum-multi.leg.buy", 3, 485, 0, 1),
    ("sanctum-multi.quote.sell", 0, 0, 1, 0),
    ("sanctum-multi.quote.sell.opened", 0, 0, 1, 0),
    ("sanctum-multi.leg.sell.warm", 3, 553, 0, 0),
    ("sanctum-multi.leg.sell", 3, 553, 0, 1),
    ("sanctum-multi.row", 0, 0, 0, 0),
    ("sanctum-multi.at_spot.buy", 0, 0, 1, 0),
    ("sanctum-multi.at_spot.sell", 0, 0, 1, 0),
    ("sanctum-multi.work_out", 0, 0, 1, 0),
    ("sanctum-multi.quote.buy.worked", 0, 0, 0, 0),
    ("sanctum-multi.at_spot.buy.worked", 0, 0, 0, 0),
    ("sanctum-multi.quote.sell.worked", 0, 0, 0, 0),
    ("sanctum-multi.at_spot.sell.worked", 0, 0, 0, 0),
    ("sanctum-multi.shape.buy", 19, 5499, 20, 0),
    ("sanctum-multi.build.buy", 17, 6082, 20, 0),
    ("sanctum-multi.build.new-wallet", 17, 6082, 20, 1),
    ("sanctum-multi.shape.sell", 19, 5575, 24, 0),
    ("sanctum-multi.build.sell", 17, 6158, 24, 0),
    ("sanctum-single.open", 1, 480, 2, 1),
    ("sanctum-single.reopen", 1, 480, 2, 0),
    ("sanctum-single.reads", 1, 32, 0, 0),
    ("sanctum-single.quote.buy", 0, 0, 1, 0),
    ("sanctum-single.quote.buy.opened", 0, 0, 1, 0),
    ("sanctum-single.leg.buy.warm", 3, 485, 0, 0),
    ("sanctum-single.leg.buy", 3, 485, 0, 1),
    ("sanctum-single.quote.sell", 0, 0, 1, 0),
    ("sanctum-single.quote.sell.opened", 0, 0, 1, 0),
    ("sanctum-single.leg.sell.warm", 3, 553, 0, 0),
    ("sanctum-single.leg.sell", 3, 553, 0, 1),
    ("sanctum-single.row", 0, 0, 0, 0),
    ("sanctum-single.at_spot.buy", 0, 0, 1, 0),
    ("sanctum-single.at_spot.sell", 0, 0, 1, 0),
    ("sanctum-single.work_out", 0, 0, 1, 0),
    ("sanctum-single.quote.buy.worked", 0, 0, 0, 0),
    ("sanctum-single.at_spot.buy.worked", 0, 0, 0, 0),
    ("sanctum-single.quote.sell.worked", 0, 0, 0, 0),
    ("sanctum-single.at_spot.sell.worked", 0, 0, 0, 0),
    ("sanctum-single.shape.buy", 19, 5499, 20, 0),
    ("sanctum-single.build.buy", 17, 6082, 20, 0),
    ("sanctum-single.build.new-wallet", 17, 6082, 20, 1),
    ("sanctum-single.shape.sell", 19, 5575, 24, 0),
    ("sanctum-single.build.sell", 17, 6158, 24, 0),
    ("sanctum-sols.open", 1, 144, 2, 1),
    ("sanctum-sols.reopen", 1, 144, 1, 0),
    ("sanctum-sols.reads", 0, 0, 0, 0),
    ("sanctum-sols.quote.buy", 0, 0, 0, 0),
    ("sanctum-sols.quote.buy.opened", 0, 0, 0, 0),
    ("sanctum-sols.leg.buy.warm", 4, 707, 0, 0),
    ("sanctum-sols.leg.buy", 4, 707, 0, 2),
    ("sanctum-sols.quote.sell", 0, 0, 0, 0),
    ("sanctum-sols.quote.sell.opened", 0, 0, 0, 0),
    ("sanctum-sols.leg.sell.warm", 4, 673, 0, 0),
    ("sanctum-sols.leg.sell", 4, 673, 0, 2),
    ("sanctum-sols.row", 0, 0, 0, 0),
    ("sanctum-sols.at_spot.buy", 0, 0, 0, 0),
    ("sanctum-sols.at_spot.sell", 0, 0, 0, 0),
    ("sanctum-sols.work_out", 0, 0, 0, 0),
    ("sanctum-sols.quote.buy.worked", 0, 0, 0, 0),
    ("sanctum-sols.at_spot.buy.worked", 0, 0, 0, 0),
    ("sanctum-sols.quote.sell.worked", 0, 0, 0, 0),
    ("sanctum-sols.at_spot.sell.worked", 0, 0, 0, 0),
    ("sanctum-sols.shape.buy", 30, 7093, 20, 0),
    ("sanctum-sols.build.buy", 25, 6831, 20, 0),
    ("sanctum-sols.build.new-wallet", 25, 6831, 20, 2),
    ("sanctum-sols.shape.sell", 25, 6296, 18, 0),
    ("sanctum-sols.build.sell", 21, 6674, 18, 0),
    ("saros.open", 1, 768, 1, 1),
    ("saros.reopen", 1, 768, 1, 0),
    ("saros.reads", 1, 96, 0, 0),
    ("saros.quote.buy", 0, 0, 3, 0),
    ("saros.quote.buy.opened", 0, 0, 3, 0),
    ("saros.leg.buy.warm", 3, 613, 3, 0),
    ("saros.leg.buy", 3, 613, 3, 2),
    ("saros.quote.sell", 0, 0, 3, 0),
    ("saros.quote.sell.opened", 0, 0, 3, 0),
    ("saros.leg.sell.warm", 3, 613, 3, 0),
    ("saros.leg.sell", 3, 613, 3, 2),
    ("saros.row", 0, 0, 0, 0),
    ("saros.at_spot.buy", 0, 0, 3, 0),
    ("saros.small_trade_bound.buy", 0, 0, 3, 0),
    ("saros.at_spot.sell", 0, 0, 3, 0),
    ("saros.small_trade_bound.sell", 0, 0, 3, 0),
    ("saros.work_out", 0, 0, 3, 0),
    ("saros.quote.buy.worked", 0, 0, 0, 0),
    ("saros.at_spot.buy.worked", 0, 0, 0, 0),
    ("saros.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("saros.quote.sell.worked", 0, 0, 0, 0),
    ("saros.at_spot.sell.worked", 0, 0, 0, 0),
    ("saros.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("saros.shape.buy", 24, 6267, 31, 0),
    ("saros.build.buy", 20, 6645, 31, 0),
    ("saros.build.new-wallet", 20, 6645, 31, 2),
    ("saros.shape.sell", 29, 7022, 31, 0),
    ("saros.build.sell", 24, 6760, 31, 0),
    ("saros-dlmm.open", 3, 1696, 3, 0),
    ("saros-dlmm.reopen", 1, 1328, 1, 0),
    ("saros-dlmm.reads", 1, 160, 2, 0),
    ("saros-dlmm.quote.buy", 0, 0, 2, 0),
    ("saros-dlmm.quote.buy.opened", 0, 0, 2, 2),
    ("saros-dlmm.leg.buy.warm", 3, 928, 2, 0),
    ("saros-dlmm.leg.buy", 3, 928, 2, 4),
    ("saros-dlmm.quote.sell", 0, 0, 2, 0),
    ("saros-dlmm.quote.sell.opened", 0, 0, 2, 2),
    ("saros-dlmm.leg.sell.warm", 3, 928, 2, 0),
    ("saros-dlmm.leg.sell", 3, 928, 2, 4),
    ("saros-dlmm.row", 0, 0, 0, 0),
    ("saros-dlmm.at_spot.buy", 0, 0, 2, 0),
    ("saros-dlmm.at_spot.sell", 0, 0, 2, 0),
    ("saros-dlmm.work_out", 0, 0, 2, 0),
    ("saros-dlmm.quote.buy.worked", 0, 0, 0, 0),
    ("saros-dlmm.at_spot.buy.worked", 0, 0, 0, 0),
    ("saros-dlmm.quote.sell.worked", 0, 0, 0, 0),
    ("saros-dlmm.at_spot.sell.worked", 0, 0, 0, 0),
    ("saros-dlmm.shape.buy", 21, 6204, 39, 0),
    ("saros-dlmm.build.buy", 17, 6582, 39, 0),
    ("saros-dlmm.build.new-wallet", 17, 6582, 39, 2),
    ("saros-dlmm.shape.sell", 21, 6204, 39, 0),
    ("saros-dlmm.build.sell", 17, 6582, 39, 0),
    ("scale-amm.open", 3, 872, 4, 4),
    ("scale-amm.reopen", 3, 776, 4, 0),
    ("scale-amm.reads", 2, 160, 1, 0),
    ("scale-amm.quote.buy", 0, 0, 3, 0),
    ("scale-amm.quote.buy.opened", 0, 0, 3, 0),
    ("scale-amm.leg.buy.warm", 3, 790, 1, 0),
    ("scale-amm.leg.buy", 3, 790, 1, 2),
    ("scale-amm.quote.sell", 0, 0, 3, 0),
    ("scale-amm.quote.sell.opened", 0, 0, 3, 0),
    ("scale-amm.leg.sell.warm", 3, 790, 1, 0),
    ("scale-amm.leg.sell", 3, 790, 1, 2),
    ("scale-amm.row", 0, 0, 0, 0),
    ("scale-amm.at_spot.buy", 0, 0, 3, 0),
    ("scale-amm.at_spot.sell", 0, 0, 3, 0),
    ("scale-amm.work_out", 0, 0, 3, 0),
    ("scale-amm.quote.buy.worked", 0, 0, 0, 0),
    ("scale-amm.at_spot.buy.worked", 0, 0, 0, 0),
    ("scale-amm.quote.sell.worked", 0, 0, 0, 0),
    ("scale-amm.at_spot.sell.worked", 0, 0, 0, 0),
    ("scale-amm.shape.buy", 29, 7226, 32, 0),
    ("scale-amm.build.buy", 24, 6964, 32, 0),
    ("scale-amm.build.new-wallet", 24, 6964, 32, 2),
    ("scale-amm.shape.sell", 24, 6471, 32, 0),
    ("scale-amm.build.sell", 20, 6849, 32, 0),
    ("solayer.open", 1, 208, 3, 1),
    ("solayer.reopen", 1, 208, 1, 0),
    ("solayer.reads", 1, 32, 0, 0),
    ("solayer.quote.buy", 0, 0, 1, 0),
    ("solayer.quote.buy.opened", 0, 0, 1, 0),
    ("solayer.leg.buy.warm", 3, 612, 0, 0),
    ("solayer.leg.buy", 3, 612, 0, 2),
    ("solayer.quote.sell", 0, 0, 1, 0),
    ("solayer.quote.sell.opened", 0, 0, 1, 0),
    ("solayer.leg.sell.warm", 3, 612, 0, 0),
    ("solayer.leg.sell", 3, 612, 0, 2),
    ("solayer.row", 0, 0, 0, 0),
    ("solayer.at_spot.buy", 0, 0, 1, 0),
    ("solayer.at_spot.sell", 0, 0, 1, 0),
    ("solayer.work_out", 0, 0, 1, 0),
    ("solayer.quote.buy.worked", 0, 0, 0, 0),
    ("solayer.at_spot.buy.worked", 0, 0, 0, 0),
    ("solayer.quote.sell.worked", 0, 0, 0, 0),
    ("solayer.at_spot.sell.worked", 0, 0, 0, 0),
    ("solayer.shape.buy", 21, 5831, 21, 0),
    ("solayer.build.buy", 17, 6209, 21, 0),
    ("solayer.build.new-wallet", 17, 6209, 21, 2),
    ("solayer.shape.sell", 21, 5831, 21, 0),
    ("solayer.build.sell", 17, 6209, 21, 0),
    ("stabble-clmm.open", 2, 4824, 3, 1),
    ("stabble-clmm.reopen", 6, 1904, 6, 0),
    ("stabble-clmm.reads", 3, 704, 2, 0),
    ("stabble-clmm.quote.buy", 0, 0, 3, 0),
    ("stabble-clmm.quote.buy.opened", 0, 0, 3, 1),
    ("stabble-clmm.leg.buy.warm", 5, 1255, 2, 0),
    ("stabble-clmm.leg.buy", 5, 1255, 2, 2),
    ("stabble-clmm.quote.sell", 0, 0, 3, 0),
    ("stabble-clmm.quote.sell.opened", 0, 0, 3, 1),
    ("stabble-clmm.leg.sell.warm", 5, 1255, 2, 0),
    ("stabble-clmm.leg.sell", 5, 1255, 2, 2),
    ("stabble-clmm.row", 0, 0, 0, 0),
    ("stabble-clmm.at_spot.buy", 0, 0, 3, 0),
    ("stabble-clmm.at_spot.sell", 0, 0, 3, 0),
    ("stabble-clmm.work_out", 5, 1120, 7, 0),
    ("stabble-clmm.quote.buy.worked", 0, 0, 0, 0),
    ("stabble-clmm.at_spot.buy.worked", 0, 0, 0, 0),
    ("stabble-clmm.quote.sell.worked", 0, 0, 0, 0),
    ("stabble-clmm.at_spot.sell.worked", 0, 0, 0, 0),
    ("stabble-clmm.shape.buy", 23, 6530, 33, 0),
    ("stabble-clmm.build.buy", 19, 6908, 33, 0),
    ("stabble-clmm.build.new-wallet", 19, 6908, 33, 2),
    ("stabble-clmm.shape.sell", 23, 6530, 33, 0),
    ("stabble-clmm.build.sell", 19, 6908, 33, 0),
    ("stabble-stable.open", 2, 664, 3, 0),
    ("stabble-stable.reopen", 1, 576, 1, 0),
    ("stabble-stable.reads", 1, 32, 0, 0),
    ("stabble-stable.quote.buy", 0, 0, 1, 0),
    ("stabble-stable.quote.buy.opened", 0, 0, 1, 0),
    ("stabble-stable.leg.buy.warm", 3, 791, 2, 0),
    ("stabble-stable.leg.buy", 3, 791, 2, 5),
    ("stabble-stable.quote.sell", 0, 0, 1, 0),
    ("stabble-stable.quote.sell.opened", 0, 0, 1, 0),
    ("stabble-stable.leg.sell.warm", 3, 791, 2, 0),
    ("stabble-stable.leg.sell", 3, 791, 2, 5),
    ("stabble-stable.row", 0, 0, 0, 0),
    ("stabble-stable.at_spot.buy", 0, 0, 1, 0),
    ("stabble-stable.small_trade_bound.buy", 0, 0, 1, 0),
    ("stabble-stable.at_spot.sell", 0, 0, 1, 0),
    ("stabble-stable.small_trade_bound.sell", 0, 0, 1, 0),
    ("stabble-stable.work_out", 0, 0, 1, 0),
    ("stabble-stable.quote.buy.worked", 0, 0, 0, 0),
    ("stabble-stable.at_spot.buy.worked", 0, 0, 0, 0),
    ("stabble-stable.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("stabble-stable.quote.sell.worked", 0, 0, 0, 0),
    ("stabble-stable.at_spot.sell.worked", 0, 0, 0, 0),
    ("stabble-stable.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("stabble-stable.shape.buy", 21, 6050, 33, 0),
    ("stabble-stable.build.buy", 17, 6428, 33, 0),
    ("stabble-stable.build.new-wallet", 17, 6428, 33, 2),
    ("stabble-stable.shape.sell", 21, 6050, 33, 0),
    ("stabble-stable.build.sell", 17, 6428, 33, 0),
    ("stabble-weighted.open", 2, 624, 3, 0),
    ("stabble-weighted.reopen", 1, 536, 1, 0),
    ("stabble-weighted.reads", 1, 32, 0, 0),
    ("stabble-weighted.quote.buy", 0, 0, 1, 0),
    ("stabble-weighted.quote.buy.opened", 0, 0, 1, 0),
    ("stabble-weighted.leg.buy.warm", 3, 791, 2, 0),
    ("stabble-weighted.leg.buy", 3, 791, 2, 5),
    ("stabble-weighted.quote.sell", 0, 0, 1, 0),
    ("stabble-weighted.quote.sell.opened", 0, 0, 1, 0),
    ("stabble-weighted.leg.sell.warm", 3, 791, 2, 0),
    ("stabble-weighted.leg.sell", 3, 791, 2, 5),
    ("stabble-weighted.row", 0, 0, 0, 0),
    ("stabble-weighted.at_spot.buy", 0, 0, 1, 0),
    ("stabble-weighted.small_trade_bound.buy", 0, 0, 1, 0),
    ("stabble-weighted.at_spot.sell", 0, 0, 1, 0),
    ("stabble-weighted.small_trade_bound.sell", 0, 0, 1, 0),
    ("stabble-weighted.work_out", 0, 0, 1, 0),
    ("stabble-weighted.quote.buy.worked", 0, 0, 0, 0),
    ("stabble-weighted.at_spot.buy.worked", 0, 0, 0, 0),
    ("stabble-weighted.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("stabble-weighted.quote.sell.worked", 0, 0, 0, 0),
    ("stabble-weighted.at_spot.sell.worked", 0, 0, 0, 0),
    ("stabble-weighted.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("stabble-weighted.shape.buy", 29, 7228, 33, 0),
    ("stabble-weighted.build.buy", 24, 6966, 33, 0),
    ("stabble-weighted.build.new-wallet", 24, 6966, 33, 2),
    ("stabble-weighted.shape.sell", 24, 6473, 33, 0),
    ("stabble-weighted.build.sell", 20, 6851, 33, 0),
    ("stableswap.open", 1, 592, 3, 5),
    ("stableswap.reopen", 1, 592, 1, 0),
    ("stableswap.reads", 1, 96, 0, 0),
    ("stableswap.quote.buy", 0, 0, 3, 0),
    ("stableswap.quote.buy.opened", 0, 0, 3, 0),
    ("stableswap.leg.buy.warm", 3, 824, 1, 0),
    ("stableswap.leg.buy", 3, 824, 1, 2),
    ("stableswap.quote.sell", 0, 0, 3, 0),
    ("stableswap.quote.sell.opened", 0, 0, 3, 0),
    ("stableswap.leg.sell.warm", 3, 824, 1, 0),
    ("stableswap.leg.sell", 3, 824, 1, 2),
    ("stableswap.row", 0, 0, 0, 0),
    ("stableswap.at_spot.buy", 0, 0, 3, 0),
    ("stableswap.at_spot.sell", 0, 0, 3, 0),
    ("stableswap.work_out", 0, 0, 3, 0),
    ("stableswap.quote.buy.worked", 0, 0, 0, 0),
    ("stableswap.at_spot.buy.worked", 0, 0, 0, 0),
    ("stableswap.quote.sell.worked", 0, 0, 0, 0),
    ("stableswap.at_spot.sell.worked", 0, 0, 0, 0),
    ("stableswap.shape.buy", 21, 6086, 32, 0),
    ("stableswap.build.buy", 17, 6464, 32, 0),
    ("stableswap.build.new-wallet", 17, 6464, 32, 2),
    ("stableswap.shape.sell", 21, 6086, 32, 0),
    ("stableswap.build.sell", 17, 6464, 32, 0),
    ("stake-pool.open", 1, 480, 2, 1),
    ("stake-pool.reopen", 1, 480, 2, 0),
    ("stake-pool.reads", 1, 32, 0, 0),
    ("stake-pool.quote.buy", 0, 0, 1, 0),
    ("stake-pool.quote.buy.opened", 0, 0, 1, 0),
    ("stake-pool.leg.buy.warm", 3, 485, 0, 0),
    ("stake-pool.leg.buy", 3, 485, 0, 1),
    ("stake-pool.quote.sell", 0, 0, 1, 0),
    ("stake-pool.quote.sell.opened", 0, 0, 1, 0),
    ("stake-pool.leg.sell.warm", 3, 553, 0, 0),
    ("stake-pool.leg.sell", 3, 553, 0, 1),
    ("stake-pool.row", 0, 0, 0, 0),
    ("stake-pool.at_spot.buy", 0, 0, 1, 0),
    ("stake-pool.at_spot.sell", 0, 0, 1, 0),
    ("stake-pool.work_out", 0, 0, 1, 0),
    ("stake-pool.quote.buy.worked", 0, 0, 0, 0),
    ("stake-pool.at_spot.buy.worked", 0, 0, 0, 0),
    ("stake-pool.quote.sell.worked", 0, 0, 0, 0),
    ("stake-pool.at_spot.sell.worked", 0, 0, 0, 0),
    ("stake-pool.shape.buy", 19, 5480, 20, 0),
    ("stake-pool.build.buy", 17, 6063, 20, 0),
    ("stake-pool.build.new-wallet", 17, 6063, 20, 1),
    ("stake-pool.shape.sell", 19, 5575, 24, 0),
    ("stake-pool.build.sell", 17, 6158, 24, 0),
    ("stepn.open", 1, 768, 1, 1),
    ("stepn.reopen", 1, 768, 1, 0),
    ("stepn.reads", 1, 96, 0, 0),
    ("stepn.quote.buy", 0, 0, 3, 0),
    ("stepn.quote.buy.opened", 0, 0, 3, 0),
    ("stepn.leg.buy.warm", 3, 613, 3, 0),
    ("stepn.leg.buy", 3, 613, 3, 2),
    ("stepn.quote.sell", 0, 0, 3, 0),
    ("stepn.quote.sell.opened", 0, 0, 3, 0),
    ("stepn.leg.sell.warm", 3, 613, 3, 0),
    ("stepn.leg.sell", 3, 613, 3, 2),
    ("stepn.row", 0, 0, 0, 0),
    ("stepn.at_spot.buy", 0, 0, 3, 0),
    ("stepn.small_trade_bound.buy", 0, 0, 3, 0),
    ("stepn.at_spot.sell", 0, 0, 3, 0),
    ("stepn.small_trade_bound.sell", 0, 0, 3, 0),
    ("stepn.work_out", 0, 0, 3, 0),
    ("stepn.quote.buy.worked", 0, 0, 0, 0),
    ("stepn.at_spot.buy.worked", 0, 0, 0, 0),
    ("stepn.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("stepn.quote.sell.worked", 0, 0, 0, 0),
    ("stepn.at_spot.sell.worked", 0, 0, 0, 0),
    ("stepn.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("stepn.shape.buy", 24, 6267, 31, 0),
    ("stepn.build.buy", 20, 6645, 31, 0),
    ("stepn.build.new-wallet", 20, 6645, 31, 2),
    ("stepn.shape.sell", 29, 7022, 31, 0),
    ("stepn.build.sell", 24, 6760, 31, 0),
    ("token-swap.open", 1, 768, 1, 1),
    ("token-swap.reopen", 1, 768, 1, 0),
    ("token-swap.reads", 1, 96, 0, 0),
    ("token-swap.quote.buy", 0, 0, 3, 0),
    ("token-swap.quote.buy.opened", 0, 0, 3, 0),
    ("token-swap.leg.buy.warm", 3, 613, 3, 0),
    ("token-swap.leg.buy", 3, 613, 3, 2),
    ("token-swap.quote.sell", 0, 0, 3, 0),
    ("token-swap.quote.sell.opened", 0, 0, 3, 0),
    ("token-swap.leg.sell.warm", 3, 613, 3, 0),
    ("token-swap.leg.sell", 3, 613, 3, 2),
    ("token-swap.row", 0, 0, 0, 0),
    ("token-swap.at_spot.buy", 0, 0, 3, 0),
    ("token-swap.small_trade_bound.buy", 0, 0, 3, 0),
    ("token-swap.at_spot.sell", 0, 0, 3, 0),
    ("token-swap.small_trade_bound.sell", 0, 0, 3, 0),
    ("token-swap.work_out", 0, 0, 3, 0),
    ("token-swap.quote.buy.worked", 0, 0, 0, 0),
    ("token-swap.at_spot.buy.worked", 0, 0, 0, 0),
    ("token-swap.small_trade_bound.buy.worked", 0, 0, 0, 0),
    ("token-swap.quote.sell.worked", 0, 0, 0, 0),
    ("token-swap.at_spot.sell.worked", 0, 0, 0, 0),
    ("token-swap.small_trade_bound.sell.worked", 0, 0, 0, 0),
    ("token-swap.shape.buy", 24, 6267, 31, 0),
    ("token-swap.build.buy", 20, 6645, 31, 0),
    ("token-swap.build.new-wallet", 20, 6645, 31, 2),
    ("token-swap.shape.sell", 29, 7022, 31, 0),
    ("token-swap.build.sell", 24, 6760, 31, 0),
    ("vault-liquid.open", 1, 552, 2, 3),
    ("vault-liquid.reopen", 1, 552, 1, 0),
    ("vault-liquid.reads", 1, 128, 0, 0),
    ("vault-liquid.quote.sell", 0, 0, 4, 0),
    ("vault-liquid.quote.sell.opened", 0, 0, 4, 0),
    ("vault-liquid.leg.sell.warm", 4, 927, 1, 0),
    ("vault-liquid.leg.sell", 4, 927, 1, 2),
    ("vault-liquid.row", 0, 0, 0, 0),
    ("vault-liquid.at_spot.sell", 0, 0, 4, 0),
    ("vault-liquid.work_out", 0, 0, 4, 0),
    ("vault-liquid.quote.sell.worked", 0, 0, 0, 0),
    ("vault-liquid.at_spot.sell.worked", 0, 0, 0, 0),
    ("vault-liquid.shape.sell", 25, 6601, 30, 0),
    ("vault-liquid.build.sell", 21, 6979, 30, 0),
    ("vault-liquid.build.new-wallet", 21, 6979, 30, 2),
    ("voltr.open", 1, 512, 2, 2),
    ("voltr.reopen", 1, 512, 1, 0),
    ("voltr.reads", 2, 288, 0, 0),
    ("voltr.quote.buy", 0, 0, 4, 0),
    ("voltr.quote.buy.opened", 0, 0, 4, 0),
    ("voltr.leg.buy.warm", 3, 716, 0, 0),
    ("voltr.leg.buy", 3, 716, 0, 2),
    ("voltr.quote.sell", 0, 0, 4, 0),
    ("voltr.quote.sell.opened", 0, 0, 4, 0),
    ("voltr.leg.sell.warm", 3, 716, 0, 0),
    ("voltr.leg.sell", 3, 716, 0, 2),
    ("voltr.row", 0, 0, 0, 0),
    ("voltr.at_spot.buy", 0, 0, 4, 0),
    ("voltr.at_spot.sell", 0, 0, 4, 0),
    ("voltr.work_out", 0, 0, 4, 0),
    ("voltr.quote.buy.worked", 0, 0, 0, 0),
    ("voltr.at_spot.buy.worked", 0, 0, 0, 0),
    ("voltr.quote.sell.worked", 0, 0, 0, 0),
    ("voltr.at_spot.sell.worked", 0, 0, 0, 0),
    ("voltr.shape.buy", 21, 5947, 28, 0),
    ("voltr.build.buy", 17, 6325, 28, 0),
    ("voltr.build.new-wallet", 17, 6325, 28, 2),
    ("voltr.shape.sell", 21, 5945, 26, 0),
    ("voltr.build.sell", 17, 6323, 26, 0),
    ("xorca.open", 1, 80, 1, 0),
    ("xorca.reopen", 1, 80, 1, 0),
    ("xorca.reads", 1, 64, 0, 0),
    ("xorca.quote.buy", 0, 0, 2, 0),
    ("xorca.quote.buy.opened", 0, 0, 2, 0),
    ("xorca.leg.buy.warm", 3, 537, 0, 0),
    ("xorca.leg.buy", 3, 537, 0, 2),
    ("xorca.row", 0, 0, 0, 0),
    ("xorca.at_spot.buy", 0, 0, 2, 0),
    ("xorca.work_out", 0, 0, 2, 0),
    ("xorca.quote.buy.worked", 0, 0, 0, 0),
    ("xorca.at_spot.buy.worked", 0, 0, 0, 0),
    ("xorca.shape.buy", 21, 5741, 19, 0),
    ("xorca.build.buy", 17, 6119, 19, 0),
    ("xorca.build.new-wallet", 17, 6119, 19, 2),
    ("tx.pumpfun.instructions", 13, 2078, 0, 1),
    ("tx.pumpfun.compile", 15, 3216, 0, 0),
    ("tx.pumpfun.budgets", 1, 1056, 0, 0),
    ("tx.pumpfun.v0", 6, 3993, 0, 0),
    ("tx.pumpfun.v1", 5, 3348, 0, 0),
    ("tx.pumpfun.base64", 1, 1032, 0, 0),
    ("build.pumpfun", 22, 8181, 4, 5),
    ("tx.raydium-clmm.instructions", 13, 2054, 0, 2),
    ("tx.raydium-clmm.compile", 14, 3225, 0, 0),
    ("tx.raydium-clmm.budgets", 1, 1024, 0, 0),
    ("tx.raydium-clmm.v0", 6, 4024, 0, 0),
    ("tx.raydium-clmm.v1", 5, 3379, 0, 0),
    ("tx.raydium-clmm.base64", 1, 1084, 0, 0),
    ("build.raydium-clmm", 19, 8123, 3, 4),
    ("tx.raydium-cpmm.instructions", 13, 1935, 0, 2),
    ("tx.raydium-cpmm.compile", 14, 2846, 0, 0),
    ("tx.raydium-cpmm.budgets", 1, 928, 0, 0),
    ("tx.raydium-cpmm.v0", 6, 3662, 0, 0),
    ("tx.raydium-cpmm.v1", 5, 3017, 0, 0),
    ("tx.raydium-cpmm.base64", 1, 888, 0, 0),
    ("build.raydium-cpmm", 17, 6751, 0, 4),
];

fn held(counts: &Counts) -> (u64, u64, u64, u64) {
    (
        counts.allocations,
        counts.bytes,
        counts.reads,
        counts.derivations,
    )
}

/// The operation named `name`.
fn op<'a>(ops: &'a mut [Op], name: &str) -> &'a mut Op {
    ops.iter_mut()
        .find(|op| op.name == name)
        .unwrap_or_else(|| panic!("no operation is named {name}"))
}

/// **Every operation costs what the table says**, and the table names
/// every operation and no other. Every difference is listed, not the
/// first one: a change that moves several numbers shows them together.
#[test]
fn every_call_allocates_reads_and_derives_what_is_held() {
    let mut ops = ops::all().unwrap();
    let mut wrong = Vec::new();
    for op in &mut ops {
        let (allocations, bytes, reads, derivations) = held(&op.counts());
        match HELD.iter().find(|row| row.0 == op.name) {
            Some(row)
                if (row.1, row.2, row.3, row.4) == (allocations, bytes, reads, derivations) => {}
            Some(row) => wrong.push(format!(
                "{}: {allocations} allocations of {bytes} bytes, {reads} reads, {derivations} \
                 derivations; held to {} of {}, {}, {} ({})",
                op.name, row.1, row.2, row.3, row.4, op.what
            )),
            None => wrong.push(format!(
                "not in the table: (\"{}\", {allocations}, {bytes}, {reads}, {derivations}),",
                op.name
            )),
        }
    }
    for row in HELD {
        if !ops.iter().any(|op| op.name == row.0) {
            wrong.push(format!("{}: in the table, and no such operation", row.0));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// A name is one operation: a budget or a row kept under it is nobody
/// else's.
#[test]
fn every_operation_has_a_name_of_its_own() {
    let ops = ops::all().unwrap();
    let mut names: Vec<&str> = ops.iter().map(|op| op.name.as_str()).collect();
    names.sort_unstable();
    let all = names.len();
    names.dedup();
    assert_eq!(names.len(), all);
    assert_eq!(all, HELD.len());
}

/// **A count is the call's, not the moment's**: counted again, and on a
/// list of operations built again, it is the same.
#[test]
fn a_count_is_the_same_every_time() {
    let mut first = ops::all().unwrap();
    let mut second = ops::all().unwrap();
    for (a, b) in first.iter_mut().zip(&mut second) {
        assert_eq!(a.name, b.name);
        let counts = a.counts();
        assert_eq!(a.counts(), counts, "{}: counted twice", a.name);
        assert_eq!(b.counts(), counts, "{}: built twice", b.name);
    }
}

/// **Every module of the workspace has its counts.** The modules are the
/// folders of `venues/` but `_template`, the module to copy; each is one the operations are made for, and has
/// every operation a module is measured on. A module added without them
/// fails here, and the failure says which file to edit; one removed
/// leaves no row behind.
#[test]
fn every_module_of_the_workspace_has_its_counts() {
    let venues = Path::new(env!("CARGO_MANIFEST_DIR")).join("../venues");
    let mut folders: Vec<String> = std::fs::read_dir(&venues)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.path().join("Cargo.toml").is_file())
        .map(|entry| entry.file_name().into_string().unwrap())
        .filter(|name| !name.starts_with('_'))
        .collect();
    folders.sort();
    assert!(folders.len() >= 2, "{folders:?}");
    let mut measured: Vec<&str> = ops::modules().iter().map(|module| module.name).collect();
    measured.sort_unstable();
    assert_eq!(
        measured, folders,
        "the modules that are measured, and the folders of venues/. A module is measured once it \
         is listed in `modules()` of perf/src/ops.rs (its folder's name, its `MODULE`, a recorded \
         case of conformance/cases) and is a dependency in perf/Cargo.toml; its rows then go \
         into `HELD` of perf/tests/counts.rs"
    );

    let ops = ops::all().unwrap();
    let mut missing = Vec::new();
    for folder in &folders {
        for what in ops::calls_of(folder, &MODULE_OPS) {
            let name = format!("{folder}.{what}");
            assert!(ops.iter().any(|op| op.name == name), "{name}: not measured");
            if !HELD.iter().any(|row| row.0 == name) {
                missing.push(name);
            }
        }
    }
    assert!(
        missing.is_empty(),
        "no row in `HELD` of perf/tests/counts.rs for: {}. The test \
         `every_call_allocates_reads_and_derives_what_is_held` prints each missing row as a \
         line to paste there",
        missing.join(", ")
    );
}

/// **A quote allocates nothing**, whatever its row says: on a pool that
/// is followed, on one just opened, on one opened again. Pricing the pool
/// a swap leaves behind hands back that pool, which is one allocation and
/// not a quote's.
#[test]
fn a_quote_allocates_nothing() {
    let mut quotes = 0;
    for op in &mut ops::all().unwrap() {
        if op.name.contains(".quote.") {
            quotes += 1;
            let counts = op.counts();
            assert_eq!((counts.allocations, counts.bytes), (0, 0), "{}", op.name);
        }
    }
    assert!(quotes >= 15, "{quotes} quotes were looked at");
}

/// **What an amount is worth at a pool's spot rate costs no more than its
/// quote**: the call allocates nothing and derives no address, and reads
/// no account the quote of the same amount and direction does not read,
/// on every module. Each account it reads, it reads no more times than
/// the quote does.
#[test]
fn a_spot_answer_costs_no_more_than_its_quote() {
    let mut ops = ops::all().unwrap();
    let mut looked_at = 0;
    for module in ops::modules() {
        for side in ops::ways(module.name) {
            let (spot, read) = op(&mut ops, &format!("{}.at_spot.{side}", module.name)).counted();
            assert_eq!(
                (spot.allocations, spot.bytes, spot.derivations),
                (0, 0, 0),
                "{}: {side}",
                module.name
            );
            let (quote, mut quote_read) =
                op(&mut ops, &format!("{}.quote.{side}", module.name)).counted();
            assert!(spot.reads <= quote.reads, "{}: {side}", module.name);
            for key in read {
                let at = quote_read.iter().position(|quoted| *quoted == key);
                let at = at.unwrap_or_else(|| {
                    panic!(
                        "{}: the spot answer of a {side} reads {key}, and its quote does not",
                        module.name
                    )
                });
                quote_read.swap_remove(at);
            }
            looked_at += 1;
        }
    }
    assert_eq!(looked_at, 56 * 2 - 3);
    // And on the kinds of pool a module's own case is not.
    for kind in ["product", "withheld"] {
        let (spot, read) = op(&mut ops, &format!("meteora-damm-v2.at_spot.{kind}")).counted();
        assert_eq!(
            (spot.allocations, spot.bytes, spot.derivations),
            (0, 0, 0),
            "{kind}"
        );
        let (quote, mut quote_read) =
            op(&mut ops, &format!("meteora-damm-v2.quote.{kind}")).counted();
        assert!(spot.reads <= quote.reads, "{kind}");
        for key in read {
            let at = quote_read.iter().position(|quoted| *quoted == key);
            let at = at.unwrap_or_else(|| {
                panic!("{kind}: the spot answer reads {key}, and its quote does not")
            });
            quote_read.swap_remove(at);
        }
    }
}

/// **A pool's small-trade bound costs no more than its spot answer**, on
/// every module that declares one (`ops::DECLARES_A_BOUND`): the call
/// allocates nothing, derives no address, and reads no account the spot
/// answer of the same amount does not read, and each no more times. A
/// bound worked beside the answer reads them once with it.
#[test]
fn a_bound_costs_no_more_than_its_spot_answer() {
    let mut ops = ops::all().unwrap();
    let mut looked_at = 0;
    for name in ops::DECLARES_A_BOUND {
        for side in ["buy", "sell"] {
            let (bound, read) = op(&mut ops, &format!("{name}.small_trade_bound.{side}")).counted();
            assert_eq!(
                (bound.allocations, bound.bytes, bound.derivations),
                (0, 0, 0),
                "{name}: {side}"
            );
            let (_, mut spot_read) = op(&mut ops, &format!("{name}.at_spot.{side}")).counted();
            for key in read {
                let at = spot_read.iter().position(|spot| *spot == key);
                let at = at.unwrap_or_else(|| {
                    panic!("{name}: the bound of a {side} reads {key} more than its spot answer")
                });
                spot_read.remove(at);
            }
            looked_at += 1;
        }
    }
    assert_eq!(looked_at, 30);
}

/// **A quote of a pool that is followed derives no address**: every quote
/// but the first of a pool just opened, on every module. The count is
/// `dad_token::pda`'s own, and the test first sees it move.
#[test]
fn a_quote_of_a_pool_that_is_followed_derives_nothing() {
    let mut ops = ops::all().unwrap();
    assert_eq!(op(&mut ops, "pda.find").counts().derivations, 1);
    assert_eq!(op(&mut ops, "pda.create").counts().derivations, 1);
    let mut quotes = 0;
    for op in &mut ops {
        if op.name.contains(".quote.") && !op.name.ends_with(".opened") {
            quotes += 1;
            assert_eq!(op.counts().derivations, 0, "{}", op.name);
        }
    }
    assert!(quotes >= 10, "{quotes} quotes were looked at");
}

/// **What a pool derived is derived once.** The first quote of a pool
/// just opened derives the address of each tick array it reads, once
/// each: as many addresses as arrays, counted on both sides. The same
/// quote again derives none, and neither does the first quote of the pool
/// opened again at a write, which reads the same accounts.
#[test]
fn a_walk_derives_each_array_once_and_a_pool_opened_again_none() {
    let chain = Chain::recorded("raydium-clmm-sol-usdc").unwrap();
    let arrays = |read: &[dad_venue::Address]| {
        read.iter()
            .filter(|key| {
                chain
                    .held(key)
                    .is_some_and(|account| TickArray::decode(&account.data).is_some())
            })
            .count() as u64
    };
    let mut ops = ops::all().unwrap();
    let (opened, read_opened) = op(&mut ops, "raydium-clmm.quote.1.opened").counted();
    assert!(arrays(&read_opened) >= 1);
    assert_eq!(opened.derivations, arrays(&read_opened));

    let (again, read_again) = op(&mut ops, "raydium-clmm.quote.1").counted();
    assert_eq!(again.derivations, 0);
    assert_eq!(read_again, read_opened);

    let (reopened, read_reopened) = op(&mut ops, "raydium-clmm.quote.1.reopened").counted();
    assert_eq!(reopened.derivations, 0);
    assert_eq!(read_reopened, read_opened);

    // Opening the pool again derives nothing either: its bitmap
    // extension's address came with it. Opening it from its account
    // derives that one.
    assert_eq!(op(&mut ops, "raydium-clmm.reopen").counts().derivations, 0);
    assert_eq!(op(&mut ops, "raydium-clmm.open").counts().derivations, 1);

    // The longest walk the case holds reads more than ten arrays, and
    // derives none of them once it has walked them.
    let (most, read_most) = op(&mut ops, "raydium-clmm.quote.most").counted();
    assert!(arrays(&read_most) > 10);
    assert_eq!(most.derivations, 0);
}

/// **A quote of a pool that is followed reads no place of its tick arrays
/// from their bytes**: its walks read what the pool worked out of them
/// when it was opened again, on every operation of a pool followed, a
/// walk of one turn to the longest the case holds, a buy and a sale. The
/// count is each module's own (`count::places_read`), and it moves: the
/// same walks of the pool as it was first opened, which worked nothing
/// out, read the bytes: 46 to 1,131 places of the dense pool's arrays,
/// one place of the Whirlpool's, whose price sits on a tick.
#[test]
fn a_quote_of_a_pool_that_is_followed_reads_no_place_of_its_arrays() {
    use dad_venue_orca_whirlpool::count::places_read as whirlpool;
    use dad_venue_raydium_clmm::count::places_read as clmm;
    let mut ops = ops::all().unwrap();
    let mut read = |name: &str| {
        let op = op(&mut ops, name);
        op.call();
        let before = clmm() + whirlpool();
        op.call();
        clmm() + whirlpool() - before
    };
    let mut seen = Vec::new();
    for name in [
        "raydium-clmm.quote.1",
        "raydium-clmm.quote.10",
        "raydium-clmm.quote.50",
        "raydium-clmm.quote.most",
        "orca-whirlpool.quote.buy",
        "orca-whirlpool.quote.sell",
    ] {
        seen.push((read(name), read(&format!("{name}.followed"))));
    }
    assert_eq!(
        seen,
        [(46, 0), (55, 0), (95, 0), (1_131, 0), (1, 0), (1, 0)]
    );
}

/// **A pool worked out reads nothing, allocates nothing and derives
/// nothing**: every quote, spot answer and small-trade bound of every
/// module's pool, on accounts that answer the moment it was worked out of.
/// The same calls on the pool that worked nothing out read what the table
/// says. And working a pool out derives nothing.
#[test]
fn a_pool_worked_out_reads_nothing() {
    let mut ops = ops::all().unwrap();
    let mut looked_at = 0;
    for op in &mut ops {
        if op.name.ends_with(".worked") {
            looked_at += 1;
            let counts = op.counts();
            assert_eq!(held(&counts), (0, 0, 0, 0), "{}", op.name);
        }
    }
    assert_eq!(looked_at, (56 * 2 - 3) * 2 + 30 + 2);
    let mut read = 0;
    for module in ops::modules() {
        for side in ops::ways(module.name) {
            let name = format!("{}.quote.{side}", module.name);
            read += u64::from(op(&mut ops, &name).counts().reads > 0);
        }
        let (counts, _) = op(&mut ops, &format!("{}.work_out", module.name)).counted();
        assert_eq!(counts.derivations, 0, "{}", module.name);
    }
    assert!(read >= 22, "{read} quotes read an account");
}

const DERIVES_ITS_LENDER: [&str; 2] = ["huma.shape.sell", "huma.build.sell"];

/// **A route on a pool that is followed derives no address**, on every
/// module and every kind of pool measured: its shape, as a search asks it
/// of a route it serves, and its build for a wallet the thread built
/// for. What a leg names of its pool is the pool's state's, and what it
/// names of its wallets (their token accounts, what a program keeps of a
/// wallet) the thread remembers. A build for a wallet the thread never
/// built for derives the wallet's addresses, each once: its row says how
/// many.
///
/// A withdrawal from a pool of credit derives one: the account it keeps of
/// a lender is of three seeds, the mode's among them, which is no key the thread
/// remembers an address by.
#[test]
fn a_route_on_a_pool_that_is_followed_derives_nothing() {
    let mut ops = ops::all().unwrap();
    let (mut shapes, mut builds) = (0, 0);
    for op in &mut ops {
        let followed = op.name.contains(".shape.")
            || (op.name.contains(".build.") && !op.name.ends_with(".new-wallet"));
        if followed {
            if op.name.contains(".shape.") {
                shapes += 1;
            } else {
                builds += 1;
            }
            let derived = u64::from(DERIVES_ITS_LENDER.contains(&op.name.as_str()));
            assert_eq!(op.counts().derivations, derived, "{}", op.name);
        }
    }
    // Each module's ways, three of them one way, and two more kinds of
    // curve.
    assert_eq!((shapes, builds), (111, 111));
}

/// **Opening a pool again never derives more than opening it**: a module
/// that carries its addresses over derives less, one that carries nothing
/// derives the same.
#[test]
fn a_pool_opened_again_derives_no_more_than_one_opened() {
    let mut ops = ops::all().unwrap();
    for module in ops::modules() {
        let open = op(&mut ops, &format!("{}.open", module.name)).counts();
        let reopen = op(&mut ops, &format!("{}.reopen", module.name)).counts();
        assert!(reopen.derivations <= open.derivations, "{}", module.name);
    }
}
