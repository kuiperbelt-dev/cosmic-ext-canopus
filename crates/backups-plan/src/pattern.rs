//! Borg's exclude patterns as regular expressions, so that they can be tried here and written with exceptions.

use regex::bytes::Regex;

/// The characters that mean something in a regular expression, of Python and of this program alike.
fn literal(out: &mut Vec<u8>, b: u8) {
    match b {
        b'\n' => out.extend_from_slice(br"\n"),
        b'\r' => out.extend_from_slice(br"\r"),
        b if br".^$*+?()[]{}|\".contains(&b) => out.extend([b'\\', b]),
        b => out.push(b),
    }
}

/// A shell pattern. In `sh:` a `*` stays within one name and `**/` stands for any folders; in `fm:` a `*` goes across.
fn glob(out: &mut Vec<u8>, pattern: &[u8], sh: bool) {
    let mut i = 0;
    while i < pattern.len() {
        let rest = &pattern[i..];
        if sh && rest.starts_with(b"**/") {
            out.extend_from_slice(b"(?:[^/]*/)*");
            i += 3;
            continue;
        }
        match pattern[i] {
            b'*' if sh => out.extend_from_slice(b"[^/]*"),
            b'*' => out.extend_from_slice(b".*"),
            b'?' if sh => out.extend_from_slice(b"[^/]"),
            b'?' => out.push(b'.'),
            b'[' => {
                // A `]` right at the start of a class is one of its characters.
                let from = i + 1 + usize::from(rest.get(1) == Some(&b'!'));
                let end = (from + 1..pattern.len()).find(|&j| pattern[j] == b']');
                match end {
                    Some(end) => {
                        out.push(b'[');
                        if from > i + 1 {
                            out.push(b'^');
                        }
                        for &b in &pattern[from..end] {
                            if br"\[]^&~".contains(&b) {
                                out.push(b'\\');
                            }
                            out.push(b);
                        }
                        out.push(b']');
                        i = end;
                    }
                    None => literal(out, b'['),
                }
            }
            b => literal(out, b),
        }
        i += 1;
    }
}

/// Whether the line is anchored at the start of a path, and what follows the anchor. A line without a style is `fm:`,
/// as borg takes the lines of `--exclude-from`.
fn translate(line: &[u8]) -> (bool, Vec<u8>) {
    let (style, pattern) = match line.iter().position(|&b| b == b':') {
        Some(2) if [&b"fm"[..], b"sh", b"pp", b"pf", b"re"].contains(&&line[..2]) => {
            (&line[..2], &line[3..])
        }
        _ => (&b"fm"[..], line),
    };
    if style == b"re" {
        return (false, pattern.to_vec());
    }
    let trimmed = pattern.strip_suffix(b"/").unwrap_or(pattern);
    let mut out = Vec::with_capacity(pattern.len() * 2);
    match style {
        b"pp" | b"pf" => trimmed.iter().for_each(|&b| literal(&mut out, b)),
        style => glob(&mut out, trimmed, style == b"sh"),
    }
    out.extend_from_slice(if style == b"pf" { b"$" } else { b"(?:/|$)" });
    (true, out)
}

/// Folders with this name at any depth, but not those in a hidden folder of `home` or in a Windows program's drive:
/// there they are parts of installed programs, which do not work without them. `home` has no leading slash.
pub(crate) fn outside_programs(name: &str, home: &[u8]) -> Vec<u8> {
    let mut out = NOT_BELOW.to_vec();
    home.iter().for_each(|&b| literal(&mut out, b));
    out.extend_from_slice(br"/\.|(?:.*/)?drive_c/)(?:.*/)?");
    name.bytes().for_each(|b| literal(&mut out, b));
    out.extend_from_slice(b"(?:/|$)");
    out
}

/// How a line of `outside_programs` starts. What follows, up to the `)` that closes it, are the paths it leaves alone.
const NOT_BELOW: &[u8] = b"re:^(?!";

/// A line of `outside_programs` in two: the paths it leaves alone, and the paths it is for.
fn halves(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let rest = line.strip_prefix(NOT_BELOW)?;
    let mut depth = 0;
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            b'\\' => i += 1,
            // A class may hold brackets that open and close nothing.
            b'[' => return None,
            b'(' => depth += 1,
            b')' if depth == 0 => return Some((&rest[..i], &rest[i + 1..])),
            b')' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// A line that can be tried here.
pub(crate) struct Matcher {
    line: Regex,
    /// Paths that the line leaves alone. `Regex` cannot look ahead, as borg's can.
    but: Option<Regex>,
}

impl Matcher {
    pub(crate) fn is_match(&self, path: &[u8]) -> bool {
        self.line.is_match(path) && !self.but.as_ref().is_some_and(|b| b.is_match(path))
    }
}

/// The line, tried on a path without a leading slash: whether it or a folder above it is left out. `None` for one that
/// only borg can read.
pub(crate) fn matcher(line: &[u8]) -> Option<Matcher> {
    if let Some((but, body)) = halves(line) {
        return Some(Matcher {
            line: compiled(true, body)?,
            but: Some(compiled(true, &[b"(?:", but, b")"].concat())?),
        });
    }
    let (anchored, body) = translate(line);
    Some(Matcher {
        line: compiled(anchored, &body)?,
        but: None,
    })
}

fn compiled(anchored: bool, body: &[u8]) -> Option<Regex> {
    // Every byte is one character, names that are not UTF-8 too.
    let mut text = String::from(if anchored { "(?s-u)^" } else { "(?s-u)" });
    for &b in body {
        match b {
            b if b.is_ascii() => text.push(char::from(b)),
            b => text.push_str(&format!("\\x{b:02x}")),
        }
    }
    Regex::new(&text).ok()
}

/// The line as a regular expression for borg that does not leave out anything at or below the folders `but`, which
/// have no leading slash.
pub(crate) fn except(line: &[u8], but: &[&[u8]]) -> Vec<u8> {
    let (anchored, body) = translate(line);
    let mut out = b"re:^".to_vec();
    for folder in but {
        out.extend_from_slice(b"(?!");
        folder.iter().for_each(|&b| literal(&mut out, b));
        out.extend_from_slice(b"(?:/|$))");
    }
    if !anchored {
        out.extend_from_slice(b".*?");
    }
    out.extend(body);
    out
}
