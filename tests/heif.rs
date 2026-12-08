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
