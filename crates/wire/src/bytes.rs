//! Little-endian reads that never panic: every access goes through `get`, and a
//! missing byte is `None`, never an index outside the slice.

#[inline(always)]
pub(crate) fn u8_at(d: &[u8], off: usize) -> Option<u8> {
    d.get(off).copied()
}

#[inline(always)]
pub(crate) fn array_at<const N: usize>(d: &[u8], off: usize) -> Option<[u8; N]> {
    let end = off.checked_add(N)?;
    let s = d.get(off..end)?;
    let mut out = [0u8; N];
    out.copy_from_slice(s);
    Some(out)
}

#[inline(always)]
pub(crate) fn ref_at<const N: usize>(d: &[u8], off: usize) -> Option<&[u8; N]> {
    let end = off.checked_add(N)?;
    d.get(off..end)?.try_into().ok()
}

#[inline(always)]
pub(crate) fn u16_at(d: &[u8], off: usize) -> Option<u16> {
    array_at(d, off).map(u16::from_le_bytes)
}

#[inline(always)]
pub(crate) fn u64_at(d: &[u8], off: usize) -> Option<u64> {
    array_at(d, off).map(u64::from_le_bytes)
}

#[inline(always)]
pub(crate) fn i64_at(d: &[u8], off: usize) -> Option<i64> {
    array_at(d, off).map(i64::from_le_bytes)
}

#[inline(always)]
pub(crate) fn u128_at(d: &[u8], off: usize) -> Option<u128> {
    array_at(d, off).map(u128::from_le_bytes)
}

/// Writes `src` at `off`; `false` if it does not fit (and then writes nothing).
#[inline(always)]
pub(crate) fn put(d: &mut [u8], off: usize, src: &[u8]) -> bool {
    let Some(end) = off.checked_add(src.len()) else {
        return false;
    };
    match d.get_mut(off..end) {
        Some(dst) => {
            dst.copy_from_slice(src);
            true
        }
        None => false,
    }
}
