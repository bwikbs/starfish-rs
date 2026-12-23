//! E152-M1: WOFF 1.0 and WOFF 2.0 files made into the plain font they pack, for the
//! parsers that read those. Every count, offset and size in one is checked: they
//! come from anywhere. Metadata and private data are not looked at.

use std::io::Read;

/// The most a font may unpack to, and to how many times its size, as in Chrome.
const MAX_FONT: usize = 128 << 20;
const MAX_RATIO: usize = 100;
/// Smaller ones may do as they like.
const SMALL: usize = 1 << 20;

type Tag = [u8; 4];

/// The font in `bytes`; `None` if they are of no kind we know, or broken.
/// Of a collection that is the first one.
pub(crate) fn unpack(bytes: &[u8]) -> Option<Vec<u8>> {
    match bytes.get(..4)? {
        b"wOFF" => woff1(bytes),
        b"wOF2" => woff2(bytes),
        _ => None,
    }
}

/// Whether `total` bytes may come out of `packed`.
fn plausible(total: usize, packed: usize) -> bool {
    total <= MAX_FONT && (total <= SMALL || total / MAX_RATIO <= packed)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn size(&mut self) -> Option<usize> {
        self.u32().map(|v| v as usize)
    }

    /// WOFF2 §4.1 "UIntBase128".
    fn base128(&mut self) -> Option<usize> {
        let mut v = 0u32;
        for i in 0..5 {
            let b = self.u8()?;
            if i == 0 && b == 0x80 || v >> 25 != 0 {
                return None;
            }
            v = v << 7 | u32::from(b & 0x7f);
            if b & 0x80 == 0 {
                return Some(v as usize);
            }
        }
        None
    }

    /// WOFF2 §4.1 "255UInt16".
    fn short(&mut self) -> Option<u16> {
        match self.u8()? {
            253 => self.u16(),
            254 => Some(506 + u16::from(self.u8()?)),
            255 => Some(253 + u16::from(self.u8()?)),
            b => Some(u16::from(b)),
        }
    }
}

fn round4(n: usize) -> usize {
    n.next_multiple_of(4)
}

/// A font file of these tables. (Nothing here reads the checksums.)
fn sfnt(flavor: u32, mut tables: Vec<(Tag, &[u8])>) -> Vec<u8> {
    tables.sort_by_key(|t| t.0);
    let mut at = 12 + 16 * tables.len();
    let mut out = Vec::with_capacity(at + tables.iter().map(|t| round4(t.1.len())).sum::<usize>());
    out.extend(flavor.to_be_bytes());
    out.extend((tables.len() as u16).to_be_bytes());
    out.extend([0; 6]);
    for (tag, data) in &tables {
        out.extend(tag);
        out.extend([0; 4]);
        out.extend((at as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        at += round4(data.len());
    }
    for (_, data) in &tables {
        out.extend(*data);
        out.resize(round4(out.len()), 0);
    }
    out
}

/// WOFF 1.0 §3 – §5.
fn woff1(file: &[u8]) -> Option<Vec<u8>> {
    let mut r = Reader(&file[4..]);
    let (flavor, length, count) = (r.u32()?, r.size()?, r.u16()?);
    r.take(10)?; // reserved, the size of the font, a version
    let (meta, meta_len, _) = (r.size()?, r.size()?, r.u32()?);
    let (private, private_len) = (r.size()?, r.size()?);
    if length != file.len() || count == 0 {
        return None;
    }
    let head = 44 + 20 * usize::from(count);
    let mut used = vec![(0, head), (meta, meta_len), (private, private_len)];
    let mut packed = Vec::new();
    let mut total = 0;
    for _ in 0..count {
        let tag: Tag = r.take(4)?.try_into().ok()?;
        let (at, len, full, _) = (r.size()?, r.size()?, r.size()?, r.u32()?);
        let data = file.get(at..at.checked_add(len)?)?;
        total += full;
        used.push((at, len));
        packed.push((tag, data, full));
    }
    used.retain(|u| u.1 > 0);
    used.sort();
    let apart = |w: &[(usize, usize)]| w[0].0 + w[0].1 <= w[1].0;
    if !used.windows(2).all(apart) || !plausible(total, file.len()) {
        return None;
    }
    let mut tables = Vec::new();
    for (tag, data, full) in packed {
        let data = match data.len() == full {
            true => data.to_vec(),
            false => miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(data, full).ok()?,
        };
        if data.len() != full || tables.iter().any(|(t, _)| *t == tag) {
            return None;
        }
        tables.push((tag, data));
    }
    Some(sfnt(flavor, tables.iter().map(|(t, d)| (*t, &d[..])).collect()))
}

/// WOFF2 §5.2: the tags with a number.
const KNOWN: &[u8; 63 * 4] = b"cmapheadhheahmtxmaxpnameOS/2postcvt fpgmglyflocaprepCFF VORGEBDTEBLC\
    gasphdmxkernLTSHPCLTVDMXvheavmtxBASEGDEFGPOSGSUBEBSCJSTFMATHCBDTCBLCCOLRCPALSVG sbixacnt\
    avarbdatblocbslncvarfdscfeatfmtxfvargvarhstyjustlcarmortmorxopbdproptrakZapfSilfGlatGloc\
    FeatSill";

struct Table<'a> {
    tag: Tag,
    /// Its size in the font, and whether its data is another form of it.
    full: usize,
    transformed: bool,
    data: &'a [u8],
}

/// WOFF2 §4 – §5.
fn woff2(file: &[u8]) -> Option<Vec<u8>> {
    let mut r = Reader(&file[4..]);
    let (mut flavor, length, count) = (r.u32()?, r.size()?, usize::from(r.u16()?));
    r.take(6)?; // reserved, the size of the font
    let packed = r.size()?;
    r.u32()?; // a version
    let (meta, meta_len, _) = (r.size()?, r.size()?, r.u32()?);
    let (private, private_len) = (r.size()?, r.size()?);
    if length != file.len() || count == 0 {
        return None;
    }
    let mut tables = Vec::new();
    let mut sizes = Vec::new();
    for _ in 0..count {
        let flags = r.u8()?;
        let tag: Tag = match usize::from(flags & 63) {
            63 => r.take(4)?.try_into().ok()?,
            i => KNOWN[4 * i..4 * i + 4].try_into().ok()?,
        };
        let full = r.base128()?;
        let transformed = match (&tag, flags >> 6) {
            (b"glyf" | b"loca", 3) => false,
            (b"glyf" | b"loca", 0) | (b"hmtx", 1) => true,
            (_, 0) if !matches!(&tag, b"glyf" | b"loca") => false,
            _ => return None,
        };
        let size = if transformed { r.base128()? } else { full };
        // Nothing of `loca` is in the file: it is made of `glyf`.
        if transformed && tag == *b"loca" && size != 0 {
            return None;
        }
        sizes.push(size);
        tables.push(Table { tag, full, transformed, data: &[] });
    }
    let mut font: Vec<usize> = (0..count).collect();
    if flavor.to_be_bytes() == *b"ttcf" {
        r.u32()?; // a version
        let fonts = r.short()?;
        for i in 0..fonts {
            let n = r.short()?;
            let kind = r.u32()?;
            let of = (0..n).map(|_| r.short().map(usize::from)).collect::<Option<Vec<_>>>()?;
            if !paired(&tables, &of, true) {
                return None;
            }
            if i == 0 {
                (flavor, font) = (kind, of);
            }
        }
        if fonts == 0 {
            return None;
        }
    } else if !paired(&tables, &font, false) {
        return None;
    }
    // Then the data, the metadata and what is private, with nothing between them.
    let at = file.len() - r.0.len();
    let data = r.take(packed)?;
    let mut end = round4(at + packed);
    for (from, len) in [(meta, meta_len), (private, private_len)] {
        if from != 0 {
            if from != end {
                return None;
            }
            end = round4(from + len);
        }
    }
    let total = sizes.iter().try_fold(0usize, |a, s| a.checked_add(*s))?;
    let made = font.iter().try_fold(0usize, |a, &i| a.checked_add(tables[i].full))?;
    if end != round4(file.len()) || !plausible(total, packed) || !plausible(made, packed) {
        return None;
    }
    let mut plain = Vec::new();
    let from = brotli_decompressor::Decompressor::new(data, 1 << 14);
    from.take(total as u64 + 1).read_to_end(&mut plain).ok()?;
    if plain.len() != total {
        return None;
    }
    let mut rest = Reader(&plain);
    for (table, size) in tables.iter_mut().zip(sizes) {
        table.data = rest.take(size)?;
    }
    let font: Vec<&Table> = font.iter().map(|&i| &tables[i]).collect();
    let find = |tag: &Tag| font.iter().find(|t| t.tag == *tag);
    let glyphs = match find(b"glyf") {
        Some(glyf) if glyf.transformed => Some(outlines(glyf.data)?),
        _ => None,
    };
    if let Some(g) = &glyphs {
        if find(b"loca")?.full != g.loca.len() {
            return None;
        }
    }
    let metrics = match find(b"hmtx") {
        Some(hmtx) if hmtx.transformed => {
            let long = Reader(find(b"hhea")?.data.get(34..)?).u16()?;
            Some(metrics(hmtx.data, usize::from(long), &glyphs.as_ref()?.left)?)
        }
        _ => None,
    };
    let made = font.iter().map(|t| {
        let data = match (&t.tag, &glyphs, &metrics) {
            (b"glyf", Some(g), _) => &g.glyf[..],
            (b"loca", Some(g), _) => &g.loca,
            (b"hmtx", _, Some(m)) => m,
            _ => t.data,
        };
        (t.tag, data)
    });
    Some(sfnt(flavor, made.collect()))
}

/// Whether the tables numbered `font` can be a font: each once, and `glyf` with a
/// `loca`: in a collection the one right after it.
fn paired(tables: &[Table], font: &[usize], collected: bool) -> bool {
    let tag = |i: usize| tables.get(i).map(|t| t.tag);
    let twice = |k: usize| font[..k].iter().any(|&i| tag(i) == tag(font[k]));
    if (0..font.len()).any(|k| tag(font[k]).is_none() || twice(k)) {
        return false;
    }
    let find = |t: &Tag| font.iter().copied().find(|&i| tables[i].tag == *t);
    match (find(b"glyf"), find(b"loca")) {
        (None, None) => true,
        (Some(g), Some(l)) => {
            (!collected || l == g + 1) && tables[g].transformed == tables[l].transformed
        }
        _ => false,
    }
}

struct Outlines {
    glyf: Vec<u8>,
    loca: Vec<u8>,
    /// The `xMin` of each glyph.
    left: Vec<i16>,
}

/// WOFF2 §5.1: the `glyf` and `loca` tables.
fn outlines(data: &[u8]) -> Option<Outlines> {
    let mut r = Reader(data);
    r.take(4)?; // reserved, flags (which glyphs overlap themselves)
    let (count, long) = (usize::from(r.u16()?), r.u16()? != 0);
    let mut sizes = [0; 7];
    for size in &mut sizes {
        *size = r.size()?;
    }
    let mut stream = |i: usize| r.take(sizes[i]).map(Reader);
    let (mut contours, mut points, mut flags) = (stream(0)?, stream(1)?, stream(2)?);
    let (mut glyphs, mut parts) = (stream(3)?, stream(4)?);
    let (mut boxes, mut code) = (stream(5)?, stream(6)?);
    let has_box = boxes.take(count.div_ceil(32) * 4)?;
    let mut out = Outlines { glyf: Vec::new(), loca: Vec::new(), left: Vec::new() };
    let place = |glyf: &Vec<u8>, loca: &mut Vec<u8>| {
        match long {
            true => loca.extend(u32::try_from(glyf.len()).ok()?.to_be_bytes()),
            false => loca.extend(u16::try_from(glyf.len() / 2).ok()?.to_be_bytes()),
        }
        Some(())
    };
    for i in 0..count {
        place(&out.glyf, &mut out.loca)?;
        let n = contours.u16()?;
        let own = has_box[i / 8] & (0x80 >> (i % 8)) != 0;
        let mut left = 0;
        if n == 0 && own {
            return None;
        }
        if n == 0xffff {
            // Of other glyphs: as in the font, but for the instructions.
            let from = parts.0;
            let mut coded = false;
            loop {
                let flags = parts.u16()?;
                let args = if flags & 1 != 0 { 4 } else { 2 };
                let scale = match flags {
                    f if f & 8 != 0 => 2,
                    f if f & 0x40 != 0 => 4,
                    f if f & 0x80 != 0 => 8,
                    _ => 0,
                };
                parts.take(2 + args + scale)?;
                coded |= flags & 0x100 != 0;
                if flags & 0x20 == 0 {
                    break;
                }
            }
            let corners = own.then(|| boxes.take(8))??;
            left = i16::from_be_bytes([corners[0], corners[1]]);
            out.glyf.extend(n.to_be_bytes());
            out.glyf.extend(corners);
            out.glyf.extend(&from[..from.len() - parts.0.len()]);
            if coded {
                let size = glyphs.short()?;
                out.glyf.extend(size.to_be_bytes());
                out.glyf.extend(code.take(size.into())?);
            }
        } else if n > 0 {
            let mut ends = Vec::new();
            let mut total = 0u16;
            for _ in 0..n {
                total = total.checked_add(points.short()?)?;
                ends.extend(total.checked_sub(1)?.to_be_bytes());
            }
            let placed = simple(flags.take(total.into())?, &mut glyphs)?;
            let size = glyphs.short()?;
            let corners = match own {
                true => boxes.take(8)?.try_into().ok()?,
                false => placed.corners,
            };
            left = i16::from_be_bytes([corners[0], corners[1]]);
            out.glyf.extend(n.to_be_bytes());
            out.glyf.extend(corners);
            out.glyf.extend(ends);
            out.glyf.extend(size.to_be_bytes());
            out.glyf.extend(code.take(size.into())?);
            for part in [placed.flags, placed.x, placed.y] {
                out.glyf.extend(part);
            }
        }
        out.glyf.resize(round4(out.glyf.len()), 0);
        out.left.push(left);
    }
    place(&out.glyf, &mut out.loca)?;
    Some(out)
}

/// The points of a simple glyph as `glyf` has them.
#[derive(Default)]
struct Points {
    flags: Vec<u8>,
    x: Vec<u8>,
    y: Vec<u8>,
    /// `xMin`, `yMin`, `xMax`, `yMax`.
    corners: [u8; 8],
}

/// WOFF2 §5.2: a byte of `flags` for each point, and the rest of it in `data`.
fn simple(flags: &[u8], data: &mut Reader) -> Option<Points> {
    let mut out = Points::default();
    let (mut x, mut y) = (0i32, 0i32);
    let mut corners: Option<[i32; 4]> = None;
    for &flag in flags {
        let f = i32::from(flag & 0x7f);
        let size = match f {
            0..=83 => 1,
            84..=119 => 2,
            120..=123 => 3,
            _ => 4,
        };
        let b = data.take(size)?;
        let b = |i: usize| i32::from(b[i]);
        let signed = |f: i32, v: i32| if f & 1 != 0 { v } else { -v };
        let (dx, dy) = match f {
            0..=9 => (0, signed(f, ((f & 14) << 7) + b(0))),
            10..=19 => (signed(f, (((f - 10) & 14) << 7) + b(0)), 0),
            20..=83 => {
                let g = f - 20;
                let dx = 1 + (g & 0x30) + (b(0) >> 4);
                (signed(f, dx), signed(f >> 1, 1 + ((g & 12) << 2) + (b(0) & 15)))
            }
            84..=119 => {
                let g = f - 84;
                let dx = 1 + ((g / 12) << 8) + b(0);
                (signed(f, dx), signed(f >> 1, 1 + (((g % 12) >> 2) << 8) + b(1)))
            }
            120..=123 => {
                let dx = (b(0) << 4) + (b(1) >> 4);
                (signed(f, dx), signed(f >> 1, ((b(1) & 15) << 8) + b(2)))
            }
            _ => (signed(f, (b(0) << 8) + b(1)), signed(f >> 1, (b(2) << 8) + b(3))),
        };
        (x, y) = (x + dx, y + dy);
        let c = corners.get_or_insert([x, y, x, y]);
        *c = [c[0].min(x), c[1].min(y), c[2].max(x), c[3].max(y)];
        // OpenType "glyf": on the curve; short and same (or positive) of x, then y.
        let mut bits = (flag >> 7) ^ 1;
        for (d, short, same, to) in [(dx, 2, 16, &mut out.x), (dy, 4, 32, &mut out.y)] {
            match d {
                0 => bits |= same,
                -255..=255 => {
                    bits |= short | if d > 0 { same } else { 0 };
                    to.push(d.unsigned_abs() as u8);
                }
                _ => to.extend((d as i16).to_be_bytes()),
            }
        }
        out.flags.push(bits);
    }
    for (to, v) in out.corners.chunks_exact_mut(2).zip(corners.unwrap_or_default()) {
        to.copy_from_slice(&(v as i16).to_be_bytes());
    }
    Some(out)
}

/// WOFF2 §5.4: the `hmtx` table, with the bearings that are the left edges of glyphs.
fn metrics(data: &[u8], long: usize, left: &[i16]) -> Option<Vec<u8>> {
    let mut r = Reader(data);
    let flags = r.u8()?;
    if flags & 3 == 0 || flags & !3 != 0 || long == 0 || long > left.len() {
        return None;
    }
    let widths = r.take(2 * long)?;
    let mut out = Vec::with_capacity(2 * (long + left.len()));
    for (i, left) in left.iter().enumerate() {
        out.extend(widths.get(2 * i..2 * i + 2).unwrap_or_default());
        let own = flags & if i < long { 1 } else { 2 } != 0;
        let bearing = if own { left.to_be_bytes() } else { r.take(2)?.try_into().ok()? };
        out.extend(bearing);
    }
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rustybuzz::ttf_parser::{Face, OutlineBuilder, RawFace};

    /// Liberation Serif, as vendored, and its letters in a WOFF2 file fontTools made
    /// (with the brotli of Google; its licence is `assets/LICENSE-Liberation.txt`).
    const SERIF: &[u8] = include_bytes!("../assets/LiberationSerif-Regular.ttf");
    pub(crate) const LETTERS: &[u8] =
        include_bytes!("../tests/fixtures/LiberationSerif-letters.woff2");

    fn tables(font: &[u8]) -> Vec<(Tag, Vec<u8>)> {
        let raw = RawFace::parse(font, 0).unwrap();
        let of = |r: rustybuzz::ttf_parser::TableRecord| {
            Some((r.tag.to_bytes(), raw.table(r.tag)?.to_vec()))
        };
        raw.table_records.into_iter().filter_map(of).collect()
    }

    pub(crate) fn pack1(font: &[u8]) -> Vec<u8> {
        let (mut dir, mut data) = (Vec::new(), Vec::new());
        let all = tables(font);
        for (tag, table) in &all {
            let packed = miniz_oxide::deflate::compress_to_vec_zlib(table, 6);
            let packed = if packed.len() < table.len() { &packed } else { table };
            let at = 44 + 20 * all.len() + data.len();
            dir.extend(tag);
            for n in [at, packed.len(), table.len(), 0] {
                dir.extend((n as u32).to_be_bytes());
            }
            data.extend(packed);
            data.resize(round4(data.len()), 0);
        }
        let mut out = b"wOFF\0\x01\0\0".to_vec();
        out.extend(((44 + dir.len() + data.len()) as u32).to_be_bytes());
        out.extend((all.len() as u16).to_be_bytes());
        out.resize(44, 0);
        [out, dir, data].concat()
    }

    fn base128(mut n: usize) -> Vec<u8> {
        let mut out = vec![n as u8 & 0x7f];
        while n > 0x7f {
            n >>= 7;
            out.insert(0, n as u8 & 0x7f | 0x80);
        }
        out
    }

    /// As it is, in the format of Brotli (RFC 7932 §9.2).
    fn stored(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, part) in data.chunks(1 << 16).enumerate() {
            // Not the last, a size of 16 bits, not compressed; before the first a window
            // of 4 MB.
            let head = (part.len() as u32 - 1) << 3 | 1 << 19;
            let head = if i == 0 { head << 4 | 0b1011 } else { head };
            out.extend(&head.to_le_bytes()[..3]);
            out.extend(part);
        }
        out.push(0b11); // the last, empty
        out
    }

    /// The tables of `fonts` one after the other, without transformations; more than
    /// one font makes a collection.
    pub(crate) fn pack2(fonts: &[&[u8]]) -> Vec<u8> {
        let (mut dir, mut data, mut sets, mut count) = (vec![], vec![], vec![], 0u8);
        for font in fonts {
            let mut all = tables(font);
            all.sort_by_key(|t| [b"glyf", b"loca"].iter().position(|g| **g == t.0));
            sets.push(all.len() as u8);
            sets.extend([0, 1, 0, 0]);
            for (tag, table) in all {
                let raw = matches!(&tag, b"glyf" | b"loca");
                dir.push(63 | if raw { 3 << 6 } else { 0 });
                dir.extend(tag);
                dir.extend(base128(table.len()));
                data.extend(table);
                sets.push(count);
                count += 1;
            }
        }
        if fonts.len() > 1 {
            dir.extend([0, 1, 0, 0, fonts.len() as u8]);
            dir.extend(sets);
        }
        let data = stored(&data);
        let kind = if fonts.len() > 1 { b"ttcf" } else { b"\0\x01\0\0" };
        let mut out = [&b"wOF2"[..], kind].concat();
        out.extend((round4(48 + dir.len() + data.len()) as u32).to_be_bytes());
        out.extend(u16::from(count).to_be_bytes());
        out.resize(20, 0);
        out.extend((data.len() as u32).to_be_bytes());
        out.resize(48, 0);
        out.extend(dir);
        out.extend(data);
        out.resize(round4(out.len()), 0);
        out
    }

    #[derive(Default, PartialEq, Debug)]
    struct Path(Vec<(u8, [f32; 4])>);

    impl OutlineBuilder for Path {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.push((0, [x, y, 0.0, 0.0]));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.push((1, [x, y, 0.0, 0.0]));
        }
        fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
            self.0.push((2, [x1, y1, x, y]));
        }
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn close(&mut self) {
            self.0.push((3, [0.0; 4]));
        }
    }

    /// The outlines and advances of the letters in a font.
    fn letters(font: &[u8]) -> Vec<(Path, Option<u16>, Option<i16>)> {
        let face = Face::parse(font, 0).unwrap();
        let of = |c| {
            let (glyph, mut path) = (face.glyph_index(c).unwrap(), Path::default());
            face.outline_glyph(glyph, &mut path);
            (path, face.glyph_hor_advance(glyph), face.glyph_hor_side_bearing(glyph))
        };
        (' '..='z').filter(|c| *c == ' ' || c.is_alphabetic()).chain(['é', 'Å']).map(of).collect()
    }

    #[test]
    fn unpacked_fonts_are_what_was_packed() {
        let want = letters(SERIF);
        assert_eq!(want.iter().filter(|l| !l.0 .0.is_empty()).count(), 54);
        // Transformed outlines and metrics.
        assert_eq!(letters(&unpack(LETTERS).unwrap()), want);
        for packed in [pack1(SERIF), pack2(&[SERIF])] {
            let font = unpack(&packed).unwrap();
            assert_eq!(tables(&font), tables(SERIF));
        }
        let mono: &[u8] = include_bytes!("../assets/DejaVuSansMono.ttf");
        let first = unpack(&pack2(&[SERIF, mono])).unwrap();
        assert_eq!(tables(&first), tables(SERIF));
    }

    /// Files that are not as the specifications have them, or too good.
    #[test]
    fn broken_and_bloated_files_are_refused() {
        let with = |file: &[u8], at: usize, bytes: &[u8]| {
            let mut file = file.to_vec();
            file[at..at + bytes.len()].copy_from_slice(bytes);
            unpack(&file).is_some()
        };
        let one = pack1(LETTERS_PLAIN.with(|p| p.clone()).as_slice());
        assert!(with(&one, 0, b"w"));
        assert!(!with(&one, 8, &1u32.to_be_bytes()), "another length");
        // The second table is where the first is; longer than it says.
        let first: [u8; 8] = one[48..56].try_into().unwrap();
        assert!(!with(&one, 48 + 20, &first), "tables over one another");
        assert!(!with(&one, 56, &0x7fff_ffffu32.to_be_bytes()), "2 GB");
        assert!(!with(LETTERS, 12, &0xffffu16.to_be_bytes()), "more tables than there are");
        assert!(!with(LETTERS, 20, &0xffff_ffffu32.to_be_bytes()), "data past the end");
        // A table of 200 MB in some bytes.
        let mut bomb = b"wOF2\0\x01\0\0".to_vec();
        bomb.extend([0, 0, 0, 64, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8]);
        bomb.resize(48, 0);
        bomb.push(0);
        bomb.extend(base128(200 << 20));
        bomb.resize(64, 0);
        assert!(unpack(&bomb).is_none());
    }

    thread_local! {
        static LETTERS_PLAIN: Vec<u8> = unpack(LETTERS).unwrap();
    }

    /// E152-M2: whatever is in a file, it is read in a moment and nothing breaks, nor
    /// when text is set in what comes out. `FONT_FILES` names other files to try, and
    /// `FONT_ROUNDS` how often.
    #[test]
    fn mutated_files_do_no_harm() {
        let plain = LETTERS_PLAIN.with(|p| p.clone());
        let mut files = vec![LETTERS.to_vec(), pack1(&plain), pack2(&[&plain, &plain]), plain];
        let more = std::env::var("FONT_FILES").unwrap_or_default();
        files.extend(more.split_whitespace().map(|f| std::fs::read(f).unwrap()));
        let rounds = std::env::var("FONT_ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(250);
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut random = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let (mut open, mut worst) = (0, std::time::Duration::ZERO);
        for file in &files {
            for round in 0..rounds {
                let mut bad = file.clone();
                match round % 4 {
                    // Cut off; noise in the headers; noise anywhere; a number set to an extreme.
                    0 => bad.truncate(random(file.len())),
                    1 | 2 => {
                        let (most, within) = if round % 4 == 1 { (4, 300) } else { (20, usize::MAX) };
                        for _ in 0..1 + random(most) {
                            bad[random(file.len().min(within))] = random(256) as u8;
                        }
                    }
                    _ => {
                        let at = random(file.len() - 4);
                        let v = [0u32, 1, 0x7fff, 0xffff, 0x7fff_ffff, u32::MAX][random(6)];
                        bad[at..at + 4].copy_from_slice(&v.to_be_bytes());
                    }
                }
                let start = std::time::Instant::now();
                open += usize::from(crate::font::draws_with(bad));
                worst = worst.max(start.elapsed());
            }
        }
        println!("{open} of {} were fonts; the slowest took {worst:?}", files.len() * rounds);
        assert!(open > 0 && worst.as_secs() < 20, "{worst:?}");
    }
}
