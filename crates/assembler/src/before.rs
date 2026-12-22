//! **What runs before the swap**: the token accounts the legs need, each
//! once, created if missing; what each venue asks run first; then one wrap
//! of native SOL into the wallet's wrapped account, where the route starts
//! from wrapped SOL and the request asks for the wrap.
//!
//! A split's two routes each add theirs, the first route's first, and the
//! wrap comes once, after both, for the sum of what they take. A wrapped SOL
//! account a leg's venue syncs as it pays it is synced after the creations,
//! where the swap goes through the `swap` program ([`Prelude::sync`]).
//!
//! The creations go leg by leg: the account the leg takes from, then the one it pays into
//! (the trader's, or the recipient's on the last leg), each where its side
//! is a token account and not the trader's own lamports; then any other
//! account of the trader's or the recipient's a leg names; the fee's
//! account; then every other account a leg names, in the leg's order. A
//! leg's source and destination are created also where its module does
//! not list them.
//!
//! **A token account is created unless the request knows it exists.**
//! What is known of the wallet's accounts comes from this request alone
//! ([`crate::WalletFacts`]): an account said to be there gets no
//! instruction, as the contract asks of a leg's
//! [`dad_venue::Leg::token_accounts`]. Any other gets the associated token
//! program's idempotent creation, which costs nothing where the account
//! turned up meanwhile; the compute limit counts each one by what it will
//! meet ([`dad_tx::budget::Creation`]): made where the request read the
//! address empty, and otherwise at the most a creation burns, which also
//! covers lamports sent to the address and a copy behind the chain.

use dad_tx::budget::Creation;
use dad_tx::ix;
use dad_venue::{Address, Instruction, TokenAccount};

use crate::route::Made;
use crate::{Declined, Fact, WalletFacts};
use dad_token::pda::Atas;

/// **The instructions before the swap**, and what the compute limit is
/// told of each creation among them.
#[derive(Debug, Default)]
pub(crate) struct Prelude {
    pub instructions: Vec<Instruction>,
    pub creations: Vec<Creation>,
    /// Every token account looked at, created or known to be there.
    seen: Vec<Address>,
    /// The token accounts this transaction creates, and whether the
    /// request read their address empty.
    pub made: Vec<(Address, bool)>,
    /// Every creation's state was read in this request.
    pub known: bool,
    /// A shape's: every account it creates counts as one the request
    /// read empty, for the closes after the route ([`crate::after`]),
    /// while its creation is declared by what is known of it. The most a
    /// request makes of the transaction on both counts.
    most: bool,
}

impl Prelude {
    /// The prelude of a build; `shaping`, of a shape.
    pub fn new(shaping: bool) -> Prelude {
        Prelude {
            known: true,
            most: shaping,
            ..Prelude::default()
        }
    }

    /// The account created if missing, once, by `payer`, unless the
    /// request knows it is there.
    pub fn create(
        &mut self,
        payer: &Address,
        account: &TokenAccount,
        wallet: &dyn WalletFacts,
        addresses: &mut Atas,
    ) -> Result<(), Declined> {
        if self.seen.contains(&account.address) {
            return Ok(());
        }
        self.seen.push(account.address);
        let fact = wallet.fact(&account.address);
        if fact == Fact::Exists {
            return Ok(());
        }
        // Nothing held: the instruction comes with the most a creation
        // burns, and its bump.
        let no_address = Declined::Wire("a token account of a leg has no address");
        let at = addresses
            .ata(&account.owner, &account.token_program, &account.mint)
            .ok_or(no_address.clone())?;
        let (instruction, most) = ix::create_associated_account_at(
            payer,
            &account.owner,
            &account.mint,
            &account.token_program,
            at,
            &(),
        )
        .ok_or(no_address)?;
        if instruction.accounts.get(1).map(|meta| meta.pubkey) != Some(account.address) {
            return Err(Declined::Wire(
                "a token account of a leg is not its owner's associated account",
            ));
        }
        let creation = match fact {
            Fact::Absent => Creation::Made {
                bump: most.bump(),
                token_program: account.token_program,
            },
            _ => most,
        };
        self.known &= matches!(fact, Fact::Absent | Fact::Lamports(_));
        self.instructions.push(instruction);
        self.creations.push(creation);
        self.made
            .push((account.address, fact == Fact::Absent || self.most));
        Ok(())
    }

    /// Whether this transaction creates `account` where the request read
    /// it empty.
    pub fn makes_from_nothing(&self, account: &Address) -> bool {
        self.made.contains(&(*account, true))
    }

    /// An instruction a venue asks run first, once.
    pub fn first(&mut self, instruction: &Instruction) {
        if !self.instructions.contains(instruction) {
            self.instructions.push(instruction.clone());
        }
    }

    /// **The wrapped SOL accounts a leg's program syncs as it pays them**
    /// ([`dad_venue::Pool::syncs_output`]), each synced ahead of the swap,
    /// once: the `swap` program then takes the account with the rent
    /// reserve the leg leaves on it. One the request read as not there is
    /// made in this transaction, at today's reserve, and needs none.
    pub fn sync(&mut self, legs: &[Made<'_>], wallet: &dyn WalletFacts) {
        for made in legs {
            let account = &made.leg.destination;
            if made.planned.pool.syncs_output(&made.req.output)
                && !made.native_out()
                && wallet.fact(account) != Fact::Absent
            {
                let sync = ix::sync_native(&made.leg.output_token_program, account);
                if !self.instructions.contains(&sync) {
                    self.instructions.push(sync);
                }
            }
        }
    }

    /// `lamports` of native SOL wrapped into the wrapped-SOL account
    /// `account` of `owner`, who signs.
    pub fn wrap(
        &mut self,
        owner: &Address,
        account: &Address,
        token_program: &Address,
        lamports: u64,
    ) {
        self.instructions
            .push(ix::transfer(owner, account, lamports));
        self.instructions
            .push(ix::sync_native(token_program, account));
    }
}

impl Prelude {
    /// **The prelude of a route's legs**, after what is there: the
    /// creations in the order the module page says, then each leg's own
    /// first instructions, once each. A split's second route adds only
    /// what its first did not.
    pub fn route(
        &mut self,
        legs: &[Made<'_>],
        payer: &Address,
        recipient: &Address,
        fee: Option<&TokenAccount>,
        wallet: &dyn WalletFacts,
        addresses: &mut Atas,
    ) -> Result<(), Declined> {
        let trader = legs.first().map(|made| made.req.trader);
        let theirs =
            |account: &TokenAccount| Some(account.owner) == trader || account.owner == *recipient;
        for made in legs {
            if !made.native_in() {
                self.create(payer, &source_of(made), wallet, addresses)?;
            }
            if !made.native_out() {
                self.create(payer, &destination_of(made), wallet, addresses)?;
            }
        }
        for made in legs {
            for account in made.leg.token_accounts.iter().filter(|a| theirs(a)) {
                self.create(payer, account, wallet, addresses)?;
            }
        }
        if let Some(account) = fee {
            self.create(payer, account, wallet, addresses)?;
        }
        for made in legs {
            for account in made.leg.token_accounts.iter().filter(|a| !theirs(a)) {
                self.create(payer, account, wallet, addresses)?;
            }
        }
        for made in legs {
            for instruction in &made.leg.before {
                self.first(instruction);
            }
        }
        Ok(())
    }
}

/// The token account a leg takes from: the trader's, of its input.
fn source_of(made: &Made<'_>) -> TokenAccount {
    TokenAccount {
        address: made.leg.source,
        owner: made.req.trader,
        mint: made.req.input,
        token_program: made.leg.input_token_program,
    }
}

/// The token account a leg pays into: its recipient's, of its output.
fn destination_of(made: &Made<'_>) -> TokenAccount {
    TokenAccount {
        address: made.leg.destination,
        owner: made.req.recipient,
        mint: made.req.output,
        token_program: made.leg.output_token_program,
    }
}
