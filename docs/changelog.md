# Changelog

## Unreleased

Fixes:

- `strip` without `keep.mpf_images` kept an MPF image, with its metadata, when two MP entries
  named it.
- `reset_orientation` of a WebP whose RIFF size does not count the pad byte of the last chunk
  added a second pad byte, and a following `strip` could then keep EXIF that came after it. An
  XMP orientation that is already `1` is no longer rewritten.
- `reset_orientation` of a PNG or WebP EXIF block with a doubled `Exif\0\0` prefix changes the
  orientation that `read` reports.
- `strip` with `keep.orientation` of a PNG looks at every EXIF block it drops, not only the
  first one.
- A PNG raw profile of up to `max_exif_bytes` or `max_xmp_bytes` is no longer refused for the
  line breaks of its compressed hex text, or for its `Exif\0\0` prefix.

HEIF, HEIC and AVIF are read (read only), through isobmff.

- `read`, `extract` and `detect` accept whole HEIF, HEIC and AVIF files (an `ftyp` box with a
  still-image brand) and return the Exif, XMP and ICC profile of the primary image: its first
  `cdsc` Exif item, its first `cdsc` XMP item and its first ICC `colr` property (a `grid`
  without one takes that of its first tile). Other images and further items are not read. In a `mini` box the deflate-encoded Exif and XMP items are
  inflated. Before this, such a file was `Error::UnknownFormat`.
- HEIF limits: `max_segments` is the isobmff box limit; `max_exif_bytes` and `max_xmp_bytes` are
  applied to the blocks as in JPEG; `max_alloc` covers the isobmff parse and the item graph it
  keeps (docs/limits.md). A damaged Exif or XMP item no longer fails the call: the other
  blocks are returned. A `deflate` `content_encoding` on the XMP item is inflated (zlib, then raw
  deflate). A file with a HEIF brand and no items (a `moov` sequence) is `UnknownFormat`.
- New dependency `isobmff` (dobbo-ca/isobmff-rs, pinned by rev; docs/dependencies.md). Its limits
  are set from `Limits` and its errors mapped to ours (docs/limits.md).
- New `Container::Heif` and `Container::Avif` variants (an exhaustive `match` on `Container`
  needs two more arms).
- `strip` and `reset_orientation` refuse HEIF and AVIF with `Error::UnknownFormat`: originals are
  never rewritten.
- The Exif Orientation of a HEIF or AVIF file is returned as stored. These files are displayed by
  their `irot` and `imir` properties, which a reader of the file gets from isobmff.
- Parity: the 17 `avif/`, `heic/` and `heif/` files of the metadata-extractor-images corpus are compared
  with ExifTool (`PARITY_MIN_INPUTS` is 2419). Fuzz: HEIF and AVIF seeds for the `read` target.

Strip keeps data by default, with an option to drop it (the owner's "Metadata rule" of
2026-11-19), in JPEG, PNG and WebP.

- **Breaking:** `Keep::default()` now keeps everything that is not the metadata `strip` is for:
  the orientation, the ICC profile, unknown JPEG segments, unknown PNG and WebP chunks, the MPF
  images and the bytes after the image (after a JPEG's EOI, a PNG's IEND, the end a WebP's RIFF
  size gives). The v1 default dropped all of them, the ICC profile
  and the orientation included; `Keep::NONE` gives the v1 behaviour in every container. `Keep` no
  longer derives `Default` (it implements it), and struct literals need the new fields
  (`Keep { orientation: true, ..Keep::NONE }`).
- New `Keep` fields: `unknown` (JPEG APPn segments, PNG chunks and WebP chunks that are not known
  metadata or image data, kept as stored and in place), `mpf_images` (the MPF secondary images,
  such as an Ultra HDR gain map, and the MPF segment) and `trailing` (the bytes after the image,
  as stored and, but for the WebP metadata chunks, not parsed: after the JPEG EOI MPF images, a Motion Photo or Live Photo video,
  any other bytes; after the PNG IEND; after the end the WebP RIFF size gives and its pad byte).
  `mpf_images` is JPEG only.
- JPEG strip always drops the EXIF, XMP (standard, extended and the other headers ExifTool reads
  as XMP), APP13 Photoshop (`Photoshop 3.0\0`, `Adobe_Photoshop2.5:`) and COM segments. An APP1
  with `Exif\0` after up to 4 bytes, in any case, now counts as EXIF, as ExifTool reads it.
- JPEG data after the EOI is kept by `Keep::default()`, copied as it is, without the MPF images
  when `mpf_images` is off.
- PNG strip always drops `eXIf` (and the once-proposed `zxIf` / `zXIf`), `tIME`, `tEXt`, `zTXt`
  and `iTXt` (but the `Raw profile type icc` / `icm` text chunks, kept with `icc` as before). With
  `unknown` (on in `Keep::default()`) every other chunk the v1 list did not keep stays, as stored
  and in place (a private chunk, C2PA `caBX`, a gain map chunk, `oFFs`, `vpAg`, ...). With
  `trailing` (on in `Keep::default()`) the bytes after IEND stay; v1 dropped them. The new `eXIf`
  goes right before the first IDAT, or before Apple's `iDOT` when that comes first (iDOT holds
  the offset of the first IDAT from itself).
- WebP strip always drops `EXIF`, `XMP ` and `XMP\0`, and (as v1 did) a VP8X that is not the
  first one or is shorter than 10 bytes. With `unknown` (on in `Keep::default()`) every other
  chunk the v1 list did not keep stays, as stored and in place with its pad byte; the VP8X flags
  and the RIFF size follow. With `trailing` (on in `Keep::default()`) the bytes after the end the
  RIFF size gives (and its pad byte) stay, after the new RIFF data, but for the `EXIF`, `XMP `
  and `XMP\0` chunks among them, which ExifTool reads there too; v1 dropped them.
  A VP8X chunk added for the orientation now goes first
  (before any other chunk), not right before the VP8/VP8L chunk.
- `Keep.orientation` takes the orientation from the first EXIF block `strip` drops that has a
  valid IFD0 Orientation, not only from the block `extract` gives: also from a JPEG APP1 that
  `strip` drops as EXIF (`EXIF\0\0`, `xxExif\0\0`, ...) and from a WebP `EXIF` chunk after the
  RIFF size. Before, `Keep::default()` dropped those blocks and lost their orientation.
  `read` and `extract` are unchanged.
- MPF fix-up: `strip` sets the size of the primary image and the offsets of the images it moved
  in the first MPF segment; `reset_orientation` does the same when the XMP orientation value
  changes length.
- XMP fix-up: when bytes after the EOI are kept, `strip` writes a new XMP packet with only the
  fields that describe them (`hdrgm:Version`, the Motion Photo / MicroVideo fields,
  `Container:Directory`), without the dropped MPF images' items.
- Parity: a new strip mode `default` (`Keep::default()`) in the ExifTool checks, and Ultra HDR
  and Motion Photo files made in CI with libultrahdr's `ultrahdr_app` (CI-only), checked with
  ExifTool, Pillow and the libultrahdr decoder. Mode default checks that no metadata chunk is
  left in a PNG or WebP output.
- `fuzz.yml`: a `targets` dispatch input runs a subset of the fuzz targets.
