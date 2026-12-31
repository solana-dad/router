//! **A token program's `Batch`, opened** into the instructions it carries
//! (p-token, tag 255): what the crate reads of a token instruction it reads
//! of one in a batch too.

use crate::tx::{Call, Tx};
use crate::walk::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};

/// p-token's `Batch`: the instructions it carries one after the other,
/// each as a `u8` count of its accounts, a `u8` length of its data, then
/// the data; its accounts are theirs in the same order. A batch inside a
/// batch is refused.
const BATCH: u8 = 255;

/// **A call as it ran**, with a token program's `Batch` opened into the
/// instructions it carries: each at its batch's place, `sub` its place in
/// the batch (0 for a call in none).
#[derive(Clone, Copy)]
pub(crate) struct Op<'c> {
    pub call: Call<'c>,
    pub sub: u16,
}

/// `call`, or the instructions it carries where it is a token program's
/// `Batch`. A batch the program would refuse opens as far as it reads, and
/// [`Open::refused`] says so after.
pub(crate) fn open<'c>(tx: &Tx<'c>, call: &Call<'c>) -> Open<'c> {
    let batch = tx
        .key(call.program)
        .is_some_and(|p| *p == TOKEN_PROGRAM || *p == TOKEN_2022_PROGRAM)
        && call.data.first() == Some(&BATCH);
    Open {
        call: *call,
        rest: batch.then(|| call.data.get(1..).unwrap_or_default()),
        sub: 0,
        done: false,
    }
}

/// The instructions of one call ([`open`]).
pub(crate) struct Open<'c> {
    /// The call; of a batch, with the accounts not yet taken.
    call: Call<'c>,
    /// A batch's bytes not yet read; `None` for a call that is none.
    rest: Option<&'c [u8]>,
    sub: u16,
    done: bool,
}

impl Open<'_> {
    /// Whether the call is a batch the program would refuse, once every
    /// instruction was taken: one that carries none, or whose bytes or
    /// accounts end before an instruction does.
    pub fn refused(&self) -> bool {
        self.rest.is_some_and(|r| self.sub == 0 || !r.is_empty())
    }
}

impl<'c> Iterator for Open<'c> {
    type Item = Op<'c>;

    fn next(&mut self) -> Option<Op<'c>> {
        let Some(bytes) = self.rest else {
            let first = !std::mem::replace(&mut self.done, true);
            return first.then_some(Op {
                call: self.call,
                sub: 0,
            });
        };
        let [n, len, rest @ ..] = bytes else {
            return None;
        };
        let (data, rest) = rest.split_at_checked(usize::from(*len))?;
        let (accounts, others) = self.call.accounts.split_at_checked(usize::from(*n))?;
        if matches!(data.first(), None | Some(&BATCH)) {
            return None;
        }
        let op = Op {
            call: Call {
                accounts,
                data,
                ..self.call
            },
            sub: self.sub,
        };
        self.call.accounts = others;
        self.rest = Some(rest);
        self.sub = self.sub.saturating_add(1);
        Some(op)
    }
}
