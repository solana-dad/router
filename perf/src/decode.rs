//! **What reading a transaction costs**: the walk of its calls and logs,
//! its transfers and balances, and the decoders a build lists, as
//! [`dad_decode::Decoders::decode`] does it on one warm
//! [`dad_decode::Scratch`].
//!
//! The protocol-free part is measured here on made-up transactions, of
//! made-up programs, of the shapes every swap has: a route whose venues
//! move tokens and log events, the same with no heights, transfers alone,
//! a transaction whose parts disagree, the swap of a program no decoder
//! reads beside a wallet's funding, and a sale split over a branch no
//! decoder reads. A module's decoder adds its rows
//! (`decode.<module>.<kind>`, one per kind of transaction it reads) in
//! its own package, on its recorded transactions.
//!
//! - **Warm** ([`ops`]): what reading one more transaction costs once
//!   the scratch has read one as large. It is held to 0 allocations:
//!   `perf/tests/decode.rs`.
//! - **Cold** (`decode.route.cold`): what a new scratch takes to read
//!   the route the first time, its lists growing to their sizes.
//!
//! [`decoders`] lists the decoders of the modules, each under its
//! folder, which the tool `names` prints for the gate and a test holds to
//! the folders of `venues/` that have a decoder.

use std::hint::black_box;

use dad_decode::walk::{
    ASSOCIATED_TOKEN_PROGRAM, COMPUTE_BUDGET_PROGRAM, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM,
    TOKEN_PROGRAM,
};
use dad_decode::{
    Address, CallAt, CallBuf, Cx, Decode, Decoders, FeeList, Header, Identity, Kind, Leg, Needs,
    Records, Scratch, Side, TokenBalance, TxBuf, Undecoded, View, EVENT_TAG,
};

use dad_venue::Accounts;

use crate::ops::Op;

/// A module's decoder, under its folder in `venues/`.
#[derive(Clone, Copy)]
pub struct Listed {
    pub folder: &'static str,
    pub decoder: &'static dyn Decode,
}

/// **The decoders of the modules**, one line each, added in the change
/// that adds a module's decoder.
pub fn decoders() -> Vec<Listed> {
    vec![
        Listed {
            folder: "omnipair",
            decoder: &dad_venue_omnipair::DECODER,
        },
        Listed {
            folder: "bonkswap",
            decoder: &dad_venue_bonkswap::DECODER,
        },
        Listed {
            folder: "dexlab",
            decoder: &dad_venue_dexlab::DECODER,
        },
        Listed {
            folder: "guacswap",
            decoder: &dad_venue_guacswap::DECODER,
        },
        Listed {
            folder: "orca-v1",
            decoder: &dad_venue_orca_v1::DECODER,
        },
        Listed {
            folder: "orca-v2",
            decoder: &dad_venue_orca_v2::DECODER,
        },
        Listed {
            folder: "penguin",
            decoder: &dad_venue_penguin::DECODER,
        },
        Listed {
            folder: "saros",
            decoder: &dad_venue_saros::DECODER,
        },
        Listed {
            folder: "saros-dlmm",
            decoder: &dad_venue_saros_dlmm::decode::DECODER,
        },
        Listed {
            folder: "stepn",
            decoder: &dad_venue_stepn::DECODER,
        },
        Listed {
            folder: "token-swap",
            decoder: &dad_venue_token_swap::DECODER,
        },
        Listed {
            folder: "pumpfun",
            decoder: &dad_venue_pumpfun::decode::DECODER,
        },
        Listed {
            folder: "pumpswap",
            decoder: &dad_venue_pumpswap::decode::DECODER,
        },
        Listed {
            folder: "meteora-damm-v2",
            decoder: &dad_venue_meteora_damm_v2::decode::DECODER,
        },
        Listed {
            folder: "raydium-cpmm",
            decoder: &dad_venue_raydium_cpmm::decode::DECODER,
        },
        Listed {
            folder: "meteora-dbc",
            decoder: &dad_venue_meteora_dbc::decode::DECODER,
        },
        Listed {
            folder: "orca-whirlpool",
            decoder: &dad_venue_orca_whirlpool::decode::DECODER,
        },
        Listed {
            folder: "moonit",
            decoder: &dad_venue_moonit::decode::DECODER,
        },
        Listed {
            folder: "raydium-v4",
            decoder: &dad_venue_raydium_v4::decode::DECODER,
        },
        Listed {
            folder: "meteora-dlmm",
            decoder: &dad_venue_meteora_dlmm::decode::DECODER,
        },
        Listed {
            folder: "raydium-clmm",
            decoder: &dad_venue_raydium_clmm::decode::DECODER,
        },
        Listed {
            folder: "heaven",
            decoder: &dad_venue_heaven::decode::DECODER,
        },
        Listed {
            folder: "meteora-damm-v1",
            decoder: &dad_venue_meteora_damm_v1::decode::DECODER,
        },
        Listed {
            folder: "raydium-launchlab",
            decoder: &dad_venue_raydium_launchlab::decode::DECODER,
        },
        Listed {
            folder: "aldrin",
            decoder: &dad_venue_aldrin::decode::DECODER,
        },
        Listed {
            folder: "scale-amm",
            decoder: &dad_venue_scale_amm::decode::DECODER,
        },
        Listed {
            folder: "byreal",
            decoder: &dad_venue_byreal::decode::DECODER,
        },
        Listed {
            folder: "crema",
            decoder: &dad_venue_crema::decode::DECODER,
        },
        Listed {
            folder: "pancakeswap",
            decoder: &dad_venue_pancakeswap::decode::DECODER,
        },
        Listed {
            folder: "stabble-clmm",
            decoder: &dad_venue_stabble_clmm::decode::DECODER,
        },
        Listed {
            folder: "dlmm-pro",
            decoder: &dad_venue_dlmm_pro::decode::DECODER,
        },
        Listed {
            folder: "boop-fun",
            decoder: &dad_venue_boop_fun::decode::DECODER,
        },
        Listed {
            folder: "memefun",
            decoder: &dad_venue_memefun::decode::DECODER,
        },
        Listed {
            folder: "metadao",
            decoder: &dad_venue_metadao::decode::DECODER,
        },
        Listed {
            folder: "trends",
            decoder: &dad_venue_trends::decode::DECODER,
        },
        Listed {
            folder: "virtuals",
            decoder: &dad_venue_virtuals::decode::DECODER,
        },
        Listed {
            folder: "rise",
            decoder: &dad_venue_rise::decode::DECODER,
        },
        Listed {
            folder: "sendfun-amm",
            decoder: &dad_venue_sendfun_amm::decode::DECODER,
        },
        Listed {
            folder: "sendfun-launchpad",
            decoder: &dad_venue_sendfun_launchpad::decode::DECODER,
        },
    ]
}

/// **A module's recorded transactions**, each its row's name, what it is,
/// and its file's hash. Cross-venue recordings live in the conformance corpus.
const RECORDED: [(&str, &str, &str, &str); 71] = [
    (
        "decode.pumpfun.buy",
        "a buy of the curve's newest instruction family, on SOL",
        "pumpfun",
        "c40509a68199d1f03a168a59dca46fbb136d2f0ecf21e3517ce598187a097873",
    ),
    (
        "decode.pumpfun.buy_first_layout",
        "a buy of the first instruction family, its fees paid apart",
        "pumpfun",
        "ee44f2270844931d89386386eac919a02a3ab0b9a58925ee07489b6ff19da86d",
    ),
    (
        "decode.pumpfun.sale_token_quoted",
        "a sale on a curve quoted in a token, routed on",
        "pumpfun",
        "97f4ff59dcf95e1bf2d4941349d391c16f9aa6d377df5740c3ef512306fbb97a",
    ),
    (
        "decode.pumpfun.create_and_buys",
        "a create and three wallets' buys",
        "pumpfun",
        "5c6ce91113736faa9500148664984535178b08d791ad4797644131567bb41982",
    ),
    (
        "decode.pumpfun.buy_past_the_curve",
        "a buy that empties its curve, its part past it, the curve complete",
        "pumpfun",
        "50919c1001049b9717345aa5e17468de670cc1dfc7c922d4999f8a7e18a774ef",
    ),
    (
        "decode.pumpfun.migrate",
        "a complete curve moved into its pool",
        "pumpfun",
        "edffb649ad621ce28cff45efee5f368e38d742b3452e5e778acb3eaaf62aefea",
    ),
    (
        "decode.pumpswap.buy",
        "a buy of the pool's second instruction family, on SOL",
        "pumpswap",
        "d2181f5292ab8138684e32cef2a7c9d03a0dc39a465f97119e7f71299c00f4ef",
    ),
    (
        "decode.pumpswap.sale_cashback",
        "a sale of a coin that pays cashback, under a route",
        "pumpswap",
        "8ce1adb8913d6e1a64477e4c27f9e5a9c8f4216c73ce4ea25419e2b5249e3c74",
    ),
    (
        "decode.pumpswap.hops",
        "a route through two pools in one instruction",
        "pumpswap",
        "c98ab3ef578acdf57ea00b5ae11fc0758a64621670ceb54f502584b9a6c96e3a",
    ),
    (
        "decode.pumpswap.boost",
        "a buy a buyback wallet pays, its coins burnt",
        "pumpswap",
        "20d3a3bc1670c836becb230156a3c3f6cefa2febed0b746bb64cd46fc4c31cc5",
    ),
    (
        "decode.pumpswap.deposit",
        "liquidity put into a pool",
        "pumpswap",
        "d46766e552ff189d4a08d90841cfcdde2ee3cbc2d4120cdcae224282025609a1",
    ),
    (
        "decode.meteora_damm_v2.swap",
        "a swap with its input pinned, SOL for a token",
        "meteora-damm-v2",
        "5a2a6a0c5de1b5be11588ed149f1e8c4883d1f30c8226f427627e9536c72c971",
    ),
    (
        "decode.meteora_damm_v2.referred",
        "a swap that pays a referrer into the trader's own account",
        "meteora-damm-v2",
        "1808822d063473814d7f0c60929cc3905f5443e214795ac31df315ccbc91d4b3",
    ),
    (
        "decode.meteora_damm_v2.withholding_route",
        "a route of two swaps through a mint that withholds a transfer fee",
        "meteora-damm-v2",
        "513da15ce5708b6b75f6bd23c4e4a00966a30a2b2b4bc649c76baf3c1e68f3fa",
    ),
    (
        "decode.meteora_damm_v2.zap",
        "liquidity put in, a swap, liquidity put in, on one pool",
        "meteora-damm-v2",
        "785842cdb3b26ff2d0a0a087fe2eb046e2ea40e8125f25fe1cdd2dba78e17ef5",
    ),
    (
        "decode.meteora_damm_v2.create",
        "a pool created",
        "meteora-damm-v2",
        "90e6a95322980a52b50cc16cffeacd666beb99adb36c7eb83a77ac5e7b42112b",
    ),
    (
        "decode.raydium-cpmm.buy",
        "a buy on a pool that takes its creator's fee from the input",
        "raydium-cpmm",
        "0c898d24c508c3184583484ae3ed698366f9447b869258f2422471303457750e",
    ),
    (
        "decode.raydium-cpmm.two_swaps",
        "two swaps on one pool, the first's reserves after it the second's event's",
        "raydium-cpmm",
        "41ae280b1a8d2d3a59607351ea6de87bcce260b728cf71a30ea168317c7b735a",
    ),
    (
        "decode.raydium-cpmm.beside_another_event",
        "a buy beside another program's swap, its event of the same first bytes",
        "raydium-cpmm",
        "03cabe77d4303142695e4e646a37ae3207b9025112d8ac7381b72bae79ba8b39",
    ),
    (
        "decode.raydium-cpmm.withdraw",
        "liquidity taken out of a pool, a mint withholding a fee",
        "raydium-cpmm",
        "226381e5efec15545d4a7e0d78df72fb9ed4b631369998160fdee5cd8fb739bd",
    ),
    (
        "decode.meteora_dbc.create_and_buys",
        "a curve made, and two wallets' buys of it",
        "meteora-dbc",
        "a7bd100525f44495d253671f39c2e371febc7ceabdef7541676c44fab6d7f352",
    ),
    (
        "decode.meteora_dbc.buy_completes",
        "a curve made, and its creator's buy that completes it",
        "meteora-dbc",
        "9d1868144b7e8a661daf12fa2d2212af34783e3563c10fdda50ac28b7c2188ae",
    ),
    (
        "decode.meteora_dbc.sale",
        "a sale of a coin under Token-2022",
        "meteora-dbc",
        "89a284fe42c2213ad610b65d38ea6ae39b314c16de01ba5f80d05da9f8adeb79",
    ),
    (
        "decode.meteora_dbc.hook_buy",
        "a routed buy on a curve whose coin calls a program on transfer",
        "meteora-dbc",
        "a4a97a32e05c75fd7efcc6e659ca28a142c845242ce046b1acc846b22695a1a3",
    ),
    (
        "decode.meteora_dbc.migrate",
        "a complete curve moved into a pool",
        "meteora-dbc",
        "7b806ea3e250ef62dc340617a68937e7a29cbe60005ef998b7868e92ae2ed6e9",
    ),
    (
        "decode.orca-whirlpool.swap",
        "a sale for SOL of the token program's instruction, top level",
        "orca-whirlpool",
        "20cc7e4b014926b0aaef23859ef9ea6f141e57edfad8c17db4075654139e7ce2",
    ),
    (
        "decode.orca-whirlpool.withholding_route",
        "a buy of a coin that withholds a fee on its transfers, under a route",
        "orca-whirlpool",
        "b7b49f704942184d7874f2cd7fd57c70cf90299a7d3e0e08ee75d4f4e6b6a410",
    ),
    (
        "decode.orca-whirlpool.two_hop",
        "a route through two pools in one instruction",
        "orca-whirlpool",
        "61cb3f9b9ae18aa7668fb0dd4e42966bcf69dc5b88c397fdfd92449a2557a9be",
    ),
    (
        "decode.orca-whirlpool.bot_position",
        "a position moved by a bot: liquidity out and in, a swap of nothing",
        "orca-whirlpool",
        "2f5c7843a1211801cb97795a0c5d861dcfb2c8899fb31236a71de38aa8732faf",
    ),
    (
        "decode.moonit.buy",
        "a buy on a curve, top level",
        "moonit",
        "54ef44277b6c31dc25de52b712a87f70d277c0dee7ee4c8c02b9b3cd4b911467",
    ),
    (
        "decode.moonit.sale",
        "a sale on a curve, top level",
        "moonit",
        "7c1809700f2246cd7d1b8ef43ccb3573605d607bdafca947cbaf74ab5e471cd7",
    ),
    (
        "decode.moonit.create_and_buy",
        "a coin created and its creator's buy",
        "moonit",
        "e7775bae4ef4e04a51340d26d7f5681c74e1bebfeb7c1bfc096576810ad75a4d",
    ),
    (
        "decode.raydium-v4.sale",
        "a sale of the first form, top level",
        "raydium-v4",
        "019cda46c951d5e79ff50e6e5549d588e765954ea6f850216b2949f69b791ba2",
    ),
    (
        "decode.raydium-v4.routed",
        "a sale of the second form, a router's call",
        "raydium-v4",
        "0670723988b6b4bededcef83781744ef1239e6ebb8dcb9d5f99ebeb1d0f94cf5",
    ),
    (
        "decode.raydium-v4.deposit",
        "liquidity put in",
        "raydium-v4",
        "b2f28662d229682ee4048cd1466b3c2e8981a3d6d4ba0c73ccab7068d9697884",
    ),
    (
        "decode.meteora-dlmm.swap",
        "a swap of a Token-2022 coin for USDC, its fee in the input",
        "meteora-dlmm",
        "0cff6d83563b2076c6211819cbce37dd26cd1a98e04e055f4870af7e3ccdcf1d",
    ),
    (
        "decode.meteora-dlmm.host_into_output",
        "a swap on a pair that takes its fee in Y, the host paid into the trader's account",
        "meteora-dlmm",
        "168080bfc61f120a8e39b23a6626e9e7d3f813d8d58bf326aef86c8a0e8eca90",
    ),
    (
        "decode.meteora-dlmm.withheld",
        "a swap whose output withholds a fee on its transfer",
        "meteora-dlmm",
        "9a3e00ec0f2b4c18ea7e3bfa8cd2b820f0b6057f76ca8418cd3fa75dcdc3045c",
    ),
    (
        "decode.raydium-clmm.swap",
        "a swap at the top level, its fee from the input",
        "raydium-clmm",
        "8d173f2eef505ac184a6f21469aaec6099dccd6e9e4bb3a7b95b9f25adae2b14",
    ),
    (
        "decode.raydium-clmm.withheld",
        "a sale of a coin that withholds a fee on its transfers",
        "raydium-clmm",
        "def075191ef386dbf1ebdd5dd88b36674483e197c154f13d86433f466f3688c2",
    ),
    (
        "decode.raydium-clmm.fee_on_output",
        "a swap on a pool that takes its fee from the output",
        "raydium-clmm",
        "6766c8e8de7591e7a04d6e1605c92d9ac6b198097b26fd0fe1e21b4700d1a98e",
    ),
    (
        "decode.raydium-clmm.two_swaps",
        "two swaps on one pool under an aggregator's route",
        "raydium-clmm",
        "43d7f43f49a01163ee0b5144d99b3b60fdaa47060b7cf99ffcc65c26dab4ce5f",
    ),
    (
        "decode.raydium-clmm.decrease",
        "liquidity taken out of a position, then the position closed",
        "raydium-clmm",
        "7d31a9de2e6259d01c024c2a5ea6d3a0bff982c3ec614e29d3c898df4f2f8598",
    ),
    (
        "decode.raydium-launchlab.buy",
        "a buy with SOL, top level",
        "raydium-launchlab",
        "88329419db3c22c667e110ce7ad0b9f82d62cf5508866c813be8552a3fd8449b",
    ),
    (
        "decode.raydium-launchlab.create_and_complete",
        "a curve made, and the buy that completes it",
        "raydium-launchlab",
        "a6b44ef7efb374348dc40acdd03b454e327a76aafe7a948e06760d2f3340432f",
    ),
    (
        "decode.raydium-launchlab.both_withheld",
        "a buy where both mints withhold",
        "raydium-launchlab",
        "dfb6a0597438ab4e50f0b1207207ff62e9551a59623c2e56f975ccc2da7f231c",
    ),
    (
        "decode.meteora-damm-v1.swap",
        "a swap, top level",
        "meteora-damm-v1",
        "8ee61ca5845ffd1639e636c4dde67acea2f854ba681da51caa7d8a5547c85459",
    ),
    (
        "decode.meteora-damm-v1.host",
        "a swap that pays a host, in a route",
        "meteora-damm-v1",
        "c8c35965f978df54c2f89f4cdd2dde9244f1d9a49b84475d8f1bcd4d415f00cd",
    ),
    (
        "decode.heaven.buy",
        "a buy in a route, the withheld part taken back",
        "heaven",
        "71e0eb772cc2ffc88d3ac84708a395ba0997e82b5525f5379a6db52681d45296",
    ),
    (
        "decode.heaven.pro_sale",
        "a Pro pool's sale, top level",
        "heaven",
        "2d06fa602233bcc8418d27b54cc9d5945395dd27697a2fc8bc85386e655ca27d",
    ),
    (
        "decode.heaven.create",
        "a pool created with its creator's buy",
        "heaven",
        "aeac1228f97f23770cbb6f3f7f6dcb0a79f4cb1dd7847ef3caa7bd4b4885fdd7",
    ),
    (
        "decode.boop-fun.first_buy",
        "a coin's first buy, top level",
        "boop-fun",
        "7d324df7feec31134b87eba2dfe2bf1e8fdc4e1465a238cb7786bdb3b4a16687",
    ),
    (
        "decode.boop-fun.routed_sale",
        "a sale in a route",
        "boop-fun",
        "e671799033e12fe0a6926bedad4f38503e1f08789595b5501ea8d72f99d71a1c",
    ),
    (
        "decode.boop-fun.create",
        "a coin created and its curve deployed",
        "boop-fun",
        "4d4581db9e81a7906b1f44e8d94255c46d9f8b8c1aa193295b119b7831395a8c",
    ),
    (
        "decode.memefun.buy",
        "a buy, top level",
        "memefun",
        "5fcee4aeeb4f2a7cc88b0f62f47cbc8a179732549831eec99de7d8bd04b0177e",
    ),
    (
        "decode.memefun.routed_sale",
        "a sale in a route",
        "memefun",
        "e4228924e3a606928a0d1b8acbec71e32139ded20b274df15608062b370c4f37",
    ),
    (
        "decode.memefun.create",
        "a coin created and its creator's buy",
        "memefun",
        "97557cd0248a98cc340d9e6d1df521cf3c3ead2f91e3e193699af7713e275c7c",
    ),
    (
        "decode.metadao.routed_swap",
        "a swap in a route, a proposal's markets traded in it",
        "metadao",
        "773ec4544577d72a502e3fb8545bd7dc2b1899acfca3dcac9371a00d6bfea823",
    ),
    (
        "decode.trends.sale",
        "a sale, top level",
        "trends",
        "f4702f914ce340edec9d8344b83e4ef0966b58b34c393224433381599ef070d8",
    ),
    (
        "decode.trends.routed_buy",
        "a buy in a route",
        "trends",
        "b14e17c05b82260bf71357a850005953b48377ea949a116938875c9ec6c91227",
    ),
    (
        "decode.trends.create",
        "a coin created and its creator's buy",
        "trends",
        "12cc6ca2bc0e3a965d2ab570031fdc6900202c005ff5a60105d60782336821c1",
    ),
    (
        "decode.virtuals.buy",
        "a buy, top level",
        "virtuals",
        "7515dd36b961e802d5535c10203f15653bfc9ee6bd361aed7a8f43c398bd3037",
    ),
    (
        "decode.virtuals.routed_sale",
        "a sale in a route",
        "virtuals",
        "07474575d0d875def88c7e65a5a7933942b05600fbcc023ab9cdc0d554237f34",
    ),
    (
        "decode.rise.buy",
        "a buy, top level",
        "rise",
        "5f535253f15d7323ffde86a238b2398ca8ded9d60b5388f079384af8baf9c7d1",
    ),
    (
        "decode.rise.sale",
        "a sale, top level",
        "rise",
        "7ffc4009b1aaf8989ebcec4edd30164a78f726c0775b3c21799eb2bedda268bb",
    ),
    (
        "decode.rise.routed_buy",
        "a buy in a route",
        "rise",
        "134fbb7c61c2e5fa61093989c8b78b22fa1abeea6bd1dfbe1c7fe8d0eb066872",
    ),
    (
        "decode.rise.routed_sale",
        "a sale in a route",
        "rise",
        "8f936e1b1d0daed95bac862b32dc3f34956a305ce0b9090b9f2213747119b75d",
    ),
    (
        "decode.sendfun-amm.buy",
        "a buy, top level",
        "sendfun-amm",
        "c49468c250f179e313047255767315f0f0a23f172f5aa91effde400543fc347e",
    ),
    (
        "decode.sendfun-amm.routed_sale",
        "a sale in a route",
        "sendfun-amm",
        "2eb5523271da87171e9f0f169242107a1d443ec239a81022cf526f88017fd8bc",
    ),
    (
        "decode.sendfun-launchpad.routed_buy",
        "a buy in a route",
        "sendfun-launchpad",
        "99153234607e827061b33882baffb46cfb4847f9811d2db9e68426f318598b83",
    ),
    (
        "decode.sendfun-launchpad.routed_sale",
        "a sale in a route",
        "sendfun-launchpad",
        "6546313465c50406a1cecf64318020aed2797f0a68ef8613f0a28298bc0659b1",
    ),
];

/// A recorded transaction of a module, read from its file.
fn recorded(folder: &str, name: &str) -> Result<TxBuf, String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let file = format!("{name}.dadtx");
    let local = root
        .join("../venues")
        .join(folder)
        .join("tests/data/tx")
        .join(&file);
    let path = if local.is_file() {
        local
    } else {
        root.join("../conformance/transactions")
            .join(folder)
            .join(file)
    };
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    TxBuf::named(name, &bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// **The modules' decoders**, as a build lists them, priced in SOL.
fn listed_decoders() -> Result<Decoders, String> {
    Decoders::new(decoders().into_iter().map(|l| l.decoder)).map_err(|e| e.to_string())
}

const fn made_up(n: u8) -> Address {
    Address::new_from_array([0x70 ^ n; 32])
}

const ROUTE_PROGRAM: Address = made_up(1);
const VENUE_PROGRAM: Address = made_up(2);

/// **A made-up route**: its legs are in the events it logs by calling
/// itself, `1` then the amounts in and out.
struct Route;

static ROUTE: Identity = Identity {
    name: "MadeUpRoute",
    label: "Made-up route",
    aliases: &[],
    programs: &[ROUTE_PROGRAM],
    kind: Kind::Aggregator,
    never_traders: &[],
};

fn word(d: &[u8], at: usize) -> Result<u64, Undecoded> {
    d.get(at..at + 8)
        .and_then(|b| b.try_into().ok())
        .map(u64::from_le_bytes)
        .ok_or(Undecoded::Layout)
}

fn leg(at: CallAt, program: Address, trader: Address, amounts: (u64, u64)) -> Leg {
    let side = |mint: u8, atoms: u64| Side {
        mint: made_up(mint),
        atoms,
        decimals: None,
        account: None,
    };
    Leg {
        at,
        program,
        pool: None,
        trader,
        input: side(20, amounts.0),
        output: side(21, amounts.1),
        fees: FeeList::new(),
        reserves_after: None,
        base: None,
    }
}

impl Decode for Route {
    fn identity(&self) -> &'static Identity {
        &ROUTE
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let trader = *cx.account(call, 0).ok_or(Undecoded::Layout)?;
        for (_, event) in cx.events(call) {
            out.leg(leg(
                call,
                ROUTE_PROGRAM,
                trader,
                (word(event, 8)?, word(event, 16)?),
            ));
        }
        Ok(())
    }
}

/// **A made-up venue**: its swap's amounts are the transfers it was for,
/// and it logs its reserves in a `Program data:` line.
struct Venue;

static VENUE: Identity = Identity {
    name: "MadeUpVenue",
    label: "Made-up venue",
    aliases: &[],
    programs: &[VENUE_PROGRAM],
    kind: Kind::Venue,
    never_traders: &[],
};

impl Decode for Venue {
    fn identity(&self) -> &'static Identity {
        &VENUE
    }

    fn needs(&self) -> Needs {
        Needs::LOGS | Needs::TOKENS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let mut moved = cx.transfers(call);
        let (Some(input), Some(output)) = (moved.next(), moved.next()) else {
            return Err(Undecoded::Unbalanced);
        };
        let trader = input.source_owner.ok_or(Undecoded::Unbalanced)?;
        let mut swap = leg(call, VENUE_PROGRAM, trader, (input.atoms, output.atoms));
        let data = cx.log_data(call).ok_or(Undecoded::Needs(Needs::LOGS))?;
        for payload in data {
            swap.reserves_after = Some([word(payload.bytes, 0)?, word(payload.bytes, 8)?]);
        }
        out.leg(swap);
        Ok(())
    }
}

// The keys of the route, by place.
const WALLET: u8 = 0;
const COMPUTE: u8 = 1;
const ATA: u8 = 2;
const SYSTEM: u8 = 3;
const TOKEN: u8 = 4;
const TOKEN_2022: u8 = 5;
const ROUTE_KEY: u8 = 6;
const VENUE_KEY: u8 = 7;
const WALLET_IN: u8 = 8;
const WALLET_OUT: u8 = 9;
const VAULT_IN: u8 = 10;
const VAULT_OUT: u8 = 11;
const MINT_IN: u8 = 12;
const MINT_OUT: u8 = 13;
const POOL: u8 = 14;
const KEYS: u8 = 15;

fn key(i: u8) -> Address {
    match i {
        COMPUTE => COMPUTE_BUDGET_PROGRAM,
        ATA => ASSOCIATED_TOKEN_PROGRAM,
        SYSTEM => SYSTEM_PROGRAM,
        TOKEN => TOKEN_PROGRAM,
        TOKEN_2022 => TOKEN_2022_PROGRAM,
        ROUTE_KEY => ROUTE_PROGRAM,
        VENUE_KEY => VENUE_PROGRAM,
        _ => made_up(0x40 + i),
    }
}

fn call(at: CallAt, height: u8, program: u8, accounts: &[u8], data: Vec<u8>) -> CallBuf {
    CallBuf {
        program,
        accounts: accounts.to_vec(),
        data,
        outer: at.outer,
        inner: at.inner,
        height: Some(height),
    }
}

fn amount(tag: u8, n: u64, decimals: Option<u8>) -> Vec<u8> {
    let mut d = vec![tag];
    d.extend_from_slice(&n.to_le_bytes());
    d.extend(decimals);
    d
}

fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        for k in 0..4 {
            out.push(if k <= chunk.len() {
                A[((n >> (18 - 6 * k)) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

/// **A swap through a route**: the compute budget, the output's account
/// opened, then the route, which calls the venue twice (each moving the
/// trader's input in and the output out, and logging its reserves) and
/// logs a leg for each by calling itself.
fn route() -> TxBuf {
    let mut calls = vec![
        call(
            CallAt::top(0),
            1,
            COMPUTE,
            &[],
            vec![2, 0x40, 0x0D, 0x03, 0],
        ),
        call(
            CallAt::top(1),
            1,
            ATA,
            &[WALLET, WALLET_OUT, WALLET, MINT_OUT, SYSTEM, TOKEN],
            vec![1],
        ),
        call(CallAt::inner(1, 0), 2, TOKEN, &[MINT_OUT], vec![21, 7, 0]),
        call(CallAt::inner(1, 1), 2, SYSTEM, &[WALLET, WALLET_OUT], {
            let mut d = 2u32.to_le_bytes().to_vec();
            d.extend_from_slice(&2_039_280u64.to_le_bytes());
            d
        }),
        call(
            CallAt::inner(1, 2),
            2,
            TOKEN,
            &[WALLET_OUT, MINT_OUT],
            vec![22],
        ),
        call(
            CallAt::top(2),
            1,
            ROUTE_KEY,
            &[WALLET, WALLET_IN, WALLET_OUT, VENUE_KEY, POOL],
            vec![9; 24],
        ),
    ];
    let mut inner = 0;
    let mut push = |calls: &mut Vec<CallBuf>, height, program, accounts: &[u8], data| {
        calls.push(call(
            CallAt::inner(2, inner),
            height,
            program,
            accounts,
            data,
        ));
        inner += 1;
    };
    for (amount_in, amount_out) in [(1_000_000, 2_000), (500_000, 990)] {
        push(&mut calls, 2, VENUE_KEY, &[WALLET, POOL], vec![3; 17]);
        push(
            &mut calls,
            3,
            TOKEN,
            &[WALLET_IN, MINT_IN, VAULT_IN, WALLET],
            amount(12, amount_in, Some(6)),
        );
        push(
            &mut calls,
            3,
            TOKEN_2022,
            &[VAULT_OUT, MINT_OUT, WALLET_OUT, POOL],
            amount(12, amount_out, Some(9)),
        );
        let mut event = EVENT_TAG.to_vec();
        event.extend_from_slice(&[5; 8]);
        event.extend_from_slice(&u64::to_le_bytes(amount_in));
        event.extend_from_slice(&u64::to_le_bytes(amount_out));
        push(&mut calls, 2, ROUTE_KEY, &[ROUTE_KEY], event);
    }
    let name = |i: u8| key(i).to_string();
    let reserves = base64(&[[7u8; 8], [8u8; 8]].concat());
    let mut logs = vec![
        format!("Program {} invoke [1]", name(COMPUTE)),
        format!("Program {} success", name(COMPUTE)),
        format!("Program {} invoke [1]", name(ATA)),
        "Program log: Create".to_string(),
    ];
    for (program, what) in [
        (TOKEN, "GetAccountDataSize"),
        (SYSTEM, ""),
        (TOKEN, "InitializeImmutableOwner"),
    ] {
        logs.push(format!("Program {} invoke [2]", name(program)));
        if !what.is_empty() {
            logs.push(format!("Program log: Instruction: {what}"));
        }
        logs.push(format!("Program {} success", name(program)));
    }
    logs.push(format!("Program {} success", name(ATA)));
    logs.push(format!("Program {} invoke [1]", name(ROUTE_KEY)));
    logs.push("Program log: Instruction: Route".to_string());
    for _ in 0..2 {
        logs.push(format!("Program {} invoke [2]", name(VENUE_KEY)));
        logs.push("Program log: Instruction: Swap".to_string());
        for program in [TOKEN, TOKEN_2022] {
            logs.push(format!("Program {} invoke [3]", name(program)));
            logs.push("Program log: Instruction: TransferChecked".to_string());
            logs.push(format!(
                "Program {} consumed 6200 of 180000 compute units",
                name(program)
            ));
            logs.push(format!("Program {} success", name(program)));
        }
        logs.push(format!("Program data: {reserves}"));
        logs.push(format!(
            "Program {} consumed 31000 of 190000 compute units",
            name(VENUE_KEY)
        ));
        logs.push(format!("Program {} success", name(VENUE_KEY)));
        logs.push(format!("Program {} invoke [2]", name(ROUTE_KEY)));
        logs.push(format!(
            "Program {} consumed 2000 of 150000 compute units",
            name(ROUTE_KEY)
        ));
        logs.push(format!("Program {} success", name(ROUTE_KEY)));
    }
    logs.push(format!(
        "Program {} consumed 88000 of 200000 compute units",
        name(ROUTE_KEY)
    ));
    logs.push(format!("Program {} success", name(ROUTE_KEY)));
    let balance = |account, mint, owner, before, after| TokenBalance {
        account,
        mint: key(mint),
        owner: Some(key(owner)),
        program: Some(TOKEN_PROGRAM),
        decimals: 6,
        before,
        after,
    };
    let lamports = |wallet: u64| -> Vec<u64> {
        (0..KEYS)
            .map(|i| match i {
                WALLET => wallet,
                WALLET_OUT => 0,
                _ => 1_000_000_000 + u64::from(i),
            })
            .collect()
    };
    let mut after = lamports(5_000_000_000 - 2_039_280 - 5_000);
    after[WALLET_OUT as usize] = 2_039_280;
    TxBuf {
        signature: [0x5A; 64],
        slot: 320_000_000,
        index: 12,
        block_time: Some(1_700_000_000),
        ok: true,
        fee: 5_000,
        compute_units: Some(132_000),
        keys: (0..KEYS).map(key).collect(),
        header: Header {
            signers: 1,
            readonly_signed: 0,
            readonly_unsigned: 9,
            loaded_writable: 0,
            loaded_readonly: 0,
        },
        calls,
        logs: Some(logs),
        lamports: Some((lamports(5_000_000_000), after)),
        tokens: Some(vec![
            balance(WALLET_IN, MINT_IN, WALLET, Some(1_500_000), Some(0)),
            balance(WALLET_OUT, MINT_OUT, WALLET, None, Some(2_990)),
            balance(VAULT_IN, MINT_IN, POOL, Some(9_000_000), Some(10_500_000)),
            balance(VAULT_OUT, MINT_OUT, POOL, Some(90_000), Some(87_010)),
        ]),
    }
}

/// The route with no heights, as a source that drops them gives it.
fn without_heights() -> TxBuf {
    let mut buf = route();
    for c in &mut buf.calls {
        if c.inner.is_some() {
            c.height = None;
        }
    }
    buf
}

/// Lamports and tokens sent by the signer, at the top level, and nothing
/// else: no decoder is handed a call.
fn transfers() -> TxBuf {
    let mut buf = route();
    let mut lamports = 2u32.to_le_bytes().to_vec();
    lamports.extend_from_slice(&1_000u64.to_le_bytes());
    buf.calls = vec![
        call(CallAt::top(0), 1, SYSTEM, &[WALLET, POOL], lamports),
        call(
            CallAt::top(1),
            1,
            TOKEN,
            &[WALLET_IN, VAULT_IN, WALLET],
            amount(3, 1_500_000, None),
        ),
    ];
    buf.logs = None;
    buf
}

/// **The swap of a program no decoder reads**, read from its moves (its
/// pool pays out before it takes in), and a wallet funded beside it.
fn unread_program() -> TxBuf {
    let mut buf = route();
    let (dark, fresh) = (buf.keys.len() as u8, buf.keys.len() as u8 + 1);
    buf.keys.extend([made_up(3), made_up(4)]);
    let mut lamports = 2u32.to_le_bytes().to_vec();
    lamports.extend_from_slice(&5_000_000u64.to_le_bytes());
    buf.calls = vec![
        call(CallAt::top(0), 1, dark, &[WALLET, POOL], vec![1]),
        call(
            CallAt::inner(0, 0),
            2,
            TOKEN_2022,
            &[VAULT_OUT, MINT_OUT, WALLET_OUT, POOL],
            amount(12, 2_990, Some(9)),
        ),
        call(
            CallAt::inner(0, 1),
            2,
            TOKEN,
            &[WALLET_IN, MINT_IN, VAULT_IN, WALLET],
            amount(12, 1_500_000, Some(6)),
        ),
        call(CallAt::top(1), 1, SYSTEM, &[WALLET, fresh], lamports),
    ];
    buf.logs = None;
    if let Some((before, after)) = &mut buf.lamports {
        before.extend([1_000_000_000, 0]);
        after.extend([1_000_000_000, 5_000_000]);
    }
    buf
}

/// **A sale split over the venue and a branch no decoder reads**: the
/// route's call moves the rest of the wallet's tokens and pays it at the
/// venue's rate, and logs no hop, so no leg says it.
fn split() -> TxBuf {
    let mut buf = route();
    let moves = |outer: u16, (input, output): (u64, u64)| {
        [
            call(
                CallAt::inner(outer, 0),
                2,
                TOKEN,
                &[WALLET_IN, MINT_IN, VAULT_IN, WALLET],
                amount(12, input, Some(6)),
            ),
            call(
                CallAt::inner(outer, 1),
                2,
                TOKEN_2022,
                &[VAULT_OUT, MINT_OUT, WALLET_OUT, POOL],
                amount(12, output, Some(9)),
            ),
        ]
    };
    buf.calls = vec![call(
        CallAt::top(0),
        1,
        VENUE_KEY,
        &[WALLET, POOL],
        vec![3; 17],
    )];
    buf.calls.extend(moves(0, (700_000, 7_000)));
    buf.calls.push(call(
        CallAt::top(1),
        1,
        ROUTE_KEY,
        &[WALLET, WALLET_IN, WALLET_OUT, VENUE_KEY, POOL],
        vec![9],
    ));
    buf.calls.extend(moves(1, (300_000, 3_000)));
    let name = |i: u8| key(i).to_string();
    let reserves = base64(&[[7u8; 8], [8u8; 8]].concat());
    let mut logs = Vec::new();
    for program in [VENUE_KEY, ROUTE_KEY] {
        logs.push(format!("Program {} invoke [1]", name(program)));
        for token in [TOKEN, TOKEN_2022] {
            logs.push(format!("Program {} invoke [2]", name(token)));
            logs.push(format!("Program {} success", name(token)));
        }
        if program == VENUE_KEY {
            logs.push(format!("Program data: {reserves}"));
        }
        logs.push(format!("Program {} success", name(program)));
    }
    buf.logs = Some(logs);
    // The balances in the mints the made-up venue's legs name.
    let balance = |account, mint: u8, owner, before, after| TokenBalance {
        account,
        mint: made_up(mint),
        owner: Some(key(owner)),
        program: Some(TOKEN_PROGRAM),
        decimals: 6,
        before,
        after,
    };
    buf.tokens = Some(vec![
        balance(WALLET_IN, 20, WALLET, Some(1_500_000), Some(500_000)),
        balance(WALLET_OUT, 21, WALLET, Some(0), Some(10_000)),
        balance(VAULT_IN, 20, POOL, Some(9_000_000), Some(10_000_000)),
        balance(VAULT_OUT, 21, POOL, Some(90_000), Some(80_000)),
    ]);
    buf
}

/// The route with a call out of order: read no further.
fn malformed() -> TxBuf {
    let mut buf = route();
    buf.calls.swap(6, 7);
    buf
}

/// **The decoders the route is read with**: the made-up route and venue.
fn made_up_decoders() -> Result<Decoders, String> {
    // Priced in SOL, then in the output mint of the made-up swaps: the
    // swap of a program no decoder reads is read only with a quote on
    // one side.
    static QUOTES: [Address; 2] = [WRAPPED_SOL, made_up(0x40 + MINT_OUT)];
    Decoders::new([&Route as &dyn Decode, &Venue])
        .map(|d| d.with_quotes(&QUOTES))
        .map_err(|e| e.to_string())
}

/// SPL Token's native mint.
const WRAPPED_SOL: Address = dad_decode::walk::NATIVE_MINT;

/// A transaction kept for as long as the process: a [`View`] borrows
/// it, and an operation reads it over and over.
fn kept(buf: TxBuf) -> &'static View<'static> {
    let buf: &'static TxBuf = Box::leak(Box::new(buf));
    Box::leak(Box::new(buf.view()))
}

/// **What each made-up transaction costs to read**, on a warm scratch,
/// and the route on a cold one.
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    for (name, what, buf) in [
        (
            "decode.route",
            "a route through two legs of a venue, with heights, logs, events and balances",
            route(),
        ),
        (
            "decode.route.without_heights",
            "the route, its inner calls without heights",
            without_heights(),
        ),
        (
            "decode.transfers",
            "lamports and tokens sent at the top level",
            transfers(),
        ),
        (
            "decode.malformed",
            "the route with a call out of order",
            malformed(),
        ),
        (
            "decode.unread_program",
            "the swap of a program no decoder reads, from its moves, and a wallet funded",
            unread_program(),
        ),
        (
            "decode.split",
            "a sale over the venue and a branch no decoder reads",
            split(),
        ),
    ] {
        let decoders = made_up_decoders()?;
        let view = kept(buf);
        let mut scratch = Scratch::default();
        ops.push(Op::new(name, what, move |_| {
            let tx = view.tx();
            black_box(decoders.decode(black_box(&tx), &mut scratch));
        }));
    }
    for (name, what, folder, file) in RECORDED {
        let decoders = listed_decoders()?;
        let view = kept(recorded(folder, file)?);
        let mut scratch = Scratch::default();
        ops.push(Op::new(name, what, move |_| {
            let tx = view.tx();
            black_box(decoders.decode(black_box(&tx), &mut scratch));
        }));
    }
    let decoders: &'static Decoders = Box::leak(Box::new(made_up_decoders()?));
    let view = kept(route());
    ops.push(Op::fresh(
        "decode.route.cold",
        "the route, on a scratch that has read nothing",
        move |_| {
            let mut scratch = Scratch::default();
            Box::new(move |_: &dyn Accounts| {
                let tx = view.tx();
                black_box(decoders.decode(black_box(&tx), &mut scratch));
            })
        },
    ));
    Ok(())
}

/// **Every operation of the decoder**, after those of
/// [`crate::router::all`] in the table of `micro`.
pub fn all() -> Result<Vec<Op>, String> {
    let mut list = Vec::new();
    ops(&mut list)?;
    Ok(list)
}

/// A leg as the route's proof compares it: its call, its two amounts and
/// the reserves after.
pub type ReadLeg = (CallAt, u64, u64, Option<[u64; 2]>);

/// **What the made-up decoders read of the route**: the legs the proofs
/// of the counts stand on, so that a count of a reading that read
/// nothing is not held.
pub fn route_reads() -> Result<Vec<ReadLeg>, String> {
    let decoders = made_up_decoders()?;
    let mut scratch = Scratch::default();
    let mut out = Vec::new();
    for buf in [route(), without_heights()] {
        let view = buf.view();
        let tx = view.tx();
        let d = decoders.decode(&tx, &mut scratch);
        if !d.undecoded().is_empty() {
            return Err(format!("undecoded: {:?}", d.undecoded()));
        }
        out.extend(
            d.legs()
                .iter()
                .map(|l| (l.at, l.input.atoms, l.output.atoms, l.reserves_after)),
        );
    }
    Ok(out)
}

/// A trade as the proofs of the counts compare it: its wallet, its base
/// and quote atoms, whether a branch was unread, and the funding
/// candidates beside it.
pub type ReadTrade = (Address, u64, u64, bool, usize);

/// **What the trades of the made-up transactions are**: the route, the
/// swap of a program no decoder reads, and the split sale, so that a count
/// of 0 is not that of trades that were never read.
pub fn trades_reads() -> Result<Vec<ReadTrade>, String> {
    let decoders = made_up_decoders()?;
    let mut scratch = Scratch::default();
    let mut out = Vec::new();
    for buf in [route(), unread_program(), split()] {
        let view = buf.view();
        let tx = view.tx();
        let d = decoders.decode(&tx, &mut scratch);
        let funded = d.funding().count();
        out.extend(d.trades().iter().map(|t| {
            (
                t.wallet,
                t.base.atoms,
                t.quote.atoms,
                t.unread.is_some(),
                funded,
            )
        }));
    }
    Ok(out)
}

/// **What the modules' decoders read of their recorded transactions**:
/// each row's legs and launch records, so that a count of 0 is not that of
/// a reading that read nothing.
pub fn recorded_reads() -> Result<Vec<(&'static str, usize, usize)>, String> {
    let decoders = listed_decoders()?;
    let mut scratch = Scratch::default();
    let mut out = Vec::new();
    for (name, _, folder, file) in RECORDED {
        let buf = recorded(folder, file)?;
        let view = buf.view();
        let tx = view.tx();
        let d = decoders.decode(&tx, &mut scratch);
        if !d.undecoded().is_empty() {
            return Err(format!("{name}: undecoded {:?}", d.undecoded()));
        }
        out.push((name, d.legs().len(), d.launches().len()));
    }
    Ok(out)
}
