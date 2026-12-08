//! HEIF, HEIC and AVIF: the Exif, XMP and ICC profile of the primary image, found through the
//! item graph that isobmff parses.

use std::borrow::Cow;

use isobmff::{
    Association, Colour, EntityGroup, Extent, FourCc, Heif, Hvcc, Item, Metadata, PropValue,
    Property, Reference,
};

use super::{Container, Raw, be32, capped_copy, png};
use crate::budget::Budget;
use crate::{Error, Limit, Limits};

/// The `ftyp` brands of HEIF and AVIF still images and image sequences (major or compatible):
/// the HEIF and MIAF brands, the HEIC and HEVC ones, the AVIF ones and `mif3`, the brand of the
/// `mini` box. A file without any of them (an MP4 or MOV) is not read.
const BRANDS: &[&[u8]] = &[
    b"mif1", b"mif2", b"mif3", b"msf1", b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx",
    b"avif", b"avis", b"miaf",
];

/// [`Container::Heif`] or [`Container::Avif`] when `data` starts with an `ftyp` box that has one
/// of the [`BRANDS`]; AVIF when the brands include `avif` or `avis` or the minor version is
/// `avif` (a `mini` file). Only the `ftyp` box is looked at, and a box that runs past the end of
/// `data` is read as far as it goes.
pub(crate) fn detect(data: &[u8]) -> Option<Container> {
    if data.get(4..8)? != b"ftyp" {
        return None;
    }
    let size = usize::try_from(be32(data, 0)?).ok()?;
    let body = data.get(8..size.min(data.len()))?;
    let major = body.get(..4)?;
    let minor = body.get(4..8)?;
    let compatible = body.get(8..).unwrap_or_default().chunks_exact(4);
    let mut brands = std::iter::once(major).chain(compatible);
    if !brands.clone().any(|b| BRANDS.contains(&b)) {
        return None;
    }
    let avif = brands.any(|b| b == b"avif" || b == b"avis") || minor == b"avif";
    Some(if avif {
        Container::Avif
    } else {
        Container::Heif
    })
}

/// The Exif, XMP and ICC profile of the primary image of a HEIF, HEIC or AVIF file.
///
/// A file without items (a sequence with `moov` and no `meta`) is `UnknownFormat`; one with items
/// but no primary image gives no blocks. The isobmff calls get the budget that is left, and its
/// `max_metadata_bytes` is that budget too (a memory bound only): the Exif block (from the TIFF
/// header) and the XMP packet are then measured against `max_exif_bytes` and `max_xmp_bytes`, as
/// in a JPEG. What the parse keeps (the item graph) is charged after it is built. A damaged Exif
/// or XMP item gives no block of its own kind; the other blocks are still returned.
pub(crate) fn extract(
    data: &[u8],
    container: Container,
    limits: &Limits,
    budget: &Budget,
) -> Result<Raw, Error> {
    budget.check_cancel()?;
    let mut iso = isobmff::Limits {
        max_alloc: budget.remaining(),
        max_threads: limits.max_threads,
        max_boxes: limits.max_segments,
        max_metadata_bytes: budget.remaining(),
        ..isobmff::Limits::default()
    };
    let heif = isobmff::parse(data, &iso, budget.cancel()).map_err(map_error)?;
    if heif.items.is_empty() {
        return Err(Error::UnknownFormat);
    }
    // The graph is kept while the metadata is read.
    budget.charge(graph_bytes(&heif))?;
    let mut raw = Raw {
        container,
        exif: None,
        xmp: None,
        xmp_extended: None,
        icc: None,
    };
    let Some(item) = heif.item(heif.primary) else {
        return Ok(raw);
    };
    iso.max_alloc = budget.remaining();
    iso.max_metadata_bytes = iso.max_alloc;
    let (exif_id, xmp_id) = metadata_ids(&heif, item.id);
    let meta = match heif.metadata(data, item.id, &iso, budget.cancel()) {
        Ok(m) => m,
        Err(e) if !fatal(&e) => salvage(&heif, data, (exif_id, xmp_id), &iso, budget)?,
        Err(e) => return Err(map_error(e)),
    };
    // A multi-extent item comes back as an owned copy that isobmff charged to its own ledger:
    // charge it to ours too, before the copies below. It stays alive until this function ends.
    let held = |b: &Option<Cow<[u8]>>| match b {
        Some(Cow::Owned(v)) => v.capacity(),
        _ => 0,
    };
    budget.charge(held(&meta.exif).saturating_add(held(&meta.xmp)))?;
    // In a `mini` box the Exif and XMP items are deflate streams when this flag is set; a `mime`
    // item (the XMP of a `meta` file) says so in its `content_encoding`.
    let mini_deflated = heif.mini.as_ref().is_some_and(|m| m.exif_xmp_compressed);
    let xmp_deflated = mini_deflated
        || xmp_id
            .and_then(|id| heif.item(id))
            .is_some_and(|i| i.content_encoding.eq_ignore_ascii_case("deflate"));
    if let Some(b) = &meta.exif {
        raw.exif = block(
            b,
            mini_deflated,
            limits.max_exif_bytes,
            Limit::ExifBytes,
            budget,
        )?;
    }
    if let Some(b) = &meta.xmp {
        raw.xmp = block(
            b,
            xmp_deflated,
            limits.max_xmp_bytes,
            Limit::XmpBytes,
            budget,
        )?;
    }
    let icc = item.associations.iter().find_map(|a| {
        let p = heif.properties.get(usize::from(a.index).checked_sub(1)?)?;
        match &p.value {
            PropValue::Colr(Colour::Icc(e)) => Some(*e),
            _ => None,
        }
    });
    if let Some(b) = icc.and_then(|e| Heif::slice(data, e)) {
        raw.icc = Some(budget.copy(b)?);
    }
    Ok(raw)
}

/// A bound on the memory the item graph of `h` keeps: every vector and string of it, from the
/// counts (capacity beyond the length is not counted), the heap of the properties that own one at
/// the most 8 bytes per byte of the property, and the three sorted indexes.
fn graph_bytes(h: &Heif) -> usize {
    let mut n = size_of::<Heif>();
    let mut add = |len: usize, size: usize| n = n.saturating_add(len.saturating_mul(size));
    let mut refs_to = 0usize;
    let mut entities = 0usize;
    add(h.items.len(), size_of::<Item>());
    for it in &h.items {
        add(it.name.len(), 1);
        add(it.content_type.len(), 1);
        add(it.content_encoding.len(), 1);
        add(it.uri_type.len(), 1);
        if let Ok(e) = &it.data {
            add(e.len(), size_of::<Extent>());
        }
        add(it.associations.len(), size_of::<Association>());
    }
    add(h.properties.len(), size_of::<Property>());
    for p in &h.properties {
        let len = usize::try_from(p.range.length).unwrap_or(usize::MAX);
        match p.value {
            PropValue::Pixi { .. } | PropValue::AuxC { .. } | PropValue::Rref { .. } => {
                add(len, 8);
            }
            PropValue::Hvcc(_) => {
                add(len, 8);
                add(1, size_of::<Hvcc>());
            }
            _ => {}
        }
    }
    add(h.references.len(), size_of::<Reference>());
    for r in &h.references {
        add(r.to.len(), size_of::<u32>());
        refs_to = refs_to.saturating_add(r.to.len());
    }
    add(h.groups.len(), size_of::<EntityGroup>());
    for g in &h.groups {
        add(g.entities.len(), size_of::<u32>());
        entities = entities.saturating_add(g.entities.len());
    }
    add(h.other_boxes.len(), size_of::<(FourCc, Extent)>());
    add(h.iprp_other.len(), size_of::<(FourCc, Extent)>());
    add(h.items.len(), size_of::<(u32, u32)>());
    add(refs_to, 2 * size_of::<(u32, u32)>());
    add(entities, size_of::<(u32, u32, u32)>());
    n
}

/// The ids of the Exif item and the XMP item of image `id`: the lowest id of each kind among the
/// items that have a `cdsc` reference to it (the choice `Heif::metadata` makes).
fn metadata_ids(heif: &Heif, id: u32) -> (Option<u32>, Option<u32>) {
    let mut exif: Option<u32> = None;
    let mut xmp: Option<u32> = None;
    for r in &heif.references {
        if r.kind.0 != *b"cdsc" || !r.to.contains(&id) {
            continue;
        }
        let Some(it) = heif.item(r.from) else {
            continue;
        };
        let slot = if it.item_type.0 == *b"Exif" {
            &mut exif
        } else if it.item_type.0 == *b"mime" && it.content_type == "application/rdf+xml" {
            &mut xmp
        } else {
            continue;
        };
        *slot = Some(slot.map_or(it.id, |c| c.min(it.id)));
    }
    (exif, xmp)
}

/// An error that fails the call even when only one item is damaged: a limit, the allocator or
/// the cancel flag.
fn fatal(e: &isobmff::Error) -> bool {
    use isobmff::Error as E;
    matches!(e, E::LimitExceeded(_) | E::OutOfMemory | E::Cancelled)
}

/// The Exif and XMP items read one at a time, for when `Heif::metadata` failed on a damaged
/// item: an item that cannot be read gives `None`, any limit, memory or cancel error still fails.
fn salvage<'a>(
    heif: &Heif,
    data: &'a [u8],
    (exif, xmp): (Option<u32>, Option<u32>),
    iso: &isobmff::Limits,
    budget: &Budget,
) -> Result<Metadata<'a>, Error> {
    let get = |id: Option<u32>| -> Result<Option<Cow<'a, [u8]>>, Error> {
        let Some(id) = id else {
            return Ok(None);
        };
        match heif.item_bytes(data, id, iso, budget.cancel()) {
            Ok(b) => Ok(Some(b)),
            Err(e) if fatal(&e) => Err(map_error(e)),
            Err(_) => Ok(None),
        }
    };
    let exif = get(exif)?.and_then(|b| {
        // The Exif item of a `mini` box has no `exif_tiff_header_offset`.
        if heif.mini.is_some() {
            Some(b)
        } else {
            tiff_from(b)
        }
    });
    Ok(Metadata {
        exif,
        xmp: get(xmp)?,
    })
}

/// An Exif item payload from its TIFF header on: a big-endian offset, that many bytes, then the
/// header. `None` for a payload that is too short or an offset past its end.
fn tiff_from(b: Cow<'_, [u8]>) -> Option<Cow<'_, [u8]>> {
    let start = usize::try_from(be32(&b, 0)?)
        .ok()?
        .checked_add(4)
        .filter(|&s| s <= b.len())?;
    Some(match b {
        Cow::Borrowed(s) => Cow::Borrowed(s.get(start..)?),
        Cow::Owned(mut v) => {
            v.drain(..start);
            Cow::Owned(v)
        }
    })
}

/// A charged copy of an Exif or XMP item, inflated when it is compressed (`deflate` is the HTTP
/// content coding: zlib, RFC 1950; a stream that is not zlib is tried as raw deflate, RFC 1951);
/// `None` when the stream is unreadable.
fn block(
    bytes: &[u8],
    deflated: bool,
    cap: usize,
    limit: Limit,
    budget: &Budget,
) -> Result<Option<Vec<u8>>, Error> {
    if !deflated {
        return capped_copy(budget, bytes, cap, limit).map(Some);
    }
    match png::inflate(bytes, cap, limit, budget)? {
        Some(v) => Ok(Some(v)),
        None => png::inflate_raw(bytes, cap, limit, budget),
    }
}

/// An isobmff error as an exif-rs error. `max_metadata_bytes` is the memory left, so its limit
/// is the allocation limit; the other structural limits (boxes, depth, items, properties,
/// references, extents, grid tiles, pixels, meta bytes) are walk counts like the segments of a
/// JPEG. No text of the file is carried over.
fn map_error(e: isobmff::Error) -> Error {
    use isobmff::{Error as E, Limit as L};
    match e {
        E::UnknownFormat | E::NoMeta | E::NoMoov | E::Unsupported(_) => Error::UnknownFormat,
        E::Truncated | E::Io(_) => Error::Truncated,
        E::Malformed(what) => Error::Malformed(what),
        E::NoSuchItem(_) => Error::Malformed("item"),
        E::LimitExceeded(L::Alloc | L::MetadataBytes) => Error::LimitExceeded(Limit::Alloc),
        E::LimitExceeded(_) => Error::LimitExceeded(Limit::Segments),
        E::OutOfMemory => Error::OutOfMemory,
        E::Cancelled => Error::Cancelled,
    }
}
