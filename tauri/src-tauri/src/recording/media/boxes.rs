//! Box plumbing: building boxes into a buffer and walking them back out.

use std::io;

pub type Fourcc = [u8; 4];

pub fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

/// Big-endian appends.
pub trait Put {
    fn u16(&mut self, value: u16);
    fn u32(&mut self, value: u32);
    fn i32(&mut self, value: i32);
    fn u64(&mut self, value: u64);
    fn zeros(&mut self, count: usize);
}

impl Put for Vec<u8> {
    fn u16(&mut self, value: u16) {
        self.extend_from_slice(&value.to_be_bytes());
    }
    fn u32(&mut self, value: u32) {
        self.extend_from_slice(&value.to_be_bytes());
    }
    fn i32(&mut self, value: i32) {
        self.extend_from_slice(&value.to_be_bytes());
    }
    fn u64(&mut self, value: u64) {
        self.extend_from_slice(&value.to_be_bytes());
    }
    fn zeros(&mut self, count: usize) {
        self.resize(self.len() + count, 0);
    }
}

/// A box built in memory: size, type, then whatever `body` appends. Only for
/// boxes that fit in 32 bits; `mdat` goes through [`mdat_header`].
pub fn put_box(out: &mut Vec<u8>, kind: &Fourcc, body: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    out.u32(0);
    out.extend_from_slice(kind);
    body(out);
    let size = u32::try_from(out.len() - start).expect("an in-memory box is under 4 GB");
    out[start..start + 4].copy_from_slice(&size.to_be_bytes());
}

pub fn put_full_box(
    out: &mut Vec<u8>,
    kind: &Fourcc,
    version: u8,
    flags: u32,
    body: impl FnOnce(&mut Vec<u8>),
) {
    put_box(out, kind, |o| {
        o.push(version);
        o.extend_from_slice(&flags.to_be_bytes()[1..]);
        body(o);
    });
}

/// The `mdat` header for `payload` bytes of sample data: 8 bytes, or 16 with
/// the 64-bit size once the box no longer fits in 32 bits.
pub fn mdat_header(payload: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    match u32::try_from(payload + 8) {
        Ok(size) => {
            out.u32(size);
            out.extend_from_slice(b"mdat");
        }
        Err(_) => {
            out.u32(1);
            out.extend_from_slice(b"mdat");
            out.u64(payload + 16);
        }
    }
    out
}

/// `stco`, or `co64` when any chunk starts past 4 GB.
pub fn put_chunk_offsets(out: &mut Vec<u8>, offsets: &[u64]) {
    let wide = offsets.iter().any(|&o| o > u64::from(u32::MAX));
    let kind = if wide { b"co64" } else { b"stco" };
    put_full_box(out, kind, 0, 0, |o| {
        o.u32(offsets.len() as u32);
        for &offset in offsets {
            if wide {
                o.u64(offset);
            } else {
                o.u32(offset as u32);
            }
        }
    });
}

/// Big-endian reads over a byte slice. Every read fails on truncation.
pub struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn take(&mut self, count: usize) -> io::Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(count)
            .filter(|&end| end <= self.buf.len())
            .ok_or_else(|| invalid("box is shorter than its fields"))?;
        let bytes = &self.buf[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    pub fn skip(&mut self, count: usize) -> io::Result<()> {
        self.take(count).map(|_| ())
    }

    #[cfg(test)]
    pub fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_be_bytes(
            self.take(2)?.try_into().expect("2 bytes"),
        ))
    }

    pub fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_be_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }

    pub fn i32(&mut self) -> io::Result<i32> {
        Ok(i32::from_be_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }

    pub fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_be_bytes(
            self.take(8)?.try_into().expect("8 bytes"),
        ))
    }
}

/// A box found inside a buffer: its type and what follows the header.
#[derive(Clone, Copy)]
pub struct BoxRef<'a> {
    pub kind: Fourcc,
    pub body: &'a [u8],
}

/// The boxes laid end to end in `buf`.
pub fn children(buf: &[u8]) -> io::Result<Vec<BoxRef<'_>>> {
    let mut found = Vec::new();
    let mut pos = 0;
    while pos < buf.len() {
        let mut head = Cursor::new(&buf[pos..]);
        let size = head.u32()?;
        let kind: Fourcc = head.take(4)?.try_into().expect("4 bytes");
        let (header, size) = match size {
            0 => (8, buf.len() - pos),
            1 => (
                16,
                usize::try_from(head.u64()?).map_err(|_| invalid("box too large"))?,
            ),
            n => (8, n as usize),
        };
        if size < header || size > buf.len() - pos {
            return Err(invalid("box runs past its parent"));
        }
        found.push(BoxRef {
            kind,
            body: &buf[pos + header..pos + size],
        });
        pos += size;
    }
    Ok(found)
}

/// Every child of `buf` with this type.
pub fn all<'a>(buf: &'a [u8], kind: &Fourcc) -> io::Result<Vec<&'a [u8]>> {
    Ok(children(buf)?
        .into_iter()
        .filter(|b| &b.kind == kind)
        .map(|b| b.body)
        .collect())
}

/// The first child of `buf` with this type.
pub fn first<'a>(buf: &'a [u8], kind: &Fourcc) -> io::Result<Option<&'a [u8]>> {
    Ok(all(buf, kind)?.into_iter().next())
}

/// The box at the end of a chain of types, `[b"mdia", b"minf"]` and so on.
pub fn at<'a>(buf: &'a [u8], path: &[&Fourcc]) -> io::Result<Option<&'a [u8]>> {
    let mut current = buf;
    for kind in path {
        match first(current, kind)? {
            Some(body) => current = body,
            None => return Ok(None),
        }
    }
    Ok(Some(current))
}

/// Splits a full box's body into version, flags and the fields after them.
pub fn full(body: &[u8]) -> io::Result<(u8, u32, Cursor<'_>)> {
    let mut cursor = Cursor::new(body);
    let word = cursor.u32()?;
    Ok(((word >> 24) as u8, word & 0x00ff_ffff, cursor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mdat_header_goes_64_bit_when_the_box_passes_4_gb() {
        let small = mdat_header(1000);
        assert_eq!(small, [&1008u32.to_be_bytes()[..], b"mdat"].concat());

        let largest_small = u64::from(u32::MAX) - 8;
        assert_eq!(mdat_header(largest_small).len(), 8);

        let big = mdat_header(5_000_000_000);
        assert_eq!(&big[..8], [&1u32.to_be_bytes()[..], b"mdat"].concat());
        assert_eq!(big[8..], 5_000_000_016u64.to_be_bytes());
    }

    #[test]
    fn chunk_offsets_go_co64_when_any_offset_passes_4_gb() {
        let mut narrow = Vec::new();
        put_chunk_offsets(&mut narrow, &[40, u64::from(u32::MAX)]);
        assert_eq!(&narrow[4..8], b"stco");
        assert_eq!(narrow.len(), 16 + 2 * 4);

        let mut wide = Vec::new();
        put_chunk_offsets(&mut wide, &[40, 4_294_967_296]);
        assert_eq!(&wide[4..8], b"co64");
        assert_eq!(wide.len(), 16 + 2 * 8);
        assert_eq!(wide[wide.len() - 8..], 4_294_967_296u64.to_be_bytes());
    }

    #[test]
    fn children_read_large_and_to_end_sizes() {
        let mut buf = Vec::new();
        buf.u32(1);
        buf.extend_from_slice(b"free");
        buf.u64(19);
        buf.extend_from_slice(b"abc");
        buf.u32(0);
        buf.extend_from_slice(b"mdat");
        buf.extend_from_slice(b"rest");
        let found = children(&buf).unwrap();
        assert_eq!(found[0].body, b"abc");
        assert_eq!(&found[1].kind, b"mdat");
        assert_eq!(found[1].body, b"rest");
    }
}
