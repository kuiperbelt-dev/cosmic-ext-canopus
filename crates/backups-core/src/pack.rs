//! Reads borg's file entries: MessagePack maps with byte strings, one after the other.

use sha2::{Digest, Sha256};

/// Why bytes could not be read as an entry.
#[derive(Debug, PartialEq, Eq)]
pub enum Bad {
    /// The bytes end inside the entry.
    Short,
    /// Not an entry.
    Wrong,
}

type R<T> = Result<T, Bad>;

/// One file entry, borrowed from the bytes it was read from.
#[derive(Debug)]
pub struct Item<'a> {
    /// The whole entry, as borg wrote it.
    pub raw: &'a [u8],
    pub path: &'a [u8],
    /// What a symlink points to, or the first name of a hard-linked file.
    pub source: Option<&'a [u8]>,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub user: &'a [u8],
    pub group: &'a [u8],
    /// Nanoseconds since 1970.
    pub mtime: i64,
    pub size: Option<u64>,
    /// Ids of the pieces of the contents, 32 bytes each. `None` when the entry has no list.
    pub chunks: Option<Vec<u8>>,
    /// Bytes in the pieces.
    pub chunk_bytes: u64,
    /// The first of several names of one file.
    pub hard_link_first: bool,
    /// `borg check --repair` replaced lost pieces with zeros.
    pub damaged: bool,
    /// A piece of a file that an interrupted backup left; not a real entry.
    pub part: bool,
    /// Stands for access lists, extended attributes, flags and the device number; empty when there are none.
    pub extra: Vec<u8>,
}

struct Cursor<'a> {
    buf: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self.at.checked_add(n).ok_or(Bad::Wrong)?;
        let out = self.buf.get(self.at..end).ok_or(Bad::Short)?;
        self.at = end;
        Ok(out)
    }

    fn byte(&mut self) -> R<u8> {
        Ok(self.take(1)?[0])
    }

    fn uint(&mut self, bytes: usize) -> R<u64> {
        Ok(self
            .take(bytes)?
            .iter()
            .fold(0, |n, b| n << 8 | u64::from(*b)))
    }

    fn map(&mut self) -> R<usize> {
        match self.byte()? {
            b @ 0x80..=0x8f => Ok(usize::from(b & 0x0f)),
            0xde => Ok(self.uint(2)? as usize),
            0xdf => Ok(self.uint(4)? as usize),
            _ => Err(Bad::Wrong),
        }
    }

    fn array(&mut self) -> R<usize> {
        match self.byte()? {
            b @ 0x90..=0x9f => Ok(usize::from(b & 0x0f)),
            0xdc => Ok(self.uint(2)? as usize),
            0xdd => Ok(self.uint(4)? as usize),
            _ => Err(Bad::Wrong),
        }
    }

    fn peek(&self) -> R<u8> {
        self.buf.get(self.at).copied().ok_or(Bad::Short)
    }

    /// A byte string; empty for nil, which borg writes for an unknown user or group.
    fn bytes(&mut self) -> R<&'a [u8]> {
        let len = match self.byte()? {
            b @ 0xa0..=0xbf => usize::from(b & 0x1f),
            0xc0 => 0,
            0xc4 | 0xd9 => self.uint(1)? as usize,
            0xc5 | 0xda => self.uint(2)? as usize,
            0xc6 | 0xdb => self.uint(4)? as usize,
            _ => return Err(Bad::Wrong),
        };
        self.take(len)
    }

    /// A whole number. Borg writes one that needs more than 64 bits as little-endian bytes.
    fn int(&mut self) -> R<i64> {
        Ok(match self.byte()? {
            b @ 0x00..=0x7f => i64::from(b),
            b @ 0xe0..=0xff => i64::from(b as i8),
            0xcc => self.uint(1)? as i64,
            0xcd => self.uint(2)? as i64,
            0xce => self.uint(4)? as i64,
            0xcf => i64::try_from(self.uint(8)?).unwrap_or(i64::MAX),
            0xd0 => i64::from(self.uint(1)? as i8),
            0xd1 => i64::from(self.uint(2)? as i16),
            0xd2 => i64::from(self.uint(4)? as i32),
            0xd3 => self.uint(8)? as i64,
            _ => {
                self.at -= 1;
                let b = self.bytes()?;
                let negative = b.last().is_some_and(|b| b & 0x80 != 0);
                let mut whole = [if negative { 0xff } else { 0 }; 16];
                if b.len() > 16 {
                    return Err(Bad::Wrong);
                }
                whole[..b.len()].copy_from_slice(b);
                i128::from_le_bytes(whole).clamp(i64::MIN.into(), i64::MAX.into()) as i64
            }
        })
    }

    fn truth(&mut self) -> R<bool> {
        match self.byte()? {
            0xc2 => Ok(false),
            0xc3 => Ok(true),
            _ => Err(Bad::Wrong),
        }
    }

    /// Passes over one value of any kind and returns its bytes.
    fn skip(&mut self) -> R<&'a [u8]> {
        let start = self.at;
        let mut left = 1usize;
        while left > 0 {
            left -= 1;
            match self.peek()? {
                0x80..=0x8f | 0xde | 0xdf => {
                    left = left.checked_add(self.map()? * 2).ok_or(Bad::Wrong)?
                }
                0x90..=0x9f | 0xdc | 0xdd => {
                    left = left.checked_add(self.array()?).ok_or(Bad::Wrong)?
                }
                0xc0..=0xc3 => self.at += 1,
                0xa0..=0xbf | 0xc4..=0xc6 | 0xd9..=0xdb => drop(self.bytes()?),
                0xca => drop(self.take(5)?),
                0xcb => drop(self.take(9)?),
                0xc7..=0xc9 | 0xd4..=0xd8 => return Err(Bad::Wrong),
                _ => drop(self.int()?),
            }
        }
        Ok(&self.buf[start..self.at])
    }
}

/// Reads the entry at the start of `buf`; its length is that of `raw`.
pub fn item(buf: &[u8]) -> R<Item<'_>> {
    let mut c = Cursor { buf, at: 0 };
    // Finding the end first keeps a cut-off entry from being half read.
    let raw = c.skip()?;
    let mut c = Cursor { buf: raw, at: 0 };
    let mut item = Item {
        raw,
        path: b"",
        source: None,
        mode: 0,
        uid: 0,
        gid: 0,
        user: b"",
        group: b"",
        mtime: 0,
        size: None,
        chunks: None,
        chunk_bytes: 0,
        hard_link_first: false,
        damaged: false,
        part: false,
        extra: Vec::new(),
    };
    let mut extra: Option<Sha256> = None;
    let mut mode = None;
    for _ in 0..c.map()? {
        let key = c.bytes()?;
        match key {
            b"path" => item.path = c.bytes()?,
            b"source" => item.source = Some(c.bytes()?),
            b"mode" => mode = Some(c.int()? as u32),
            b"uid" => item.uid = c.int()? as u32,
            b"gid" => item.gid = c.int()? as u32,
            b"user" => item.user = c.bytes()?,
            b"group" => item.group = c.bytes()?,
            b"mtime" => item.mtime = c.int()?,
            b"size" => item.size = Some(c.int()? as u64),
            b"hardlink_master" => item.hard_link_first = c.truth()?,
            b"chunks_healthy" => {
                c.skip()?;
                item.damaged = true;
            }
            b"part" => {
                c.skip()?;
                item.part = true;
            }
            b"chunks" => {
                let n = c.array()?;
                let mut ids = Vec::with_capacity(n.min(1 << 20) * 32);
                for _ in 0..n {
                    let fields = c.array()?;
                    if fields < 2 {
                        return Err(Bad::Wrong);
                    }
                    let id = c.bytes()?;
                    if id.len() != 32 {
                        return Err(Bad::Wrong);
                    }
                    ids.extend_from_slice(id);
                    item.chunk_bytes += c.int()? as u64;
                    for _ in 2..fields {
                        c.skip()?;
                    }
                }
                item.chunks = Some(ids);
            }
            b"atime" | b"ctime" | b"birthtime" => drop(c.skip()?),
            // An empty map of attributes is the same as none.
            _ => {
                let value = c.skip()?;
                if value != [0x80] {
                    let hash = extra.get_or_insert_with(Sha256::new);
                    hash.update(key);
                    hash.update([0]);
                    hash.update(value);
                }
            }
        }
    }
    item.mode = mode.ok_or(Bad::Wrong)?;
    if let Some(hash) = extra {
        item.extra = hash.finalize()[..16].to_vec();
    }
    Ok(item)
}

/// What a file carries besides its contents that a person can see and use.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Attributes {
    /// The extended attributes of the `user` namespace, with their values.
    pub user: Vec<(Vec<u8>, Vec<u8>)>,
    /// The access list and, of a folder, the one for what is made in it, as borg writes them: a line per entry, such as
    /// `user:ada:rw-:1000`. Empty without one.
    pub access: Vec<u8>,
    pub default: Vec<u8>,
}

/// Those of a whole entry.
pub(crate) fn attributes(raw: &[u8]) -> R<Attributes> {
    let mut c = Cursor { buf: raw, at: 0 };
    let mut out = Attributes::default();
    for _ in 0..c.map()? {
        match c.bytes()? {
            b"xattrs" => {
                for _ in 0..c.map()? {
                    let (name, value) = (c.bytes()?, c.bytes()?);
                    if name.starts_with(b"user.") {
                        out.user.push((name.to_vec(), value.to_vec()));
                    }
                }
            }
            b"acl_access" => out.access = c.bytes()?.to_vec(),
            b"acl_default" => out.default = c.bytes()?.to_vec(),
            _ => drop(c.skip()?),
        }
    }
    Ok(out)
}

/// The number of bytes in each piece of the contents, from a whole entry.
pub fn piece_sizes(raw: &[u8]) -> R<Vec<u64>> {
    let mut c = Cursor { buf: raw, at: 0 };
    let mut sizes = Vec::new();
    for _ in 0..c.map()? {
        if c.bytes()? != b"chunks" {
            c.skip()?;
            continue;
        }
        for _ in 0..c.array()? {
            let fields = c.array()?;
            if fields < 2 {
                return Err(Bad::Wrong);
            }
            c.skip()?;
            sizes.push(c.int()? as u64);
            for _ in 2..fields {
                c.skip()?;
            }
        }
    }
    Ok(sizes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `{path: "a", mode: 0o100644, mtime: 5, size: 3, chunks: [[32 * "x", 3, 9]], uid: 1000, user: nil}`, by hand.
    fn sample() -> Vec<u8> {
        let mut b = vec![0x87];
        b.extend(b"\xa4path\xa1a\xa4mode\xcd\x81\xa4\xa5mtime\x05\xa4size\x03\xa6chunks\x91\x93\xda\x00\x20");
        b.extend([b'x'; 32]);
        b.extend(b"\x03\x09\xa3uid\xcd\x03\xe8\xa4user\xc0");
        b
    }

    #[test]
    fn a_file_entry() {
        let mut bytes = sample();
        let len = bytes.len();
        bytes.extend(b"\x81rest");
        let i = item(&bytes).unwrap();
        assert_eq!(
            (i.path, i.mode, i.mtime, i.size),
            (&b"a"[..], 0o100644, 5, Some(3))
        );
        assert_eq!((i.uid, i.user, i.chunk_bytes), (1000, &b""[..], 3));
        assert_eq!(i.chunks.as_deref(), Some(&[b'x'; 32][..]));
        assert_eq!(i.raw.len(), len);
        assert_eq!(piece_sizes(i.raw).unwrap(), [3]);
    }

    #[test]
    fn numbers_borg_writes_as_bytes() {
        let mut c = Cursor {
            buf: b"\xa1\xff\xa9\x00\x00\x00\x00\x00\x00\x00\x00\x01",
            at: 0,
        };
        assert_eq!(c.int().unwrap(), -1);
        assert_eq!(c.int().unwrap(), i64::MAX);
    }

    #[test]
    fn attributes_change_the_extra_and_access_times_do_not() {
        let with = |more: &[u8]| {
            let mut b = vec![0x82];
            b.extend(b"\xa4mode\x01");
            b.extend(more);
            item(&b).unwrap().extra
        };
        assert!(with(b"\xa5atime\x07").is_empty());
        assert!(with(b"\xa6xattrs\x80").is_empty());
        assert!(!with(b"\xa6xattrs\x81\xa1a\xa1b").is_empty());
        assert_ne!(
            with(b"\xa6xattrs\x81\xa1a\xa1b"),
            with(b"\xa6xattrs\x81\xa1a\xa1c")
        );
    }
}
