//! E152-M2: whether the glyphs of a font from the network can be drawn in a reasonable
//! time. ttf-parser reads broken ones safely, but goes through all of a glyph made of
//! glyphs, or of subroutines, that name others twice or more, each level doubling the
//! work: this counts it, without drawing. What is wrong otherwise is left to it.

use rustybuzz::ttf_parser::{Face, Tag};

/// Points (each once for every variation of it) or operators in one glyph, and
/// operators in all of a font.
const MAX_GLYPH: u32 = 1 << 20;
const MAX_CODE: u32 = 200 << 20;
/// As deep as ttf-parser goes.
const MAX_NESTED: u8 = 32;
const MAX_CALLS: u8 = 10;

/// Whether no glyph of `face` takes too long.
pub(crate) fn drawable(face: &Face) -> bool {
    let table = |tag| face.raw_face().table(Tag::from_bytes(tag)).unwrap_or_default();
    let glyphs = face.number_of_glyphs();
    let long = u16_at(table(b"head"), 50) == Some(1);
    let made = Made {
        glyf: table(b"glyf"),
        loca: table(b"loca"),
        gvar: table(b"gvar"),
        long,
    };
    let mut known = vec![0; glyphs.into()];
    let fine = |code: &[u8], two| code.is_empty() || !Code::of(code, two).is_some_and(|c| c.slow());
    (0..glyphs).all(|g| made.points(g, 0, &mut known).is_some_and(|n| n <= MAX_GLYPH))
        && fine(table(b"CFF "), false)
        && fine(table(b"CFF2"), true)
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    let b = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}

/// The number of `size` bytes at `at`.
fn uint(data: &[u8], at: usize, size: usize) -> Option<usize> {
    let b = data.get(at..at.checked_add(size)?)?;
    Some(b.iter().fold(0, |v, &b| v << 8 | usize::from(b)))
}

/// TrueType outlines.
struct Made<'a> {
    glyf: &'a [u8],
    loca: &'a [u8],
    gvar: &'a [u8],
    long: bool,
}

impl Made<'_> {
    /// How many points glyph `g` has, `nested` deep in another; `None`: it is in itself.
    /// `known`: the answers so far (0: none).
    fn points(&self, g: u16, nested: u8, known: &mut [u32]) -> Option<u32> {
        let Some(&(mut n)) = known.get(usize::from(g)) else { return Some(0) };
        if n == 0 {
            if nested == MAX_NESTED {
                return None;
            }
            n = match self.glyph(g) {
                Some(data) => 1 + self.of(data, nested, known)?.min(MAX_GLYPH),
                None => 1,
            };
            n = n.saturating_mul(1 + self.variations(g).unwrap_or(0));
            known[usize::from(g)] = n;
        }
        Some(n)
    }

    fn of(&self, data: &[u8], nested: u8, known: &mut [u32]) -> Option<u32> {
        let contours = u16_at(data, 0).unwrap_or(0);
        if contours as i16 >= 0 {
            let last = (10 + 2 * usize::from(contours)).checked_sub(2);
            let points = last.filter(|_| contours > 0).and_then(|at| u16_at(data, at));
            return Some(points.unwrap_or(0).into());
        }
        let (mut at, mut sum) = (10, 0u32);
        while let (Some(flags), Some(part)) = (u16_at(data, at), u16_at(data, at + 2)) {
            sum = sum.saturating_add(self.points(part, nested + 1, known)?);
            at += 6 + if flags & 1 != 0 { 2 } else { 0 };
            at += match flags {
                f if f & 8 != 0 => 2,
                f if f & 0x40 != 0 => 4,
                f if f & 0x80 != 0 => 8,
                _ => 0,
            };
            if flags & 0x20 == 0 {
                break;
            }
        }
        Some(sum)
    }

    fn glyph(&self, g: u16) -> Option<&[u8]> {
        let size = if self.long { 4 } else { 2 };
        // Short ones are halves.
        let at = |i: usize| Some(uint(self.loca, i * size, size)? * (4 / size));
        self.glyf.get(at(g.into())?..at(usize::from(g) + 1)?)
    }

    /// The tuple variations `gvar` has for glyph `g`.
    fn variations(&self, g: u16) -> Option<u32> {
        let size = if u16_at(self.gvar, 14)? & 1 != 0 { 4 } else { 2 };
        let at = uint(self.gvar, 20 + size * usize::from(g), size)? * (4 / size);
        let at = uint(self.gvar, 16, 4)?.checked_add(at)?;
        u16_at(self.gvar, at).map(|n| u32::from(n & 0xfff))
    }
}

/// An INDEX (CFF §5): the pieces of data in it.
#[derive(Clone, Copy, Default)]
struct Index<'a> {
    count: usize,
    size: usize,
    offsets: &'a [u8],
    data: &'a [u8],
}

impl<'a> Index<'a> {
    /// The one at `data`, whose count has `wide` bytes, and where it ends.
    fn of(data: &'a [u8], wide: usize) -> Option<(Index<'a>, usize)> {
        let count = uint(data, 0, wide)?;
        if count == 0 {
            return Some((Index::default(), wide));
        }
        let size = usize::from(*data.get(wide)?).min(4);
        let from = wide + 1;
        let to = from.checked_add(count.checked_add(1)?.checked_mul(size)?)?;
        let index = Index { count, size, offsets: data.get(from..to)?, data: data.get(to..)? };
        Some((index, to + uint(index.offsets, count * size, size)?.checked_sub(1)?))
    }

    fn get(&self, i: usize) -> Option<&'a [u8]> {
        let at = |i: usize| uint(self.offsets, i * self.size, self.size)?.checked_sub(1);
        self.data.get(at(i)?..at(i + 1)?)
    }
}

/// The last operands of operator `op` in a DICT (CFF §4); one after 12 is `0x0c00 | op`.
fn operands(dict: &[u8], op: u16) -> Option<Vec<usize>> {
    let (mut at, mut found, mut numbers) = (0, None, Vec::new());
    while let Some(&b) = dict.get(at) {
        at += 1;
        let byte = |i: usize| dict.get(i).map_or(0, |&b| i32::from(b));
        let number = match b {
            0..=27 | 31 | 255 => {
                let mut code = u16::from(b);
                if b == 12 {
                    code = 0x0c00 | byte(at) as u16;
                    at += 1;
                }
                let of = std::mem::take(&mut numbers);
                if code == op {
                    found = Some(of);
                }
                continue;
            }
            28 => i32::from(u16_at(dict, at)? as i16),
            29 => uint(dict, at, 4)? as u32 as i32,
            30 => 0,
            32..=246 => i32::from(b) - 139,
            247..=250 => (i32::from(b) - 247) * 256 + byte(at) + 108,
            251..=254 => -(i32::from(b) - 251) * 256 - byte(at) - 108,
        };
        at += match b {
            28 => 2,
            29 => 4,
            30 => dict[at..].iter().take_while(|&&b| b & 15 != 15 && b >> 4 != 15).count() + 1,
            32..=246 => 0,
            _ => 1,
        };
        numbers.push(usize::try_from(number).unwrap_or(0));
    }
    found
}

/// PostScript outlines: the programs of a `CFF ` or `CFF2` table.
struct Code<'a> {
    two: bool,
    glyphs: Index<'a>,
    global: Index<'a>,
    /// The subroutines of each font in it, and with how many variations it blends.
    local: Vec<(Index<'a>, usize)>,
    /// By the number of a glyph, the font it is of; empty: all of the first.
    font: Vec<u8>,
    /// For each `vsindex`, how many variations there are.
    regions: Vec<usize>,
}

/// Where the program of a glyph is.
struct Run {
    /// The operands. (The numbers of subroutines are whole.)
    stack: Vec<i32>,
    stems: usize,
    regions: usize,
    left: u32,
}

impl<'a> Code<'a> {
    fn of(data: &'a [u8], two: bool) -> Option<Code<'a>> {
        let mut at = usize::from(*data.get(2)?);
        let mut next = |wide| {
            let (index, size) = Index::of(data.get(at..)?, wide)?;
            at += size;
            Some(index)
        };
        let (top, global) = match two {
            true => {
                let size = u16_at(data, 3)?.into();
                let top = data.get(at..at.checked_add(size)?)?;
                at += size;
                (top, Index::of(data.get(at..)?, 4)?.0)
            }
            false => {
                next(2)?; // names
                let top = next(2)?.get(0)?;
                next(2)?; // strings
                (top, next(2)?)
            }
        };
        let wide = if two { 4 } else { 2 };
        let from = |op| data.get(*operands(top, op)?.first()?..).filter(|d| d.len() < data.len());
        let regions = |all: &[u8]| {
            let one = |i: usize| {
                let at = uint(all, 8 + 4 * i, 4)?.checked_add(4)?;
                u16_at(all, at).map(usize::from)
            };
            (0..u16_at(all, 6).unwrap_or(0).into()).map_while(one).collect()
        };
        let regions: Vec<usize> = from(24).map_or(vec![], |v| regions(v.get(2..).unwrap_or(&[])));
        let private = |dict: &[u8]| {
            let of = operands(dict, 18)?;
            let (size, at) = (*of.first()?, *of.get(1)?);
            let private = data.get(at..at.checked_add(size)?)?;
            let first = operands(private, 22).and_then(|v| v.first().copied()).unwrap_or(0);
            let blended = regions.get(first).copied().unwrap_or(0);
            let subrs = operands(private, 19).and_then(|v| at.checked_add(*v.first()?));
            let subrs = subrs.and_then(|at| Index::of(data.get(at..)?, wide));
            Some((subrs.unwrap_or_default().0, blended))
        };
        let glyphs = Index::of(from(17)?, wide)?.0;
        let fonts = from(0x0c24).and_then(|d| Index::of(d, wide)).map(|i| i.0);
        let local = match fonts {
            Some(fonts) => (0..fonts.count.min(256))
                .map(|i| fonts.get(i).and_then(private).unwrap_or_default())
                .collect(),
            None => vec![private(top).unwrap_or_default()],
        };
        let font = from(0x0c25).map_or(Vec::new(), |d| fonts_of(d, glyphs.count.min(0xffff)));
        Some(Code { two, glyphs, global, local, font, regions })
    }

    /// Whether a glyph, or all of them, takes too long.
    fn slow(&self) -> bool {
        let mut total = 0;
        (0..self.glyphs.count).any(|g| {
            let font = self.font.get(g).map_or(0, |&f| usize::from(f));
            let (local, regions) = self.local.get(font).copied().unwrap_or_default();
            let mut run = Run { stack: Vec::new(), stems: 0, regions, left: MAX_GLYPH };
            if let Some(program) = self.glyphs.get(g) {
                self.run(program, local, 0, &mut run);
            }
            total += MAX_GLYPH - run.left;
            run.left == 0 || total > MAX_CODE
        })
    }

    /// Go through a program (Type 2 Charstring Format; for CFF2 its chapter in
    /// OpenType). `None`: it is over.
    fn run(&self, code: &[u8], local: Index, calls: u8, run: &mut Run) -> Option<()> {
        let mut at = 0;
        while let Some(&op) = code.get(at) {
            at += 1;
            run.left = run.left.saturating_sub(1);
            if run.left == 0 {
                return None;
            }
            let byte = code.get(at).map_or(0, |&b| i32::from(b));
            let number = match op {
                28 => i32::from(u16_at(code, at)? as i16),
                32..=246 => i32::from(op) - 139,
                247..=250 => (i32::from(op) - 247) * 256 + byte + 108,
                251..=254 => -(i32::from(op) - 251) * 256 - byte - 108,
                255 => (uint(code, at, 4)? as u32 as i32) >> 16,
                10 | 29 => {
                    let subrs = if op == 10 { &local } else { &self.global };
                    let bias = match subrs.count {
                        ..1240 => 107,
                        1240..33900 => 1131,
                        _ => 32768,
                    };
                    let i = usize::try_from(run.stack.pop()?.checked_add(bias)?).ok()?;
                    if calls == MAX_CALLS {
                        return None;
                    }
                    self.run(subrs.get(i)?, local, calls + 1, run)?;
                    continue;
                }
                11 if !self.two => return Some(()),
                14 => return None,
                15 if self.two => {
                    let i = run.stack.pop().and_then(|i| usize::try_from(i).ok())?;
                    run.regions = *self.regions.get(i)?;
                    run.stack.clear();
                    continue;
                }
                16 if self.two => {
                    let n = usize::try_from(run.stack.pop()?).ok()?;
                    let gone = n.checked_mul(run.regions)?;
                    let left = run.stack.len().checked_sub(gone)?;
                    run.stack.truncate(left);
                    continue;
                }
                1 | 3 | 18 | 23 | 19 | 20 => {
                    run.stems += run.stack.len() / 2;
                    run.stack.clear();
                    if matches!(op, 19 | 20) {
                        at += run.stems.div_ceil(8);
                    }
                    continue;
                }
                _ => {
                    at += usize::from(op == 12);
                    run.stack.clear();
                    continue;
                }
            };
            at += match op {
                28 => 2,
                32..=246 => 0,
                255 => 4,
                _ => 1,
            };
            // More than ttf-parser takes.
            if run.stack.len() == 513 {
                return None;
            }
            run.stack.push(number);
        }
        Some(())
    }
}

/// FDSelect (CFF §19): the font each of `count` glyphs is of.
fn fonts_of(data: &[u8], count: usize) -> Vec<u8> {
    let (first, ranges, glyph, font) = match data.first() {
        Some(0) => return data[1..].iter().take(count).copied().collect(),
        Some(3) => (3, 2, 2, 1),
        _ => (5, 4, 4, 2),
    };
    let mut out = Vec::new();
    for i in 0..uint(data, 1, ranges).unwrap_or(0) {
        let at = first + i * (glyph + font);
        let to = uint(data, at + glyph + font, glyph);
        let (Some(of), Some(to)) = (uint(data, at + glyph, font), to) else { break };
        out.resize(to.min(count).max(out.len()), of as u8);
        if out.len() >= count {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Glyphs of `glyf`: each of `parts` holds what a glyph is made of; none: 3 points.
    fn made(parts: &[&[u16]], long: bool) -> (Vec<u8>, Vec<u8>) {
        let (mut glyf, mut loca) = (Vec::new(), Vec::new());
        let place = |glyf: &Vec<u8>, loca: &mut Vec<u8>| match long {
            true => loca.extend((glyf.len() as u32).to_be_bytes()),
            false => loca.extend((glyf.len() as u16 / 2).to_be_bytes()),
        };
        for parts in parts {
            place(&glyf, &mut loca);
            glyf.extend(if parts.is_empty() { 1i16 } else { -1 }.to_be_bytes());
            glyf.extend([0; 8]);
            for (i, part) in parts.iter().enumerate() {
                let more = if i + 1 < parts.len() { 0x20u16 } else { 0 };
                glyf.extend(more.to_be_bytes());
                glyf.extend(part.to_be_bytes());
                glyf.extend([0; 2]);
            }
            if parts.is_empty() {
                glyf.extend([0, 2]);
            }
        }
        place(&glyf, &mut loca);
        (glyf, loca)
    }

    /// Each glyph is twice the next one: 40 of them are 2^40 glyphs to draw.
    #[test]
    fn glyphs_of_glyphs_are_counted() {
        let count = |parts: &[&[u16]], long| {
            let (glyf, loca) = made(parts, long);
            let made = Made { glyf: &glyf, loca: &loca, gvar: &[], long };
            made.points(0, 0, &mut vec![0; parts.len()])
        };
        for long in [false, true] {
            assert_eq!(count(&[&[]], long), Some(3));
            assert_eq!(count(&[&[1, 1, 2], &[2], &[]], long), Some(1 + 4 + 4 + 3));
        }
        let next: Vec<[u16; 2]> = (1..41).map(|n| [n, n]).collect();
        let mut bomb: Vec<&[u16]> = next.iter().map(|n| &n[..]).collect();
        bomb.push(&[]);
        assert!(count(&bomb[25..], true).is_some_and(|n| n < MAX_GLYPH));
        assert!(count(&bomb, true).is_none_or(|n| n > MAX_GLYPH));
        assert_eq!(count(&[&[1], &[0]], true), None, "a glyph in itself");
    }

    fn index(items: &[Vec<u8>]) -> Vec<u8> {
        let mut out = (items.len() as u16).to_be_bytes().to_vec();
        if items.is_empty() {
            return out;
        }
        out.push(4);
        let mut at = 1u32;
        for item in items {
            out.extend(at.to_be_bytes());
            at += item.len() as u32;
        }
        out.extend(at.to_be_bytes());
        [out, items.concat()].concat()
    }

    /// A `CFF ` table with this glyph and these global subroutines.
    fn cff(glyph: &[u8], global: &[Vec<u8>]) -> Vec<u8> {
        let of = |glyphs: u32| {
            let top = [&[29][..], &glyphs.to_be_bytes(), &[17]].concat();
            let (name, empty) = (index(&[b"x".to_vec()]), index(&[]));
            [vec![1, 0, 4, 4], name, index(&[top]), empty, index(global)].concat()
        };
        let at = of(0).len() as u32;
        [of(at), index(&[glyph.to_vec()])].concat()
    }

    /// Ten subroutines that call the next one a hundred times.
    #[test]
    fn subroutines_are_counted() {
        let slow = |glyph: &[u8], global: &[Vec<u8>]| {
            Code::of(&cff(glyph, global), false).unwrap().slow()
        };
        // The number of subroutine `n`, less 107, then `callgsubr`.
        let call = |n: u8| [32 + n, 29];
        let calls = |n| [call(n).repeat(100), vec![11]].concat();
        let mut subrs: Vec<Vec<u8>> = (1..10).map(calls).collect();
        subrs.push(vec![11]);
        assert!(slow(&call(0), &subrs));
        assert!(!slow(&call(8), &subrs));
        // What is after `hintmask` with 9 stems (2 bytes) is not a call.
        let hints = [&[139; 18][..], &[1, 19], &call(0), &[14]].concat();
        assert!(!slow(&hints, &subrs));
        assert!(slow(&[&hints[..22], &call(0)].concat(), &subrs));
    }

    #[test]
    fn the_vendored_fonts_are_drawable() {
        for bytes in crate::font::VENDORED {
            assert!(drawable(&Face::parse(bytes, 0).unwrap()));
        }
    }
}
