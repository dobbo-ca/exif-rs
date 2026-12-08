//! HEIF, HEIC and AVIF: the Exif, XMP and ICC profile of the primary image, found through the
//! item graph that isobmff parses.

use isobmff::{Colour, Heif, PropValue};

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
    if !brands.clone().any(|b| BRANDS.iter().any(|s| *s == b)) {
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
/// A file without a primary image (a sequence, no `pitm`) gives no blocks. The isobmff walk
/// gets the budget that is left; the item graph it returns is charged after it is built.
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
        max_metadata_bytes: limits.max_exif_bytes.max(limits.max_xmp_bytes),
        ..isobmff::Limits::default()
    };
    let err = |e| map_error(e, limits);
    let heif = isobmff::parse(data, &iso, budget.cancel()).map_err(err)?;
    // The graph is kept while the metadata is read: charge its items and properties.
    budget.charge(
        heif.items
            .len()
            .saturating_mul(size_of::<isobmff::Item>())
            .saturating_add(
                heif.properties
                    .len()
                    .saturating_mul(size_of::<isobmff::Property>()),
            ),
    )?;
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
    let meta = heif
        .metadata(data, item.id, &iso, budget.cancel())
        .map_err(err)?;
    // In a `mini` box the Exif and XMP items are deflate streams when this flag is set.
    let deflated = heif.mini.as_ref().is_some_and(|m| m.exif_xmp_compressed);
    if let Some(b) = &meta.exif {
        raw.exif = block(b, deflated, limits.max_exif_bytes, Limit::ExifBytes, budget)?;
    }
    if let Some(b) = &meta.xmp {
        raw.xmp = block(b, deflated, limits.max_xmp_bytes, Limit::XmpBytes, budget)?;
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

/// A charged copy of an Exif or XMP item, inflated (zlib, the HTTP `deflate` coding) when it
/// is compressed; `None` when the stream is unreadable.
fn block(
    bytes: &[u8],
    deflated: bool,
    cap: usize,
    limit: Limit,
    budget: &Budget,
) -> Result<Option<Vec<u8>>, Error> {
    if deflated {
        png::inflate(bytes, cap, limit, budget)
    } else {
        capped_copy(budget, bytes, cap, limit).map(Some)
    }
}

/// An isobmff error as an exif-rs error. `max_metadata_bytes` was the larger of the two byte
/// limits, so that limit is reported as the one that is not smaller; the structural limits
/// (boxes, depth, items, properties, references, extents, grid tiles, pixels, meta bytes) are
/// walk counts like the segments of a JPEG. No text of the file is carried over.
fn map_error(e: isobmff::Error, limits: &Limits) -> Error {
    use isobmff::{Error as E, Limit as L};
    match e {
        E::UnknownFormat | E::NoMeta | E::NoMoov | E::Unsupported(_) => Error::UnknownFormat,
        E::Truncated | E::Io(_) => Error::Truncated,
        E::Malformed(what) => Error::Malformed(what),
        E::NoSuchItem(_) => Error::Malformed("item"),
        E::LimitExceeded(L::Alloc) => Error::LimitExceeded(Limit::Alloc),
        E::LimitExceeded(L::MetadataBytes) => {
            Error::LimitExceeded(if limits.max_exif_bytes >= limits.max_xmp_bytes {
                Limit::ExifBytes
            } else {
                Limit::XmpBytes
            })
        }
        E::LimitExceeded(_) => Error::LimitExceeded(Limit::Segments),
        E::OutOfMemory => Error::OutOfMemory,
        E::Cancelled => Error::Cancelled,
    }
}
