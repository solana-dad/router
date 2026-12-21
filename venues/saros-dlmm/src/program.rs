//! **Saros's liquidity-book program as the chain has it**: its address, the
//! seeds of the accounts a pair derives, the rewarder hook a pair may call,
//! and the discriminators of the instruction and the accounts this module
//! builds or reads. Each is hashed or derived again from its name in the
//! tests.

use dad_token::pda;
use dad_venue::Address;

/// The program.
pub const PROGRAM: Address = Address::from_str_const("1qbkdrr3z4ryLA7pZykqxvxWPoeifcVKo6ZG9CfkvVE");

/// The rewarder hook: the program a pair with a hook calls on each swap,
/// with the hook's own bin arrays. Every swap names it, a pair without a
/// hook too.
pub const HOOKS_PROGRAM: Address =
    Address::from_str_const("mdmavMvJpF4ZcLJNg6VSjuKVMiBo5uKwERTg1ZB9yUH");

/// The memo program a swap names.
pub const MEMO_PROGRAM: Address =
    Address::from_str_const("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");

/// The address the program logs its events through, a call into itself.
pub const EVENT_AUTHORITY: Address =
    Address::from_str_const("AQjz6RZK93SLjxfDGKL9nCYQNSjEbQSdETxwR63jXV8m");

/// The seeds of the program's addresses.
pub mod seed {
    /// Followed by the pair (or, under the hooks program, the hook) and
    /// the array's index as a u32, little-endian.
    pub const BIN_ARRAY: &[u8] = b"bin_array";
    /// Alone.
    pub const EVENT_AUTHORITY: &[u8] = b"__event_authority";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap`: an amount, the other side's limit, the direction and whether
    /// the amount is the input or the output.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
}

/// The first eight bytes of an account's data: `sha256("account:<Name>")`.
pub mod account {
    pub const PAIR: [u8; 8] = [85, 72, 49, 176, 182, 228, 141, 82];
    pub const BIN_ARRAY: [u8; 8] = [92, 142, 92, 220, 5, 148, 70, 181];
}

/// The address of the pair's bin array of index `index`.
pub fn bin_array(pair: &Address, index: u32) -> Option<Address> {
    pda::find(
        &[seed::BIN_ARRAY, pair.as_ref(), &index.to_le_bytes()],
        &PROGRAM,
    )
    .map(|(key, _)| key)
}

/// The address of the hook's bin array of index `index`, under the hooks
/// program: what a swap of a pair with a hook names after its own accounts.
pub fn hook_bin_array(hook: &Address, index: u32) -> Option<Address> {
    pda::find(
        &[seed::BIN_ARRAY, hook.as_ref(), &index.to_le_bytes()],
        &HOOKS_PROGRAM,
    )
    .map(|(key, _)| key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_eight(name: &str) -> [u8; 8] {
        dad_wire::pda::sha256v(&[name.as_bytes()])[..8]
            .try_into()
            .unwrap()
    }

    #[test]
    fn a_discriminator_is_the_hash_of_its_name() {
        for (name, bytes) in [
            ("global:swap", instruction::SWAP),
            ("account:Pair", account::PAIR),
            ("account:BinArray", account::BIN_ARRAY),
        ] {
            assert_eq!(first_eight(name), bytes, "{name}");
        }
    }

    #[test]
    fn the_event_authority_is_derived_from_its_seed() {
        assert_eq!(
            pda::find(&[seed::EVENT_AUTHORITY], &PROGRAM).unwrap().0,
            EVENT_AUTHORITY
        );
    }

    /// A pair of mainnet (SOL/USDC, step 100) and the array its active
    /// bin 8,388,382 sits in, as the chain has it.
    #[test]
    fn a_bin_array_is_derived_from_its_pair_and_index() {
        let pair = Address::from_str_const("8vZHTVMdYvcPFUoHBEbcFyfSKnjWtvbNgYpXg1aiC2uS");
        assert_eq!(
            bin_array(&pair, 8_388_382 / 256),
            Some(Address::from_str_const(
                "7BDscGN6dJD813XYu5Vu1K3uBpHuuq3Nfi1ZJBHZiwq6"
            ))
        );
        // The hook of USDC/USDT's pair, and its array of the same index.
        let hook = Address::from_str_const("9w5Qm6TuMX6vLTSDwDfEAnsmoZzPyGUuMpxdKMvAz7Nc");
        assert_eq!(
            hook_bin_array(&hook, 32_767),
            Some(Address::from_str_const(
                "Lwk5DQG4SKaeyDbynGykkgpuAmQr1T488Q6Effnukjf"
            ))
        );
        assert_ne!(
            bin_array(&pair, 1),
            hook_bin_array(&pair, 1),
            "under another program"
        );
    }
}
