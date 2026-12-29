//! Reads another program's GSettings without asking anybody: dconf's own file, and GLib's key file. Booleans and
//! strings only, keyed by their full path.

use std::collections::HashMap;

/// "GVariant", as dconf's files begin.
const SIGNATURE: &[u8] = b"GVariant";
const ITEM: usize = 24;

fn word(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize)
}

/// The values of a dconf database (a GVDB file). What cannot be made out is left out.
pub fn read(data: &[u8]) -> HashMap<String, String> {
    table(data).unwrap_or_default()
}

fn table(data: &[u8]) -> Option<HashMap<String, String>> {
    if data.get(..8)? != SIGNATURE {
        return None;
    }
    let (start, end) = (word(data, 16)?, word(data, 20)?);
    let bloom = word(data, start)? & 0x07ff_ffff;
    let buckets = word(data, start.checked_add(4)?)?;
    let items = start + 8 + bloom.checked_mul(4)? + buckets.checked_mul(4)?;
    let count = end.min(data.len()).checked_sub(items)? / ITEM;
    // An item holds the end of its key and the number of the item that holds what is before.
    let key = |mut n: usize| {
        let mut parts = Vec::new();
        while n < count && parts.len() < 32 {
            let at = items + n * ITEM;
            let from = word(data, at + 8)?;
            let size = word(data, at + 12)? & 0xffff;
            parts.push(data.get(from..from.checked_add(size)?)?);
            n = word(data, at + 4)?;
        }
        parts.reverse();
        String::from_utf8(parts.concat()).ok()
    };
    let mut found = HashMap::new();
    for n in 0..count {
        let at = items + n * ITEM;
        if data[at + 14] != b'v' {
            continue;
        }
        let value = data.get(word(data, at + 16)?..word(data, at + 20)?);
        if let (Some(key), Some(value)) = (key(n), value.and_then(plain)) {
            found.insert(key, value);
        }
    }
    Some(found)
}

/// A boolean or a string out of a stored variant: the value, a zero, and its type.
fn plain(variant: &[u8]) -> Option<String> {
    let zero = variant.iter().rposition(|b| *b == 0)?;
    let (value, kind) = (&variant[..zero], &variant[zero + 1..]);
    match (kind, value) {
        (b"b", [on]) => Some((*on != 0).to_string()),
        (b"s", [text @ .., 0]) => String::from_utf8(text.to_vec()).ok(),
        _ => None,
    }
}

/// The same from GLib's key file, whose groups are the paths.
pub fn keyfile(text: &str) -> HashMap<String, String> {
    let mut found = HashMap::new();
    let mut group = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            group = name.trim_matches('/').to_owned();
        } else if let Some((key, value)) = line.split_once('=') {
            let value = value.trim().trim_matches('\'');
            found.insert(format!("/{group}/{}", key.trim()), value.to_owned());
        }
    }
    found
}
