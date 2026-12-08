//! HEIF, HEIC and AVIF: read through isobmff. The files are made with `isobmff::write_avif`
//! (the AV1 data is a stub: nothing here decodes it).

mod common;

use std::sync::atomic::AtomicBool;

use common::*;
use exif::{
    Container, Error, Keep, Limit, Limits, detect, extract, read, reset_orientation, strip,
};
use isobmff::{AvifColour, AvifImage, Orientation, write_avif};

const AV1C: [u8; 4] = [0x81, 0x00, 0x0C, 0x00];
const DATA: [u8; 4] = [0x12, 0x00, 0x0A, 0x00];
const TAKEN: &str = "2024:05:06 07:08:09";

fn entry(tag: u16, typ: u16, count: u32, value: u32) -> Vec<u8> {
    let mut e = tag.to_le_bytes().to_vec();
    e.extend_from_slice(&typ.to_le_bytes());
    e.extend_from_slice(&count.to_le_bytes());
    e.extend_from_slice(&value.to_le_bytes());
    e
}

/// A little-endian TIFF block: IFD0 with Orientation 6 and the Exif IFD pointer, and an Exif IFD
/// with DateTimeOriginal. No GPS.
fn tiff_block() -> Vec<u8> {
    let mut t = b"II*\0".to_vec();
    t.extend_from_slice(&8u32.to_le_bytes());
    // IFD0 at 8: 2 + 2 * 12 + 4 = 30 bytes, so the Exif IFD is at 38.
    t.extend_from_slice(&2u16.to_le_bytes());
    t.extend_from_slice(&entry(0x0112, 3, 1, 6));
    t.extend_from_slice(&entry(0x8769, 4, 1, 38));
    t.extend_from_slice(&0u32.to_le_bytes());
    // The Exif IFD at 38: 2 + 12 + 4 = 18 bytes, so the string is at 56.
    t.extend_from_slice(&1u16.to_le_bytes());
    t.extend_from_slice(&entry(0x9003, 2, 20, 56));
    t.extend_from_slice(&0u32.to_le_bytes());
    t.extend_from_slice(TAKEN.as_bytes());
    t.push(0);
    t
}

fn avif_with(
    exif: Option<&[u8]>,
    xmp: Option<&[u8]>,
    icc: Option<&[u8]>,
    orientation: Orientation,
) -> Vec<u8> {
    let image = AvifImage {
        width: 16,
        height: 8,
        av1c: &AV1C,
        data: &DATA,
        depth: 8,
        monochrome: false,
        colour: AvifColour { nclx: None, icc },
        orientation,
        alpha: None,
        exif,
        xmp,
    };
    write_avif(&image, &isobmff::Limits::default(), &AtomicBool::new(false)).unwrap()
}

fn avif(exif: Option<&[u8]>, xmp: Option<&[u8]>, icc: Option<&[u8]>) -> Vec<u8> {
    avif_with(exif, xmp, icc, Orientation::NONE)
}

/// The brands of a `write_avif` file are at 8 (major), 16, 20 and 24 (compatible), 4 bytes each.
fn with_brands(mut f: Vec<u8>, brands: [&[u8; 4]; 4]) -> Vec<u8> {
    for (at, b) in [8, 16, 20, 24].into_iter().zip(brands) {
        f[at..at + 4].copy_from_slice(b);
    }
    f
}

fn full() -> (Vec<u8>, Vec<u8>, String, Vec<u8>) {
    let tiff = tiff_block();
    let xmp = xmp_attr("6");
    let icc = b"synthetic icc profile bytes".to_vec();
    let f = avif(Some(&tiff), Some(xmp.as_bytes()), Some(&icc));
    (f, tiff, xmp, icc)
}

#[test]
fn avif_exif_xmp_icc() {
    let (f, tiff, xmp, icc) = full();
    assert_eq!(detect(&f), Some(Container::Avif));
    let raw = extract(&f, &limits(), &no_cancel()).unwrap();
    assert_eq!(raw.container, Container::Avif);
    assert_eq!(raw.exif.as_deref(), Some(tiff.as_slice()));
    assert_eq!(raw.xmp.as_deref(), Some(xmp.as_bytes()));
    assert_eq!(raw.icc.as_deref(), Some(icc.as_slice()));
    assert!(raw.xmp_extended.is_none());

    let meta = read(&f, &limits(), &no_cancel()).unwrap();
    assert_eq!(meta.raw, raw);
    let e = meta.exif.unwrap();
    assert_eq!(e.orientation(), Some(6));
    assert_eq!(e.capture_time().unwrap().date_time, TAKEN);
    assert!(meta.xmp.is_some());
}

#[test]
fn avif_each_block_alone() {
    let tiff = tiff_block();
    let xmp = xmp_plain();
    let raw = |f: &[u8]| extract(f, &limits(), &no_cancel()).unwrap();

    let r = raw(&avif(Some(&tiff), None, None));
    assert_eq!(r.exif.as_deref(), Some(tiff.as_slice()));
    assert!(r.xmp.is_none() && r.icc.is_none());

    let r = raw(&avif(None, Some(xmp.as_bytes()), None));
    assert_eq!(r.xmp.as_deref(), Some(xmp.as_bytes()));
    assert!(r.exif.is_none() && r.icc.is_none());

    let r = raw(&avif(None, None, Some(b"icc")));
    assert_eq!(r.icc.as_deref(), Some(&b"icc"[..]));
    assert!(r.exif.is_none() && r.xmp.is_none());
}

#[test]
fn avif_without_metadata() {
    let f = avif(None, None, None);
    let meta = read(&f, &limits(), &no_cancel()).unwrap();
    assert_eq!(meta.raw.container, Container::Avif);
    assert!(meta.raw.exif.is_none() && meta.raw.xmp.is_none() && meta.raw.icc.is_none());
    assert!(meta.exif.is_none() && meta.xmp.is_none());
}

#[test]
fn orientation_is_returned_as_stored() {
    // The file says irot 1 (90 degrees anticlockwise); the Exif says 6. Nothing maps one to the
    // other: the Exif value comes back as it is.
    let tiff = tiff_block();
    let f = avif_with(
        Some(&tiff),
        None,
        None,
        Orientation {
            irot: 1,
            imir: None,
        },
    );
    let meta = read(&f, &limits(), &no_cancel()).unwrap();
    assert_eq!(meta.exif.unwrap().orientation(), Some(6));
}

#[test]
fn heic_brand() {
    let (f, tiff, xmp, icc) = full();
    // heic major and compatible brands, then mif1 and miaf: the HEIC path.
    let heic = with_brands(f.clone(), [b"heic", b"heic", b"mif1", b"miaf"]);
    assert_eq!(detect(&heic), Some(Container::Heif));
    let raw = extract(&heic, &limits(), &no_cancel()).unwrap();
    assert_eq!(raw.container, Container::Heif);
    assert_eq!(raw.exif.as_deref(), Some(tiff.as_slice()));
    assert_eq!(raw.xmp.as_deref(), Some(xmp.as_bytes()));
    assert_eq!(raw.icc.as_deref(), Some(icc.as_slice()));
    let meta = read(&heic, &limits(), &no_cancel()).unwrap();
    assert_eq!(meta.exif.unwrap().orientation(), Some(6));

    // One HEIF brand among the compatible ones is enough; the AVIF brands make it AVIF.
    let compat = with_brands(f.clone(), [b"isom", b"mp41", b"msf1", b"iso2"]);
    assert_eq!(detect(&compat), Some(Container::Heif));
    let avis = with_brands(f, [b"isom", b"mp41", b"avis", b"iso2"]);
    assert_eq!(detect(&avis), Some(Container::Avif));
}

#[test]
fn mp4_like_files_are_not_read() {
    let (f, ..) = full();
    // An MP4 `ftyp` with the same `meta`: no HEIF brand, so it is not a HEIF file.
    let mp4 = with_brands(f, [b"isom", b"mp41", b"iso2", b"mp42"]);
    assert_eq!(detect(&mp4), None);
    assert_eq!(
        extract(&mp4, &limits(), &no_cancel()).map(|_| ()),
        Err(Error::UnknownFormat)
    );
    // An MP4 with no `meta` at all.
    let mut bare = 16u32.to_be_bytes().to_vec();
    bare.extend_from_slice(b"ftypisom\0\0\0\0");
    assert_eq!(detect(&bare), None);
    assert_eq!(
        read(&bare, &limits(), &no_cancel()).map(|_| ()),
        Err(Error::UnknownFormat)
    );
}

#[test]
fn ftyp_only() {
    let (f, ..) = full();
    // The 28-byte `ftyp` of a write_avif file and nothing after it: a HEIF brand, no `meta`.
    let only = &f[..28];
    assert_eq!(detect(only), Some(Container::Avif));
    assert_eq!(
        read(only, &limits(), &no_cancel()).map(|_| ()),
        Err(Error::UnknownFormat)
    );
}

#[test]
fn damaged_files_do_not_panic() {
    let (f, ..) = full();
    for i in 0..=16 {
        let cut = f.len() * i / 16;
        let r = read(&f[..cut], &limits(), &no_cancel());
        let ok = matches!(
            r,
            Ok(_) | Err(Error::UnknownFormat | Error::Truncated | Error::Malformed(_))
        );
        assert!(
            ok,
            "cut {i}/16: unexpected result class {:?}",
            r.as_ref().err().map(Error::class)
        );
        if i == 16 {
            assert!(r.is_ok());
        }
    }
    // One byte at a time over the first 200 bytes (`ftyp`, `meta` start) and a flipped byte.
    for cut in 0..200.min(f.len()) {
        let _ = read(&f[..cut], &limits(), &no_cancel());
    }
    let small = Limits {
        max_alloc: 1 << 20,
        ..limits()
    };
    for at in 0..f.len() {
        let mut g = f.clone();
        g[at] ^= 0xFF;
        let _ = read(&g, &small, &no_cancel());
    }
}

#[test]
fn limits_and_cancel() {
    let (f, tiff, xmp, _) = full();
    let lim = |l: Limits| read(&f, &l, &no_cancel()).map(|_| ());

    assert_eq!(
        lim(Limits {
            max_alloc: 1,
            ..limits()
        }),
        Err(Error::LimitExceeded(Limit::Alloc))
    );
    assert_eq!(
        lim(Limits {
            max_exif_bytes: tiff.len() - 1,
            ..limits()
        }),
        Err(Error::LimitExceeded(Limit::ExifBytes))
    );
    assert_eq!(
        lim(Limits {
            max_xmp_bytes: xmp.len() - 1,
            ..limits()
        }),
        Err(Error::LimitExceeded(Limit::XmpBytes))
    );
    // Exactly the size is within the limit.
    assert!(
        lim(Limits {
            max_exif_bytes: tiff.len(),
            max_xmp_bytes: xmp.len(),
            ..limits()
        })
        .is_ok()
    );

    let cancel = AtomicBool::new(true);
    assert_eq!(
        read(&f, &limits(), &cancel).map(|_| ()),
        Err(Error::Cancelled)
    );
}

#[test]
fn heif_is_read_only() {
    let (f, ..) = full();
    let heic = with_brands(f.clone(), [b"heic", b"heic", b"mif1", b"miaf"]);
    for file in [&f, &heic] {
        for keep in [Keep::default(), Keep::NONE] {
            assert_eq!(
                strip(file, keep, &limits(), &no_cancel()),
                Err(Error::UnknownFormat)
            );
        }
        assert_eq!(
            reset_orientation(file, &limits(), &no_cancel()),
            Err(Error::UnknownFormat)
        );
    }
}

#[test]
fn exif_and_xmp_limits_are_independent() {
    let tiff = tiff_block();
    let xmp = xmp_attr("6");
    let run = |f: &[u8], l: Limits| extract(f, &l, &no_cancel()).map(|_| ());

    // The Exif is measured from the TIFF header, against its own limit only.
    let exif_only = avif(Some(&tiff), None, None);
    assert_eq!(
        run(
            &exif_only,
            Limits {
                max_exif_bytes: tiff.len(),
                max_xmp_bytes: 1,
                ..limits()
            }
        ),
        Ok(())
    );
    assert_eq!(
        run(
            &exif_only,
            Limits {
                max_exif_bytes: tiff.len() - 1,
                max_xmp_bytes: 1,
                ..limits()
            }
        ),
        Err(Error::LimitExceeded(Limit::ExifBytes))
    );

    // The XMP likewise, whatever the Exif limit is.
    let xmp_only = avif(None, Some(xmp.as_bytes()), None);
    assert_eq!(
        run(
            &xmp_only,
            Limits {
                max_xmp_bytes: xmp.len(),
                max_exif_bytes: 1,
                ..limits()
            }
        ),
        Ok(())
    );
    assert_eq!(
        run(
            &xmp_only,
            Limits {
                max_xmp_bytes: xmp.len() - 1,
                max_exif_bytes: 1 << 20,
                ..limits()
            }
        ),
        Err(Error::LimitExceeded(Limit::XmpBytes))
    );
}

#[test]
fn max_segments_is_the_box_limit() {
    let (f, ..) = full();
    let l = Limits {
        max_segments: 1,
        ..limits()
    };
    assert_eq!(
        extract(&f, &l, &no_cancel()).map(|_| ()),
        Err(Error::LimitExceeded(Limit::Segments))
    );
}

#[test]
fn max_alloc_charges_the_item_graph() {
    let (f, tiff, xmp, icc) = full();
    let at = |a: usize| {
        let l = Limits {
            max_alloc: a,
            ..limits()
        };
        extract(&f, &l, &no_cancel()).map(|_| ())
    };
    // The least budget that works: below it the call is a clean Alloc limit, and it is more than
    // the three block copies, so the graph is charged too.
    let (mut lo, mut hi) = (0usize, 1usize << 20);
    assert_eq!(at(hi), Ok(()));
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if at(mid).is_ok() {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    assert_eq!(at(hi - 1), Err(Error::LimitExceeded(Limit::Alloc)));
    assert!(hi > tiff.len() + xmp.len() + icc.len());
}

#[test]
fn sequence_without_items_is_unknown_format() {
    for brand in [b"msf1", b"avis"] {
        let mut f = 16u32.to_be_bytes().to_vec();
        f.extend_from_slice(b"ftyp");
        f.extend_from_slice(brand);
        f.extend_from_slice(&[0; 4]);
        f.extend_from_slice(&8u32.to_be_bytes());
        f.extend_from_slice(b"moov");
        assert!(detect(&f).is_some());
        assert_eq!(
            extract(&f, &limits(), &no_cancel()).map(|_| ()),
            Err(Error::UnknownFormat)
        );
        assert_eq!(
            read(&f, &limits(), &no_cancel()).map(|_| ()),
            Err(Error::UnknownFormat)
        );
    }
}

fn find(f: &[u8], pat: &[u8]) -> usize {
    f.windows(pat.len()).position(|w| w == pat).unwrap()
}

#[test]
fn damaged_item_keeps_the_other_blocks() {
    let (f, tiff, xmp, icc) = full();

    // An `exif_tiff_header_offset` past the item: no Exif, the XMP and ICC are still there.
    let mut bad = f.clone();
    let at = find(&bad, b"II*\0") - 4;
    bad[at..at + 4].copy_from_slice(&[0xFF; 4]);
    let raw = extract(&bad, &limits(), &no_cancel()).unwrap();
    assert!(raw.exif.is_none());
    assert_eq!(raw.xmp.as_deref(), Some(xmp.as_bytes()));
    assert_eq!(raw.icc.as_deref(), Some(icc.as_slice()));
    assert!(read(&bad, &limits(), &no_cancel()).is_ok());

    // A file that ends inside the XMP item (the last item): the Exif and ICC are still there.
    let raw = extract(&f[..f.len() - 1], &limits(), &no_cancel()).unwrap();
    assert_eq!(raw.exif.as_deref(), Some(tiff.as_slice()));
    assert!(raw.xmp.is_none());
    assert_eq!(raw.icc.as_deref(), Some(icc.as_slice()));

    // A limit still fails the call.
    let l = Limits {
        max_xmp_bytes: xmp.len() - 1,
        ..limits()
    };
    assert_eq!(
        extract(&bad, &l, &no_cancel()).map(|_| ()),
        Err(Error::LimitExceeded(Limit::XmpBytes))
    );
}

/// One final stored deflate block (RFC 1951).
fn raw_stored(d: &[u8]) -> Vec<u8> {
    let n = u16::try_from(d.len()).unwrap();
    let mut v = vec![0x01];
    v.extend_from_slice(&n.to_le_bytes());
    v.extend_from_slice(&(!n).to_le_bytes());
    v.extend_from_slice(d);
    v
}

fn bump(f: &mut [u8], at: usize, by: u32) {
    let v = u32::from_be_bytes(f[at..at + 4].try_into().unwrap()) + by;
    f[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

/// Gives the XMP `infe` of a `write_avif` file the `content_encoding` `deflate`: 8 bytes are
/// added at the end of the `infe` (the last box of `iinf`), so the sizes of `infe`, `iinf` and
/// `meta` grow by 8 and so does every `iloc` offset (each entry: id, data reference, extent count,
/// then offset and length of 4 bytes, after the 12 bytes of the header and counts).
fn with_deflate_encoding(mut f: Vec<u8>) -> Vec<u8> {
    let end = find(&f, b"application/rdf+xml\0") + 20;
    let infe = f[..end].windows(4).rposition(|w| w == b"infe").unwrap() - 4;
    let iinf = find(&f, b"iinf") - 4;
    let iloc = find(&f, b"iloc");
    let count = usize::from(u16::from_be_bytes([f[iloc + 10], f[iloc + 11]]));
    for k in 0..count {
        bump(&mut f, iloc + 12 + 14 * k + 6, 8);
    }
    for at in [infe, iinf, 28] {
        bump(&mut f, at, 8);
    }
    let tail = f.split_off(end);
    f.extend_from_slice(b"deflate\0");
    f.extend_from_slice(&tail);
    f
}

#[test]
fn deflate_content_encoding_of_the_xmp_item() {
    let tiff = tiff_block();
    let xmp = xmp_attr("6");
    let raw_of = |item: &[u8], l: Limits| {
        let f = with_deflate_encoding(avif(Some(&tiff), Some(item), Some(b"icc")));
        extract(&f, &l, &no_cancel())
    };

    // zlib (the HTTP `deflate` coding), and raw deflate when it is not zlib.
    for item in [zlib_stored(xmp.as_bytes()), raw_stored(xmp.as_bytes())] {
        let raw = raw_of(&item, limits()).unwrap();
        assert_eq!(raw.xmp.as_deref(), Some(xmp.as_bytes()));
        assert_eq!(raw.exif.as_deref(), Some(tiff.as_slice()));
        assert_eq!(raw.icc.as_deref(), Some(&b"icc"[..]));
    }

    // Neither: no XMP block, the others stay.
    let raw = raw_of(&[0xFF; 16], limits()).unwrap();
    assert!(raw.xmp.is_none() && raw.exif.is_some());

    // The inflated size is held to `max_xmp_bytes`.
    let z = zlib_stored(xmp.as_bytes());
    let l = Limits {
        max_xmp_bytes: xmp.len() - 1,
        ..limits()
    };
    assert_eq!(
        raw_of(&z, l).map(|_| ()),
        Err(Error::LimitExceeded(Limit::XmpBytes))
    );

    // Without the encoding the bytes are the item as it is.
    let z = zlib_stored(xmp.as_bytes());
    let f = avif(None, Some(&z), None);
    let raw = extract(&f, &limits(), &no_cancel()).unwrap();
    assert_eq!(raw.xmp.as_deref(), Some(z.as_slice()));
}

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut b = u32::try_from(8 + body.len())
        .unwrap()
        .to_be_bytes()
        .to_vec();
    b.extend_from_slice(kind);
    b.extend_from_slice(body);
    b
}

fn full_box(kind: &[u8; 4], version: u8, flags: u8, body: &[u8]) -> Vec<u8> {
    bx(kind, &[&[version, 0, 0, flags][..], body].concat())
}

/// A HEIC whose primary item is a 1x1 `grid` (item 2) of one hidden `hvc1` tile (item 1). The
/// tile has a `colr` `prof` with `tile_icc`; the grid has one with `grid_icc` if given.
fn grid_heic(tile_icc: &[u8], grid_icc: Option<&[u8]>) -> Vec<u8> {
    let ftyp = bx(b"ftyp", b"mif1\0\0\0\0mif1heic");
    let hdlr = full_box(b"hdlr", 0, 0, b"\0\0\0\0pict\0\0\0\0\0\0\0\0\0\0\0\0\0");
    let pitm = full_box(b"pitm", 0, 0, &2u16.to_be_bytes());
    let infe = |id: u16, kind: &[u8; 4], flags: u8| {
        full_box(
            b"infe",
            2,
            flags,
            &[&id.to_be_bytes()[..], &[0, 0], kind, b"\0"].concat(),
        )
    };
    let iinf = full_box(
        b"iinf",
        0,
        0,
        &[
            &2u16.to_be_bytes()[..],
            &infe(1, b"hvc1", 1),
            &infe(2, b"grid", 0),
        ]
        .concat(),
    );
    // iloc v1, offset and length 4 bytes, no base offset: both items in `idat` (method 1).
    let loc = |id: u16, off: u32, len: u32| {
        [
            &id.to_be_bytes()[..],
            &[0, 1, 0, 0, 0, 1],
            &off.to_be_bytes(),
            &len.to_be_bytes(),
        ]
        .concat()
    };
    let iloc = full_box(
        b"iloc",
        1,
        0,
        &[&[0x44, 0x00, 0, 2][..], &loc(1, 8, 4), &loc(2, 0, 8)].concat(),
    );
    let idat = bx(b"idat", &[0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1]);
    let iref = full_box(b"iref", 0, 0, &bx(b"dimg", &[0, 2, 0, 1, 0, 1]));
    let mut ipco = bx(b"colr", &[b"prof", tile_icc].concat());
    ipco.extend(full_box(b"ispe", 0, 0, &[0, 0, 0, 1, 0, 0, 0, 1]));
    let mut grid_props = vec![0x02];
    if let Some(icc) = grid_icc {
        ipco.extend(bx(b"colr", &[b"prof", icc].concat()));
        grid_props.push(0x83);
    }
    let mut ipma = vec![0, 0, 0, 2, 0, 1, 2, 0x81, 0x02, 0, 2];
    ipma.push(u8::try_from(grid_props.len()).unwrap());
    ipma.extend(grid_props);
    let iprp = bx(
        b"iprp",
        &[bx(b"ipco", &ipco), full_box(b"ipma", 0, 0, &ipma)].concat(),
    );
    let meta = full_box(
        b"meta",
        0,
        0,
        &[hdlr, pitm, iinf, iloc, idat, iref, iprp].concat(),
    );
    [ftyp, meta].concat()
}

#[test]
fn grid_without_colr_takes_the_icc_of_its_first_tile() {
    let f = grid_heic(b"tile icc", None);
    assert_eq!(detect(&f), Some(Container::Heif));
    let raw = extract(&f, &limits(), &no_cancel()).unwrap();
    assert_eq!(raw.icc.as_deref(), Some(&b"tile icc"[..]));
    assert!(raw.exif.is_none() && raw.xmp.is_none());

    let f = grid_heic(b"tile icc", Some(b"grid icc"));
    let raw = extract(&f, &limits(), &no_cancel()).unwrap();
    assert_eq!(raw.icc.as_deref(), Some(&b"grid icc"[..]));
}
