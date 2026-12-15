//! What the router asks a feed for, and a reader's scan.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use dad_cells::Cell;
use dad_venue::Address;

/// The accounts of one owner whose bytes start with `prefix` and, where
/// given, are `len` long and carry the bytes `at` an offset (a mint's 32,
/// where a venue's pool keeps one; a token program's mark of a mint, one).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OwnerFilter {
    pub owner: Address,
    pub prefix: Vec<u8>,
    pub len: Option<u32>,
    pub at: Option<(u16, Vec<u8>)>,
}

impl OwnerFilter {
    /// Whether an account of `owner` with `data` is one of them.
    pub fn takes(&self, owner: &Address, data: &[u8]) -> bool {
        *owner == self.owner
            && data.starts_with(&self.prefix)
            && self
                .len
                .is_none_or(|len| usize::try_from(len).is_ok_and(|len| len == data.len()))
            && self.at.as_ref().is_none_or(|(at, bytes)| {
                let at = usize::from(*at);
                data.get(at..at + bytes.len()) == Some(bytes.as_slice())
            })
    }
}

/// What the router asks a feed for. It changes while the feed runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Want {
    /// Accounts by owner and bytes.
    pub owners: Vec<OwnerFilter>,
    /// Accounts by address.
    pub keys: Vec<Address>,
    /// Transactions that name one of these programs.
    pub programs: Vec<Address>,
}

impl Want {
    /// Whether a write of the account `key`, of `owner`, with `data`, is
    /// asked for.
    pub fn takes(&self, key: &Address, owner: &Address, data: &[u8]) -> bool {
        self.keys.contains(key) || self.owners.iter().any(|f| f.takes(owner, data))
    }

    /// Whether a transaction with `keys` is asked for.
    pub fn takes_transaction(&self, keys: &[Address]) -> bool {
        keys.iter().any(|k| self.programs.contains(k))
    }
}

/// **What a provider said of a subscription a feed sent it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Heard {
    /// Sent, and nothing heard after it yet: the provider may not have
    /// taken it.
    #[default]
    Sent,
    /// The provider sent something only this subscription, applied,
    /// makes it send: from then on it streams what the feed took.
    Answered,
    /// The source has no way to tell when a subscription is taken: who
    /// needs to be sure waits, and reads.
    Untold,
}

/// **What a feed took of a [`Want`]**: the accounts by address it
/// subscribed, after its own ranking and its provider's limits, and what
/// the provider said of it. A key of the want that is not among them is
/// streamed by nobody.
///
/// **A word carries its own numbers**, which the cell it is said into
/// gives it ([`WantCell::take`], [`WantCell::answered`]): who holds a
/// word knows which word it is and of which subscription, with no second
/// read that another word could come between.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Took {
    /// The number of the want it is of ([`WantCell::version`]); 0 while
    /// the feed took none.
    pub version: u64,
    /// The keys subscribed by address, in the order of the addresses.
    pub keys: Vec<Address>,
    pub heard: Heard,
    /// Which of the feed's words this is, from 1: [`WantCell::said`] as
    /// it is once the word is in the cell. 0 in a word no cell took.
    pub said: u64,
    /// Which of the feed's subscriptions this word is of, from 1: it
    /// grows with each subscription and not with a provider's answer,
    /// which is a word of the same subscription. Between two words whose
    /// numbers differ by more than one the feed sent a subscription that
    /// is neither's: a key both name may have been left out of it. 0 in
    /// a word no cell took.
    pub sent: u64,
}

impl Took {
    /// What a feed took of the want numbered `version`: `keys`, put in the
    /// order of the addresses, each once.
    pub fn new(version: u64, mut keys: Vec<Address>, heard: Heard) -> Took {
        keys.sort_unstable();
        keys.dedup();
        Took {
            version,
            keys,
            heard,
            said: 0,
            sent: 0,
        }
    }

    /// Whether `key` is subscribed.
    pub fn has(&self, key: &Address) -> bool {
        self.keys.binary_search(key).is_ok()
    }
}

/// The [`Want`] a feed follows, and a number that changes with it: a feed
/// reads the number cheaply and the want only when the number moved.
///
/// **The feed says in the same cell what it took** ([`WantCell::take`]):
/// at each subscription it sends, and again when its provider is heard
/// after it ([`WantCell::answered`]). A cell no feed wrote to says that
/// nothing was taken.
///
/// **The feed's word is read with no lock** ([`WantCell::took`],
/// [`WantCell::said`]): who judges a key on it at every quote waits for
/// nobody. The word is in the cell before its number moves, so a reader
/// that sees the number it knew reads the word it knew, or a newer one.
///
/// **The cell numbers the words and the subscriptions**
/// ([`Took::said`], [`Took::sent`]), each word under the lock it is said
/// under. A reader that holds two words knows from the words alone
/// whether a subscription was sent between them, however close together
/// the feed said them and whenever the reader looked: nothing asks a
/// feed to leave time between two subscriptions.
#[derive(Debug)]
pub struct WantCell {
    version: AtomicU64,
    want: Mutex<Arc<Want>>,
    said: AtomicU64,
    took: Cell<Took>,
    /// One word at a time: a feed's, and its provider's answer.
    saying: Mutex<()>,
}

impl WantCell {
    pub fn new(want: Want) -> WantCell {
        WantCell {
            version: AtomicU64::new(1),
            want: Mutex::new(Arc::new(want)),
            said: AtomicU64::new(0),
            took: Cell::new(None),
            saying: Mutex::new(()),
        }
    }

    /// **The feed's word**: what it took of a want, at each subscription
    /// it sends and before it sends it. The word is numbered here: one
    /// more word, one more subscription.
    pub fn take(&self, mut took: Took) {
        let _one = self.saying.lock().unwrap_or_else(PoisonError::into_inner);
        let (said, sent) = self.numbers();
        took.said = said + 1;
        took.sent = sent + 1;
        self.took.replace(Some(Arc::new(took)));
        self.said.fetch_add(1, Ordering::AcqRel);
    }

    /// **The feed's word**: the provider applied the subscription of the
    /// want numbered `version`: one more word, of the same subscription.
    /// Nothing where what it last took is of another want, or was
    /// answered already.
    pub fn answered(&self, version: u64) {
        let _one = self.saying.lock().unwrap_or_else(PoisonError::into_inner);
        let held = self.took();
        if held.version != version || held.heard == Heard::Answered {
            return;
        }
        self.took.replace(Some(Arc::new(Took {
            version,
            keys: held.keys.clone(),
            heard: Heard::Answered,
            said: held.said + 1,
            sent: held.sent,
        })));
        self.said.fetch_add(1, Ordering::AcqRel);
    }

    /// The numbers of the word in the cell; zeros where there is none.
    fn numbers(&self) -> (u64, u64) {
        self.took
            .with(|held| held.map_or((0, 0), |held| (held.said, held.sent)))
    }

    /// What the feed last said it took: read with no lock, and whole,
    /// whatever the feed says meanwhile.
    pub fn took(&self) -> Arc<Took> {
        self.took.load().unwrap_or_default()
    }

    /// How many times the feed said what it took: it grows with each word,
    /// read cheaply.
    pub fn said(&self) -> u64 {
        self.said.load(Ordering::Acquire)
    }

    /// The number of the want in the cell; it grows with each change.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// The want and its number.
    pub fn get(&self) -> (u64, Arc<Want>) {
        let want = self.want.lock().unwrap_or_else(PoisonError::into_inner);
        (self.version.load(Ordering::Acquire), want.clone())
    }

    /// Puts `want` in the cell; its number.
    pub fn set(&self, want: Want) -> u64 {
        let mut held = self.want.lock().unwrap_or_else(PoisonError::into_inner);
        *held = Arc::new(want);
        self.version.fetch_add(1, Ordering::AcqRel) + 1
    }
}

/// A program's accounts by their bytes, as a reader's scan asks for them:
/// of `program`, of `data_len` bytes where given, and holding at each
/// offset the bytes given.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ScanFilter {
    pub program: Address,
    pub data_len: Option<u32>,
    pub at: Vec<(u16, Vec<u8>)>,
}

impl ScanFilter {
    /// Whether an account of `owner` with `data` is one of them.
    pub fn takes(&self, owner: &Address, data: &[u8]) -> bool {
        *owner == self.program
            && self
                .data_len
                .is_none_or(|len| usize::try_from(len).is_ok_and(|len| len == data.len()))
            && self.at.iter().all(|(offset, bytes)| {
                let start = usize::from(*offset);
                data.get(start..start + bytes.len()) == Some(bytes.as_slice())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// **A cell no feed wrote to says nothing was taken**; a feed's word
    /// replaces the last, sorted, each key once; the provider's answer is
    /// of the want it names and of no other.
    #[test]
    fn a_feed_says_what_it_took_and_when_its_provider_answered() {
        let cell = WantCell::new(Want::default());
        assert_eq!(*cell.took(), Took::default());
        assert_eq!(cell.said(), 0);
        assert!(!cell.took().has(&key(1)));

        cell.take(Took::new(1, vec![key(3), key(1), key(3)], Heard::Sent));
        assert_eq!(cell.took().keys, [key(1), key(3)]);
        assert!(cell.took().has(&key(3)) && !cell.took().has(&key(2)));
        assert_eq!((cell.said(), cell.took().heard), (1, Heard::Sent));

        // An answer after another want's subscription says nothing of it.
        cell.answered(2);
        assert_eq!((cell.said(), cell.took().heard), (1, Heard::Sent));
        cell.answered(1);
        assert_eq!((cell.said(), cell.took().heard), (2, Heard::Answered));
        assert_eq!(cell.took().keys, [key(1), key(3)]);
        cell.answered(1);
        assert_eq!(cell.said(), 2, "said once");

        // The next subscription is not answered yet.
        cell.take(Took::new(2, vec![key(1)], Heard::Sent));
        assert_eq!((cell.took().version, cell.took().heard), (2, Heard::Sent));
        assert!(!cell.took().has(&key(3)));
    }

    /// **A word carries its own numbers**: which word of the feed it is,
    /// the cell's number once it is in, and of which subscription. A
    /// subscription is one more of both, whatever numbers the word came
    /// with; a provider's answer is one more word of the same
    /// subscription, and an answer that says nothing numbers nothing.
    #[test]
    fn a_word_carries_its_number_and_its_subscriptions() {
        let cell = WantCell::new(Want::default());
        let numbers = |cell: &WantCell| (cell.took().said, cell.took().sent);
        assert_eq!(numbers(&cell), (0, 0), "no word");

        let mut word = Took::new(1, vec![key(1)], Heard::Sent);
        assert_eq!((word.said, word.sent), (0, 0), "no cell took it");
        word.said = 40;
        word.sent = 40;
        cell.take(word);
        assert_eq!((numbers(&cell), cell.said()), ((1, 1), 1));
        cell.answered(1);
        assert_eq!((numbers(&cell), cell.said()), ((2, 1), 2));
        cell.answered(1);
        cell.answered(7);
        assert_eq!((numbers(&cell), cell.said()), ((2, 1), 2));

        // Two subscriptions with no answer between, then an answer.
        cell.take(Took::new(2, vec![key(1)], Heard::Sent));
        assert_eq!((numbers(&cell), cell.said()), ((3, 2), 3));
        cell.take(Took::new(2, vec![key(2)], Heard::Sent));
        assert_eq!((numbers(&cell), cell.said()), ((4, 3), 4));
        cell.answered(2);
        assert_eq!((numbers(&cell), cell.said()), ((5, 3), 5));
        assert_eq!(cell.took().keys, [key(2)]);
    }
}
