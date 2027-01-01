//! PNG: the chunks from the signature to IEND, and the rewrite of them.

use std::ops::Range;

use super::{
    Container, EXIF_PREFIX, PNG_SIG, Raw, Walk, Want, XMP_SIG, be32, capped_copy, exif_body,
    out_vec, splice_one, xmp_span,
};
use crate::budget::Budget;
use crate::crc32::crc32;
use crate::rewrite::{MIN_EXIF_LEN, kept_exif, reset_exif_in_place};
use crate::{Error, Keep, Limit, Limits};

const XMP_KEYWORD: &[u8] = b"XML:com.adobe.xmp";

/// One chunk: `start..end` is the whole chunk (length, type, data, CRC), `dstart..dend` its data.
#[derive(Clone, Copy)]
struct Chunk {
    kind: [u8; 4],
    start: usize,
    dstart: usize,
    dend: usize,
    end: usize,
}

impl Chunk {
    fn data<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        data.get(self.dstart..self.dend).unwrap_or_default()
    }
}

enum Item {
    Chunk(Chunk),
    /// IEND was the last chunk.
    Done,
    /// The data ends inside a chunk or before IEND.
    Trunc,
    /// A chunk length over 2^31-1.
    Bad,
}

struct Chunks<'a, 'b> {
    data: &'a [u8],
    pos: usize,
    done: bool,
    walk: Walk<'a, 'b>,
}

impl<'a, 'b> Chunks<'a, 'b> {
    fn new(data: &'a [u8], limits: &'a Limits, budget: &'a Budget<'b>) -> Self {
        Self {
            data,
            pos: PNG_SIG.len(),
            done: false,
            walk: Walk::new(limits, budget),
        }
    }

    fn step(&mut self) -> Result<Item, Error> {
        if self.done {
            return Ok(Item::Done);
        }
        self.walk.tick()?;
        let d = self.data;
        let start = self.pos;
        let Some(len) = be32(d, start) else {
            return Ok(Item::Trunc);
        };
        if len > 0x7FFF_FFFF {
            return Ok(Item::Bad);
        }
        let Some(kind) = d
            .get(start + 4..start + 8)
            .and_then(|k| <[u8; 4]>::try_from(k).ok())
        else {
            return Ok(Item::Trunc);
        };
        let dstart = start + 8;
        let Some(end) = dstart
            .checked_add(len as usize)
            .and_then(|e| e.checked_add(4))
        else {
            return Ok(Item::Trunc);
        };
        let dend = end - 4;
        if end > d.len() {
            return Ok(Item::Trunc);
        }
        self.pos = end;
        self.done = kind == *b"IEND";
        Ok(Item::Chunk(Chunk {
            kind,
            start,
            dstart,
            dend,
            end,
        }))
    }
}

/// `d` split at its first NUL: the bytes before it and the bytes after it.
fn split_nul(d: &[u8]) -> Option<(&[u8], &[u8])> {
    let i = d.iter().position(|&b| b == 0)?;
    Some((d.get(..i)?, d.get(i + 1..)?))
}

/// An iTXt chunk: the keyword, whether the text is compressed, and where the text starts.
struct ITxt<'a> {
    keyword: &'a [u8],
    compressed: bool,
    method: u8,
    text_start: usize,
}

fn itxt(d: &[u8]) -> Option<ITxt<'_>> {
    let (keyword, r) = split_nul(d)?;
    let [flag, method, r @ ..] = r else {
        return None;
    };
    let (_language, r) = split_nul(r)?;
    let (_translated, r) = split_nul(r)?;
    Some(ITxt {
        keyword,
        compressed: *flag == 1,
        method: *method,
        text_start: d.len() - r.len(),
    })
}

/// What an ImageMagick raw profile chunk holds, by its keyword (the ones ExifTool reads).
#[derive(Clone, Copy)]
enum Profile {
    /// `Raw profile type exif` or `APP1`: EXIF (`Exif\0\0` or a TIFF header) or APP1 XMP.
    App1,
    /// `Raw profile type xmp`.
    Xmp,
    /// `Raw profile type icc` or `icm`.
    Icc,
}

fn profile_kind(keyword: &[u8]) -> Option<Profile> {
    match keyword {
        b"Raw profile type exif" | b"Raw profile type APP1" => Some(Profile::App1),
        b"Raw profile type xmp" => Some(Profile::Xmp),
        b"Raw profile type icc" | b"Raw profile type icm" => Some(Profile::Icc),
        _ => None,
    }
}

/// Inflates a zlib stream under the remaining budget and `cap`. `None` when the stream is
/// unreadable. The output is charged: the decoder grows its buffer up to twice the output, so
/// the whole capacity is charged, then the buffer is shrunk to the output and the rest given
/// back.
pub(crate) fn inflate(
    src: &[u8],
    cap: usize,
    cap_limit: Limit,
    budget: &Budget,
) -> Result<Option<Vec<u8>>, Error> {
    inflate_as(src, cap, cap_limit, budget, false)
}

/// As [`inflate`], for a raw deflate stream (RFC 1951, no zlib header or checksum).
pub(crate) fn inflate_raw(
    src: &[u8],
    cap: usize,
    cap_limit: Limit,
    budget: &Budget,
) -> Result<Option<Vec<u8>>, Error> {
    inflate_as(src, cap, cap_limit, budget, true)
}

fn inflate_as(
    src: &[u8],
    cap: usize,
    cap_limit: Limit,
    budget: &Budget,
    raw: bool,
) -> Result<Option<Vec<u8>>, Error> {
    let rem = budget.remaining();
    let max = rem.min(cap);
    let lim = deflate::Limits {
        max_output: max,
        max_alloc: max,
    };
    let out = if raw {
        deflate::decode_limit(src, usize::MAX, &lim, budget.cancel())
    } else {
        deflate::zlib::decode_limit(src, usize::MAX, &lim, budget.cancel())
    };
    match out {
        Ok(mut v) => {
            let held = v.capacity();
            budget.charge(held)?;
            v.shrink_to_fit();
            budget.release(held.saturating_sub(v.capacity()));
            Ok(Some(v))
        }
        Err(deflate::Error::OutputLimit) => Err(Error::LimitExceeded(if cap <= rem {
            cap_limit
        } else {
            Limit::Alloc
        })),
        Err(deflate::Error::AllocLimit) => Err(Error::LimitExceeded(Limit::Alloc)),
        Err(deflate::Error::OutOfMemory) => Err(Error::OutOfMemory),
        Err(deflate::Error::Cancelled) => Err(Error::Cancelled),
        Err(_) => Ok(None),
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Decodes ImageMagick raw profile text (`\n<name>\n<spaces><decimal length>\n<hex lines>`).
/// `None` when the text is not one (or holds fewer hex digits than the length says). A length
/// over `cap` is `LimitExceeded(cap_limit)`.
fn raw_profile(
    text: &[u8],
    cap: usize,
    cap_limit: Limit,
    budget: &Budget,
) -> Result<Option<Vec<u8>>, Error> {
    let mut i = 0;
    while text.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    while text.get(i).is_some_and(|b| !b.is_ascii_whitespace()) {
        i += 1;
    }
    while text.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    let mut n = 0usize;
    let mut digits = false;
    while let Some(&b) = text.get(i) {
        if !b.is_ascii_digit() {
            break;
        }
        n = n.saturating_mul(10).saturating_add(usize::from(b - b'0'));
        digits = true;
        i += 1;
    }
    if !digits || n == 0 {
        return Ok(None);
    }
    if n > cap {
        return Err(Error::LimitExceeded(cap_limit));
    }
    if n > text.len().saturating_sub(i) / 2 {
        return Ok(None);
    }
    let mut out = budget.vec::<u8>(n)?;
    let mut hi: Option<u8> = None;
    for &b in text.get(i..).unwrap_or_default() {
        if b.is_ascii_whitespace() {
            continue;
        }
        let Some(v) = hex_val(b) else { break };
        match hi.take() {
            None => hi = Some(v),
            Some(h) => {
                out.push((h << 4) | v);
                if out.len() == n {
                    break;
                }
            }
        }
    }
    if out.len() != n {
        budget.release(n);
        return Ok(None);
    }
    Ok(Some(out))
}

/// The bytes of a raw profile chunk whose text is `body` (inflated when `compressed`).
fn profile_from(
    body: &[u8],
    compressed: bool,
    cap: usize,
    cap_limit: Limit,
    budget: &Budget,
) -> Result<Option<Vec<u8>>, Error> {
    if !compressed {
        return raw_profile(body, cap, cap_limit, budget);
    }
    // Two hex digits a byte, and the line breaks (ImageMagick: one per 36 bytes).
    let text_cap = cap
        .saturating_mul(2)
        .saturating_add(cap / 16)
        .saturating_add(1024);
    let Some(text) = inflate(body, text_cap, cap_limit, budget)? else {
        return Ok(None);
    };
    let r = raw_profile(&text, cap, cap_limit, budget);
    budget.release(text.len());
    r
}

/// A text chunk (`tEXt`, `zTXt`, or `iTXt` with compression method 0): the keyword, the text,
/// and whether the text is zlib data.
fn text_chunk<'a>(kind: &[u8; 4], d: &'a [u8]) -> Option<(&'a [u8], &'a [u8], bool)> {
    match kind {
        b"tEXt" => split_nul(d).map(|(k, t)| (k, t, false)),
        b"zTXt" => match split_nul(d)? {
            (k, [0, z @ ..]) => Some((k, z, true)),
            _ => None,
        },
        b"iTXt" => {
            let t = itxt(d).filter(|t| !t.compressed || t.method == 0)?;
            Some((t.keyword, d.get(t.text_start..)?, t.compressed))
        }
        _ => None,
    }
}

pub(crate) fn extract(
    data: &[u8],
    limits: &Limits,
    budget: &Budget,
    want: Want,
) -> Result<Raw, Error> {
    let mut raw = Raw {
        container: Container::Png,
        exif: None,
        xmp: None,
        xmp_extended: None,
        icc: None,
    };
    let (mut exif_chunk, mut iccp_chunk) = (false, false);
    let mut chunks = Chunks::new(data, limits, budget);
    while let Item::Chunk(c) = chunks.step()? {
        let d = c.data(data);
        match &c.kind {
            b"eXIf" if want.exif && !exif_chunk => {
                let v = capped_copy(
                    budget,
                    exif_body(d),
                    limits.max_exif_bytes,
                    Limit::ExifBytes,
                )?;
                if let Some(old) = raw.exif.replace(v) {
                    budget.release(old.len());
                }
                exif_chunk = true;
            }
            b"iCCP" if want.icc && !iccp_chunk => {
                let Some((_name, r)) = split_nul(d) else {
                    continue;
                };
                let [0, z @ ..] = r else { continue };
                if let Some(v) = inflate(z, usize::MAX, Limit::Alloc, budget)? {
                    if let Some(old) = raw.icc.replace(v) {
                        budget.release(old.len());
                    }
                    iccp_chunk = true;
                }
            }
            kind => {
                let Some((keyword, body, compressed)) = text_chunk(kind, d) else {
                    continue;
                };
                if keyword == XMP_KEYWORD {
                    if want.xmp && raw.xmp.is_none() {
                        raw.xmp = if compressed {
                            inflate(body, limits.max_xmp_bytes, Limit::XmpBytes, budget)?
                        } else {
                            Some(capped_copy(
                                budget,
                                body,
                                limits.max_xmp_bytes,
                                Limit::XmpBytes,
                            )?)
                        };
                    }
                } else if let Some(p) = profile_kind(keyword) {
                    profile_into(&mut raw, p, body, compressed, limits, budget, want)?;
                }
            }
        }
    }
    Ok(raw)
}

/// Decodes a raw profile chunk into the empty slot of `raw` it belongs to (the first one
/// wins; `eXIf` and `iCCP` replace it later).
fn profile_into(
    raw: &mut Raw,
    p: Profile,
    body: &[u8],
    compressed: bool,
    limits: &Limits,
    budget: &Budget,
    want: Want,
) -> Result<(), Error> {
    let exif_free = want.exif && raw.exif.is_none();
    let xmp_free = want.xmp && raw.xmp.is_none();
    let (free, cap, cap_limit) = match p {
        // The `Exif\0\0` prefix is not part of the block; the length is checked again below.
        Profile::App1 => (
            exif_free || xmp_free,
            limits.max_exif_bytes.saturating_add(EXIF_PREFIX.len()),
            Limit::ExifBytes,
        ),
        Profile::Xmp => (xmp_free, limits.max_xmp_bytes, Limit::XmpBytes),
        Profile::Icc => (want.icc && raw.icc.is_none(), usize::MAX, Limit::Alloc),
    };
    if !free {
        return Ok(());
    }
    let Some(mut v) = profile_from(body, compressed, cap, cap_limit, budget)? else {
        return Ok(());
    };
    match p {
        Profile::Xmp => raw.xmp = Some(v),
        Profile::Icc => raw.icc = Some(v),
        Profile::App1 => {
            let n = v.len();
            let prefix = if v.starts_with(EXIF_PREFIX) {
                EXIF_PREFIX.len()
            } else {
                0
            };
            if n - prefix > limits.max_exif_bytes {
                return Err(Error::LimitExceeded(Limit::ExifBytes));
            }
            if exif_free && v.starts_with(EXIF_PREFIX) {
                v.drain(..EXIF_PREFIX.len()).for_each(drop);
                raw.exif = Some(v);
            } else if exif_free && (v.starts_with(b"II*\0") || v.starts_with(b"MM\0*")) {
                raw.exif = Some(v);
            } else if xmp_free && v.starts_with(XMP_SIG) {
                if n - XMP_SIG.len() > limits.max_xmp_bytes {
                    return Err(Error::LimitExceeded(Limit::XmpBytes));
                }
                v.drain(..XMP_SIG.len()).for_each(drop);
                raw.xmp = Some(v);
            } else {
                budget.release(n);
            }
        }
    }
    Ok(())
}

/// The minimal EXIF block for `keep.orientation`: from the block [`extract`] gives (`eXIf` wins
/// over a raw profile) when it has a valid IFD0 Orientation, else from the first `eXIf` or raw
/// EXIF profile chunk, in file order, that has one; `strip` drops them all.
fn kept_orientation(
    data: &[u8],
    limits: &Limits,
    budget: &Budget,
) -> Result<Option<[u8; MIN_EXIF_LEN]>, Error> {
    let first = extract(data, limits, budget, Want::EXIF)?.exif;
    if let Some(t) = kept_exif(first, limits, budget)? {
        return Ok(Some(t));
    }
    let mut chunks = Chunks::new(data, limits, budget);
    while let Item::Chunk(c) = chunks.step()? {
        let d = c.data(data);
        let block = if c.kind == *b"eXIf" {
            Some(capped_copy(
                budget,
                exif_body(d),
                limits.max_exif_bytes,
                Limit::ExifBytes,
            )?)
        } else if let Some((keyword, body, compressed)) = text_chunk(&c.kind, d)
            && let Some(p @ Profile::App1) = profile_kind(keyword)
        {
            let mut raw = Raw {
                container: Container::Png,
                exif: None,
                xmp: None,
                xmp_extended: None,
                icc: None,
            };
            profile_into(&mut raw, p, body, compressed, limits, budget, Want::EXIF)?;
            raw.exif
        } else {
            None
        };
        if let Some(t) = kept_exif(block, limits, budget)? {
            return Ok(Some(t));
        }
    }
    Ok(None)
}

fn put_exif(out: &mut Vec<u8>, pending: &mut Option<[u8; MIN_EXIF_LEN]>) {
    if let Some(t) = pending.take() {
        out.extend_from_slice(&[0, 0, 0, 26]);
        out.extend_from_slice(b"eXIf");
        out.extend_from_slice(&t);
        out.extend_from_slice(&crc32(&[&b"eXIf"[..], &t[..]]).to_be_bytes());
    }
}

fn keep_chunk(kind: &[u8; 4], d: &[u8], keep: Keep) -> bool {
    match kind {
        b"IHDR" | b"PLTE" | b"IDAT" | b"IEND" | b"tRNS" | b"cHRM" | b"gAMA" | b"sBIT" | b"sRGB"
        | b"cICP" | b"mDCV" | b"cLLI" | b"bKGD" | b"hIST" | b"pHYs" | b"sPLT" | b"acTL"
        | b"fcTL" | b"fdAT" => true,
        b"iCCP" => keep.icc,
        // Text is metadata (XMP, raw EXIF / XMP profiles, comments), except an ICC profile
        // stored as ImageMagick raw profile text.
        b"tEXt" | b"zTXt" | b"iTXt" => {
            keep.icc
                && text_chunk(kind, d)
                    .is_some_and(|(k, _, _)| matches!(profile_kind(k), Some(Profile::Icc)))
        }
        // EXIF (`zxIf` / `zXIf`: the once-proposed compressed EXIF chunks) and the
        // modification time.
        b"eXIf" | b"zxIf" | b"zXIf" | b"tIME" => false,
        // Every other chunk (private, C2PA `caBX`, gain map, ...), as stored and in place.
        _ => keep.unknown,
    }
}

pub(crate) fn strip(
    data: &[u8],
    keep: Keep,
    limits: &Limits,
    budget: &Budget,
) -> Result<Vec<u8>, Error> {
    let mut pending = if keep.orientation {
        kept_orientation(data, limits, budget)?
    } else {
        None
    };
    let mut out = out_vec(budget, data.len())?;
    out.extend_from_slice(&PNG_SIG);
    let mut chunks = Chunks::new(data, limits, budget);
    loop {
        match chunks.step()? {
            Item::Chunk(c) => {
                // Before Apple's iDOT too: it holds the offset of the first IDAT from itself.
                if c.kind == *b"iDOT" || c.kind == *b"IDAT" || c.kind == *b"IEND" {
                    put_exif(&mut out, &mut pending);
                }
                if keep_chunk(&c.kind, c.data(data), keep) {
                    out.extend_from_slice(data.get(c.start..c.end).unwrap_or_default());
                }
            }
            Item::Done => {
                if keep.trailing {
                    out.extend_from_slice(data.get(chunks.pos..).unwrap_or_default());
                }
                return Ok(out);
            }
            Item::Trunc => return Err(Error::Truncated),
            Item::Bad => return Err(Error::Malformed("png chunk length")),
        }
    }
}

/// Writes the CRC of the chunk at `start` whose data ends at `dend` (type and data are
/// checksummed; the CRC field follows the data).
fn fix_crc(out: &mut [u8], start: usize, dend: usize) {
    let Some(crc) = out.get(start + 4..dend).map(|b| crc32(&[b])) else {
        return;
    };
    if let Some(d) = out.get_mut(dend..dend + 4) {
        d.copy_from_slice(&crc.to_be_bytes());
    }
}

pub(crate) fn reset(data: &[u8], limits: &Limits, budget: &Budget) -> Result<Vec<u8>, Error> {
    let mut exif: Option<Chunk> = None;
    let mut xmp: Option<(Chunk, Range<usize>)> = None;
    let mut xmp_seen = false;
    let mut chunks = Chunks::new(data, limits, budget);
    while let Item::Chunk(c) = chunks.step()? {
        if c.kind == *b"eXIf" && exif.is_none() {
            exif = Some(c);
        } else if !xmp_seen
            && let Some((keyword, text, compressed)) = text_chunk(&c.kind, c.data(data))
            && keyword == XMP_KEYWORD
        {
            xmp_seen = true;
            if !compressed {
                // The text runs to the end of the chunk data.
                let base = c.dend - text.len();
                if let Some(r) = xmp_span(text, limits, budget)? {
                    xmp = Some((c, base + r.start..base + r.end));
                }
            }
        }
    }
    let mut out = out_vec(budget, data.len())?;
    out.extend_from_slice(data);
    // A chunk is rewritten (and its CRC recomputed) only when a byte of its data changes.
    if let Some(c) = exif
        && out
            // The block read parses: one `Exif\0\0` prefix is removed here, as in extract.
            .get_mut(c.dend - exif_body(c.data(data)).len()..c.dend)
            .is_some_and(reset_exif_in_place)
    {
        fix_crc(&mut out, c.start, c.dend);
    }
    if let Some((c, span)) = xmp.filter(|(_, s)| data.get(s.clone()) != Some(&b"1"[..])) {
        let new_dend = c.dend - span.len() + 1;
        let new_len = u32::try_from(new_dend - c.dstart)
            .ok()
            .filter(|&n| n <= 0x7FFF_FFFF)
            .ok_or(Error::Malformed("png chunk length"))?;
        splice_one(&mut out, span);
        if let Some(d) = out.get_mut(c.start..c.start + 4) {
            d.copy_from_slice(&new_len.to_be_bytes());
        }
        fix_crc(&mut out, c.start, new_dend);
    }
    Ok(out)
}
