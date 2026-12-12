//! **A row**: an account as the store holds it, 88 bytes, in a shard's
//! chunks ([`crate::slab`]), where it never moves.

use std::sync::Arc;

use dad_venue::Address;

use crate::api::{Class, Origin, UnitId};
use crate::parts::data_bytes;

/// What a row holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    /// No key: the place is on its shard's free list.
    Free,
    /// Wanted, not written yet: not held to a reader.
    Awaiting,
    /// Not on chain at the row's slot.
    Absent,
    /// The account's bytes, owner and lamports.
    Present,
}

/// **A row**, laid out as the comments say: 88 bytes.
#[repr(C)]
#[derive(Debug, Default)]
pub(crate) struct Row {
    /// 0: the account's address.
    pub key: Address,
    /// 32: its bytes; `None` for a row free, awaiting bytes or absent.
    pub data: Option<Arc<[u8]>>,
    /// 48: the slot what it holds is of.
    pub slot: u64,
    /// 56: its owner, by its number in the owners' table
    /// ([`crate::owners`]).
    pub owner: u16,
    /// 58: what [`Flags`] says.
    pub flags: Flags,
    /// 60: the one unit that wants it, where one alone does; where more
    /// do, the XOR of their numbers ([`crate::fresh`]); else
    /// [`UnitId::NONE`].
    pub unit: u32,
    /// 64: the stream's order of the write it holds, or, for a balance
    /// put into it ([`Flags::PLACED`]), the balance's place in its slot.
    pub order: u64,
    /// 72: its lamports.
    pub lamports: u64,
    /// 80: while the row is free, the next free place + 1 (0: none);
    /// while it is a unit's own, the next of the unit's own rows
    /// ([`crate::fresh`]).
    pub filed: u32,
    /// 84: how many units want it.
    pub tenants: u32,
}

const _: () = assert!(std::mem::size_of::<Row>() == 88);

/// **A row's flags**: what it holds, where it came from, and what it is to
/// the units that want it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Flags(u16);

impl Flags {
    const STATE: u16 = 0b11;
    const ORIGIN_AT: u16 = 2;
    const ORIGIN: u16 = 0b11 << Self::ORIGIN_AT;
    /// An image a balance made: not the account's whole bytes.
    pub const PARTIAL: u16 = 1 << 4;
    /// A watched input: never forgotten, never filled from a file.
    pub const PINNED: u16 = 1 << 5;
    /// A unit asked for it.
    pub const WANTED: u16 = 1 << 6;
    const CLASS_AT: u16 = 7;
    const CLASS: u16 = 0b11 << Self::CLASS_AT;
    /// `order` is the place in its slot of the last balance put into it.
    pub const PLACED: u16 = 1 << 9;

    pub fn state(self) -> State {
        match self.0 & Self::STATE {
            0 => State::Free,
            1 => State::Awaiting,
            2 => State::Absent,
            _ => State::Present,
        }
    }

    pub fn set_state(&mut self, state: State) {
        let bits = match state {
            State::Free => 0,
            State::Awaiting => 1,
            State::Absent => 2,
            State::Present => 3,
        };
        self.0 = self.0 & !Self::STATE | bits;
    }

    pub fn origin(self) -> Origin {
        match (self.0 & Self::ORIGIN) >> Self::ORIGIN_AT {
            0 => Origin::Feed,
            1 => Origin::Read,
            2 => Origin::Balance,
            _ => Origin::Snapshot,
        }
    }

    pub fn set_origin(&mut self, origin: Origin) {
        let bits = match origin {
            Origin::Feed => 0,
            Origin::Read => 1,
            Origin::Balance => 2,
            Origin::Snapshot => 3,
        };
        self.0 = self.0 & !Self::ORIGIN | bits << Self::ORIGIN_AT;
    }

    pub fn class(self) -> Class {
        match (self.0 & Self::CLASS) >> Self::CLASS_AT {
            0 => Class::Own,
            1 => Class::Far,
            _ => Class::Shared,
        }
    }

    pub fn set_class(&mut self, class: Class) {
        let bits = match class {
            Class::Own | Class::State => 0,
            Class::Far => 1,
            Class::Shared => 2,
        };
        self.0 = self.0 & !Self::CLASS | bits << Self::CLASS_AT;
    }

    pub fn has(self, flag: u16) -> bool {
        self.0 & flag != 0
    }

    pub fn set(&mut self, flag: u16, on: bool) {
        if on {
            self.0 |= flag;
        } else {
            self.0 &= !flag;
        }
    }
}

impl Row {
    /// What its bytes are counted at in the ledger: what the allocator
    /// holds for them ([`data_bytes`]), or nothing.
    pub fn data_len(&self) -> u64 {
        self.data.as_ref().map_or(0, |data| data_bytes(data.len()))
    }

    pub fn state(&self) -> State {
        self.flags.state()
    }

    /// A free row of no key, its place on the free list before `next`.
    pub fn free(next: u32) -> Row {
        Row {
            unit: UnitId::NONE.0,
            filed: next,
            ..Row::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layout the design draws: each field at its offset.
    #[test]
    fn a_row_is_88_bytes_each_field_where_the_page_says() {
        use std::mem::offset_of;
        assert_eq!(
            [
                offset_of!(Row, key),
                offset_of!(Row, data),
                offset_of!(Row, slot),
                offset_of!(Row, owner),
                offset_of!(Row, flags),
                offset_of!(Row, unit),
                offset_of!(Row, order),
                offset_of!(Row, lamports),
                offset_of!(Row, filed),
                offset_of!(Row, tenants),
            ],
            [0, 32, 48, 56, 58, 60, 64, 72, 80, 84]
        );
        assert_eq!(std::mem::size_of::<Row>(), 88);
    }

    #[test]
    fn each_flag_keeps_to_its_bits() {
        let mut f = Flags::default();
        assert_eq!(
            (f.state(), f.origin(), f.class()),
            (State::Free, Origin::Feed, Class::Own)
        );
        for state in [State::Awaiting, State::Absent, State::Present] {
            for origin in [Origin::Read, Origin::Balance, Origin::Snapshot] {
                for class in [Class::Far, Class::Shared, Class::Own] {
                    f.set_state(state);
                    f.set_origin(origin);
                    f.set_class(class);
                    f.set(Flags::PINNED, true);
                    assert_eq!((f.state(), f.origin(), f.class()), (state, origin, class));
                    assert!(f.has(Flags::PINNED) && !f.has(Flags::PARTIAL));
                }
            }
        }
        f.set(Flags::PINNED, false);
        assert!(!f.has(Flags::PINNED));
    }
}
