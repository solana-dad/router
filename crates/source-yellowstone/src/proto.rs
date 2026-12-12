//! **The protobuf wire**, as far as the feed needs it: fields read in
//! place from a message's bytes, and fields written into a buffer.
//!
//! A message is a run of fields, each a key (its number and its wire
//! type, one varint) and a value: a varint, eight or four bytes, a
//! length and that many bytes, or a group (the old wire type of a
//! message, its fields between a start and an end of its number). A
//! field the reader does not know is skipped, as the published types
//! skip it, a group among them; a field it knows with another wire type,
//! a varint longer than ten bytes or past 64 bits, a length past the
//! end, a group that does not end at its own number, an end with no
//! group, and field number 0 do not read.
//!
//! A group is skipped with the groups nested in it to [`GROUPS_DEEP`]
//! (100) deep, wherever it is, and one nested deeper does not read. The
//! published types count that depth otherwise: with the messages the
//! group is inside, and only where a field sits in the deepest group.
//! So they refuse some frames of 98 to 100 nested groups that this
//! reads, and nothing else of a group is read differently. No type of
//! the protocol has a group, and no field of one is read: what a feed
//! pushes is the same either way.

/// What did not read, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable(pub &'static str);

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "a frame does not read: {}", self.0)
    }
}

impl std::error::Error for Unreadable {}

/// A field's value, as the wire carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
    /// A group, skipped: no field of the protocol is one.
    Group,
}

/// How deep groups nest, counted from the first, before a frame does
/// not read: 100 nested groups read, 101 do not.
pub const GROUPS_DEEP: u32 = 100;

/// The fields of one message, in their order.
#[derive(Debug, Clone)]
pub struct Fields<'a> {
    buf: &'a [u8],
    at: usize,
}

/// A varint at `*at` of `buf`, and `*at` moved past it.
pub fn varint(buf: &[u8], at: &mut usize) -> Result<u64, Unreadable> {
    let mut value = 0u64;
    for i in 0..10 {
        let Some(&b) = buf.get(*at) else {
            return Err(Unreadable("a varint runs past the end"));
        };
        *at += 1;
        // The tenth byte holds the 64th bit alone: more is past 64 bits,
        // which the published types refuse, as this does.
        if i == 9 && b > 1 {
            return Err(Unreadable("a varint past 64 bits"));
        }
        value |= u64::from(b & 0x7f) << (7 * i);
        if b < 0x80 {
            return Ok(value);
        }
    }
    Err(Unreadable("a varint longer than ten bytes"))
}

impl<'a> Fields<'a> {
    pub fn new(buf: &'a [u8]) -> Fields<'a> {
        Fields { buf, at: 0 }
    }

    /// The next field, its number and value; `None` at the end.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<(u32, Value<'a>)>, Unreadable> {
        if self.at >= self.buf.len() {
            return Ok(None);
        }
        let key = varint(self.buf, &mut self.at)?;
        let number = key >> 3;
        if number == 0 || number > u64::from(u32::MAX >> 3) {
            return Err(Unreadable("a field numbered 0 or past 2^29"));
        }
        let value = match key & 7 {
            0 => Value::Varint(varint(self.buf, &mut self.at)?),
            1 => Value::Fixed64(u64::from_le_bytes(
                self.take(8)?
                    .try_into()
                    .map_err(|_| Unreadable("eight bytes"))?,
            )),
            2 => {
                let len = varint(self.buf, &mut self.at)?;
                let len = usize::try_from(len).map_err(|_| Unreadable("a length past the end"))?;
                Value::Bytes(self.take(len)?)
            }
            5 => Value::Fixed32(u32::from_le_bytes(
                self.take(4)?
                    .try_into()
                    .map_err(|_| Unreadable("four bytes"))?,
            )),
            3 => {
                self.skip_group(number, 1)?;
                Value::Group
            }
            4 => return Err(Unreadable("the end of a group none began")),
            _ => return Err(Unreadable("a wire type that is none")),
        };
        Ok(Some((number as u32, value)))
    }

    /// Skips the fields of a group of `number`, to its end.
    fn skip_group(&mut self, number: u64, depth: u32) -> Result<(), Unreadable> {
        if depth > GROUPS_DEEP {
            return Err(Unreadable("groups nested past 100"));
        }
        loop {
            if self.at >= self.buf.len() {
                return Err(Unreadable("a group that does not end"));
            }
            let key = varint(self.buf, &mut self.at)?;
            let inner = key >> 3;
            if inner == 0 || inner > u64::from(u32::MAX >> 3) {
                return Err(Unreadable("a field numbered 0 or past 2^29"));
            }
            match key & 7 {
                0 => {
                    varint(self.buf, &mut self.at)?;
                }
                1 => {
                    self.take(8)?;
                }
                2 => {
                    let len = varint(self.buf, &mut self.at)?;
                    let len =
                        usize::try_from(len).map_err(|_| Unreadable("a length past the end"))?;
                    self.take(len)?;
                }
                3 => self.skip_group(inner, depth + 1)?,
                4 if inner == number => return Ok(()),
                4 => return Err(Unreadable("a group ended by another number")),
                5 => {
                    self.take(4)?;
                }
                _ => return Err(Unreadable("a wire type that is none")),
            }
        }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], Unreadable> {
        let end = self
            .at
            .checked_add(len)
            .filter(|end| *end <= self.buf.len())
            .ok_or(Unreadable("a length past the end"))?;
        let bytes = &self.buf[self.at..end];
        self.at = end;
        Ok(bytes)
    }
}

impl<'a> Value<'a> {
    /// A varint, of a field that is one: `uint64`, `bool`, an enum.
    pub fn u64(self) -> Result<u64, Unreadable> {
        match self {
            Value::Varint(v) => Ok(v),
            _ => Err(Unreadable("a number with another wire type")),
        }
    }

    /// A `uint32`: the low 32 bits of its varint, as the published types
    /// read it.
    pub fn u32(self) -> Result<u32, Unreadable> {
        self.u64().map(|v| v as u32)
    }

    /// An `int32` or an enum: the low 32 bits of its varint.
    pub fn i32(self) -> Result<i32, Unreadable> {
        self.u64().map(|v| v as i32)
    }

    /// An `int64`.
    pub fn i64(self) -> Result<i64, Unreadable> {
        self.u64().map(|v| v as i64)
    }

    pub fn bool(self) -> Result<bool, Unreadable> {
        self.u64().map(|v| v != 0)
    }

    /// Bytes, a string or a message.
    pub fn bytes(self) -> Result<&'a [u8], Unreadable> {
        match self {
            Value::Bytes(b) => Ok(b),
            _ => Err(Unreadable("bytes with another wire type")),
        }
    }

    /// A string, which is UTF-8 or does not read.
    pub fn str(self) -> Result<&'a str, Unreadable> {
        std::str::from_utf8(self.bytes()?).map_err(|_| Unreadable("a string that is not UTF-8"))
    }
}

/// How many fields of each of `numbers` the message `buf` has, read to
/// its end once: what lists are sized with before they are filled.
pub fn count<const N: usize>(buf: &[u8], numbers: [u32; N]) -> Result<[usize; N], Unreadable> {
    let mut fields = Fields::new(buf);
    let mut n = [0; N];
    while let Some((at, _)) = fields.next()? {
        for (c, number) in n.iter_mut().zip(numbers) {
            *c += usize::from(at == number);
        }
    }
    Ok(n)
}

/// A message being written: fields appended to a buffer.
#[derive(Debug, Default)]
pub struct Out {
    pub buf: Vec<u8>,
}

/// `v` as a varint, appended to `buf`.
pub fn put_varint(buf: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        buf.push((v as u8) | 0x80);
        v >>= 7;
    }
    buf.push(v as u8);
}

impl Out {
    pub fn new() -> Out {
        Out::default()
    }

    fn key(&mut self, number: u32, wire: u8) {
        put_varint(&mut self.buf, (u64::from(number) << 3) | u64::from(wire));
    }

    /// A varint field, written even when it is 0: a field with presence.
    pub fn varint(&mut self, number: u32, v: u64) {
        self.key(number, 0);
        put_varint(&mut self.buf, v);
    }

    /// A length-delimited field: bytes, a string or a message.
    pub fn bytes(&mut self, number: u32, b: &[u8]) {
        self.key(number, 2);
        put_varint(&mut self.buf, b.len() as u64);
        self.buf.extend_from_slice(b);
    }

    /// A message field, written by `f` into a buffer of its own.
    pub fn message(&mut self, number: u32, f: impl FnOnce(&mut Out)) {
        let mut inner = Out::new();
        f(&mut inner);
        self.bytes(number, &inner.buf);
    }
}
