//! E165: what `wasmi` does not tell of a module: the order of its imports and exports, and the index of
//! what each is (an exported function has it for a name). And its `start` function becomes
//! an export: one that `wasmi` runs itself could not stop for a script.

#[derive(Default)]
pub(super) struct Outline {
    /// Where, in the order of `wasmi` (a kind at a time), each import of the module is.
    pub(super) imports: Vec<Import>,
    /// Name and index, in the order of the module.
    pub(super) exports: Vec<(String, u32)>,
    /// The name that the `start` function got.
    pub(super) start: Option<String>,
}

/// The kind of an import, as the module has it, and which of that kind it is.
pub(super) type Import = (u8, usize);

const IMPORTS: u8 = 2;
const EXPORTS: u8 = 7;
const START: u8 = 8;

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    /// An unsigned LEB128 number.
    fn number(&mut self) -> Option<u32> {
        let mut n = 0u64;
        for shift in (0..35).step_by(7) {
            let b = self.byte()?;
            n |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return u32::try_from(n).ok();
            }
        }
        None
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.number()?;
        self.take(n as usize)
    }

    /// Go past a type: one byte, or two for a reference with a heap type of its own.
    fn value_type(&mut self) -> Option<()> {
        if matches!(self.byte()?, 0x63 | 0x64) {
            self.number()?;
        }
        Some(())
    }

    /// Go past the limits of a memory or table; they may have 64 bits.
    fn limits(&mut self) -> Option<()> {
        let flags = self.byte()?;
        for _ in 0..1 + (flags & 1) {
            while self.byte()? & 0x80 != 0 {}
        }
        Some(())
    }

    /// The kind of the next import.
    fn import(&mut self) -> Option<u8> {
        self.bytes()?;
        self.bytes()?;
        let kind = self.byte()?;
        match kind {
            0 => self.number().map(|_| ())?,
            1 => {
                self.value_type()?;
                self.limits()?;
            }
            2 => self.limits()?,
            3 => {
                self.value_type()?;
                self.byte()?;
            }
            _ => return None,
        }
        Some(kind)
    }
}

fn number(mut n: u32, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn section(id: u8, body: &[u8], out: &mut Vec<u8>) {
    out.push(id);
    number(body.len() as u32, out);
    out.extend(body);
}

/// The outline, and for a module with a `start` the bytes of one that exports it instead.
/// `None` for what is no module; `wasmi` checks all that is not looked at here.
pub(super) fn outline(module: &[u8]) -> Option<(Outline, Option<Vec<u8>>)> {
    let mut reader = Reader(module);
    let header = reader.take(8)?;
    let (mut sections, mut start) = (Vec::new(), None);
    let (mut count, mut entries): (u32, &[u8]) = (0, &[]);
    let mut out = Outline::default();
    while !reader.0.is_empty() {
        let (id, body) = (reader.byte()?, reader.bytes()?);
        let mut inner = Reader(body);
        match id {
            IMPORTS => {
                let mut seen = [0; 4];
                for _ in 0..inner.number()? {
                    let kind = inner.import()?;
                    let n = &mut seen[usize::from(kind)];
                    out.imports.push((kind, *n));
                    *n += 1;
                }
            }
            EXPORTS if start.is_some() => return None, // out of order
            EXPORTS => {
                count = inner.number()?;
                entries = inner.0;
                for _ in 0..count {
                    let name = std::str::from_utf8(inner.bytes()?).ok()?.to_string();
                    inner.byte()?;
                    out.exports.push((name, inner.number()?));
                }
            }
            START => {
                start = Some(inner.number()?);
                // Two of them, or more in it: `wasmi` is to see that.
                if !inner.0.is_empty() || sections.iter().any(|&(id, _)| id == START) {
                    return Some((out, None));
                }
            }
            _ => {}
        }
        sections.push((id, body));
    }
    let Some(start) = start else {
        return Some((out, None));
    };
    let mut name = "\u{1}start".to_string();
    while out.exports.iter().any(|(n, _)| *n == name) {
        name.push('_');
    }
    let mut body = Vec::new();
    number(count + 1, &mut body);
    body.extend(entries);
    number(name.len() as u32, &mut body);
    body.extend(name.as_bytes());
    body.push(0); // a function
    number(start, &mut body);
    let mut bytes = header.to_vec();
    let has = sections.iter().any(|&(id, _)| id == EXPORTS);
    for (id, old) in sections {
        match id {
            EXPORTS => section(EXPORTS, &body, &mut bytes),
            START if !has => section(EXPORTS, &body, &mut bytes),
            START => {}
            _ => section(id, old, &mut bytes),
        }
    }
    out.start = Some(name);
    Some((out, Some(bytes)))
}
