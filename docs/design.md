# Design

exif-rs reads EXIF and XMP metadata and strips or rewrites it in JPEG, PNG and WebP files, and
reads it (read only) in HEIF, HEIC and AVIF files. It is a new crate (no Go original). ExifTool
13.64 is the CI oracle (docs/parity.md).

```
 file bytes ──► container layer ──► Raw { exif, xmp, xmp_extended, icc }
 (JPEG/PNG/WebP)  src/container/          │
 (HEIF/AVIF: isobmff gives the items,     ├─► Exif::parse  (src/tiff.rs, src/exif.rs)
  src/container/heif.rs)                  └─► Xmp::parse   (src/xmp.rs)
 file bytes ──► strip / reset_orientation (src/rewrite.rs + src/container/*) ──► new file bytes
                (JPEG, PNG, WebP only: HEIF and AVIF give UnknownFormat)
```

## Rules for all code

- `#![forbid(unsafe_code)]`. No SIMD (no hot kernel here; docs/safety.md). No threads.
- Never panic on any input: no `unwrap`/`expect`/`panic!`/indexing that can go out of bounds
  (use `get`, `split_at_checked`, `chunks_exact`). Size arithmetic from input uses `checked_*`.
- Every buffer whose size comes from the input is allocated through `crate::budget::Budget`
  (`budget.vec(n)`, `budget.copy(src)`), never `vec![0; n]` or an unreserved `push` loop that
  grows from input sizes. Reserve the exact final size, then push.
- Check `budget.check_cancel()?` once per IFD, per JPEG segment / PNG chunk / RIFF chunk, and every
  1024 XML nodes.
- Never trust an offset or a length: bounds-check against the slice. A bad offset inside an IFD
  skips that entry or that IFD (ExifTool warns and goes on); it is not an error. Only a limit,
  cancel or OOM is a hard error inside a block; a block whose header is invalid is
  `Error::Malformed`.
- Public functions have rustdoc with `# Errors` naming the limits they enforce.

## Public API (src/lib.rs re-exports all of it)

```rust
// src/error.rs, src/limits.rs (written): Error, Limit, Limits.

// src/lib.rs
pub struct Metadata { pub raw: Raw, pub exif: Option<Exif>, pub xmp: Option<Xmp> }
pub fn read(data: &[u8], limits: &Limits, cancel: &AtomicBool) -> Result<Metadata, Error>;
// extract(), then Exif::parse / Xmp::parse on what it found. A Malformed/Truncated/UnknownFormat
// error from Exif::parse or Xmp::parse gives None for that part (the raw bytes stay in `raw`);
// LimitExceeded, Cancelled and OutOfMemory are returned. One Budget for the whole call.

// src/container/mod.rs
pub enum Container { Jpeg, Png, Webp, Heif, Avif }
pub fn detect(data: &[u8]) -> Option<Container>;           // by magic bytes only (ftyp brands for Heif, Avif)
pub struct Raw {
    pub container: Container,
    pub exif: Option<Vec<u8>>,          // starts at the TIFF header ("Exif\0\0" removed)
    pub xmp: Option<Vec<u8>>,           // the standard packet, as stored
    pub xmp_extended: Option<Vec<u8>>,  // JPEG extended XMP, chunks put together; else None
    pub icc: Option<Vec<u8>>,           // ICC profile (JPEG APP2 chunks joined, PNG iCCP inflated, WebP ICCP, HEIF/AVIF colr)
}
pub fn extract(data: &[u8], limits: &Limits, cancel: &AtomicBool) -> Result<Raw, Error>;
pub(crate) fn extract_with(data: &[u8], limits: &Limits, budget: &Budget) -> Result<Raw, Error>;

// src/exif.rs (types and typed accessors) + src/tiff.rs (the IFD walk)
pub enum ByteOrder { Little, Big }
pub enum IfdKind { Ifd0, Exif, Gps, Interop, Ifd1 }
pub struct Rational { pub num: u32, pub den: u32 }
pub struct SRational { pub num: i32, pub den: i32 }
pub enum Value {
    Byte(Vec<u8>), Ascii(Vec<u8>), Short(Vec<u16>), Long(Vec<u32>), Rational(Vec<Rational>),
    SByte(Vec<i8>), Undefined(Vec<u8>), SShort(Vec<i16>), SLong(Vec<i32>),
    SRational(Vec<SRational>), Float(Vec<f32>), Double(Vec<f64>),
    // type 13 (IFD) is read as Long, type 129 (EXIF 3.0 UTF-8) as Ascii; an unknown type is skipped
}
pub struct Entry { pub tag: u16, pub value: Value }
pub struct Exif { /* byte order, entries per IfdKind in file order, thumbnail */ }
impl Exif {
    pub fn parse(tiff: &[u8], limits: &Limits, cancel: &AtomicBool) -> Result<Exif, Error>;
    pub(crate) fn parse_with(tiff: &[u8], limits: &Limits, budget: &Budget) -> Result<Exif, Error>;
    pub fn byte_order(&self) -> ByteOrder;
    pub fn entries(&self, ifd: IfdKind) -> &[Entry];       // file order, duplicates kept
    pub fn get(&self, ifd: IfdKind, tag: u16) -> Option<&Value>; // first entry with that tag
    // the accessors below read the last entry of a tag (ExifTool keeps the last, priority 1),
    // except orientation (priority 0: the first) and thumbnail (the first 0x0201 and 0x0202)
    pub fn orientation(&self) -> Option<u16>;              // IFD0 0x0112, first value of the first entry; None unless an integer type (IFD as LONG)
    pub fn make(&self) -> Option<&str>;                    // IFD0 0x010F
    pub fn model(&self) -> Option<&str>;                   // IFD0 0x0110
    pub fn lens_make(&self) -> Option<&str>;               // Exif 0xA433
    pub fn lens_model(&self) -> Option<&str>;              // Exif 0xA434
    pub fn capture_time(&self) -> Option<CaptureTime>;     // needs DateTimeOriginal
    pub fn exposure(&self) -> Exposure;
    pub fn pixel_size(&self) -> Option<(u32, u32)>;        // Exif 0xA002, 0xA003 (both present)
    pub fn gps(&self) -> Option<Gps>;                      // None if the GPS IFD is absent
    pub fn maker_note(&self) -> Option<&[u8]>;             // Exif 0x927C, raw bytes, never parsed
    pub fn thumbnail(&self) -> Option<&[u8]>;              // IFD1 0x0201 offset + 0x0202 length
    // (from `read` of a JPEG the range may end past the APP1 segment: read from the file)
}
pub struct CaptureTime {
    pub date_time: String,            // Exif 0x9003 DateTimeOriginal, ASCII up to the first NUL
    pub subsec: Option<String>,       // Exif 0x9291 SubSecTimeOriginal
    pub offset: Option<String>,       // Exif 0x9011 OffsetTimeOriginal
}
pub struct Exposure {
    // the Rational fields (here and in Gps) also take a non-negative SRATIONAL (signs dropped)
    // or an integer (n/1); iso and pixel_size any non-negative integer type: ExifTool reads any type
    pub exposure_time: Option<Rational>,  // Exif 0x829A
    pub f_number: Option<Rational>,       // Exif 0x829D
    pub iso: Option<u32>,                 // Exif 0x8827 (first value)
    pub focal_length: Option<Rational>,   // Exif 0x920A
}
pub struct Gps {
    pub latitude: Option<[Rational; 3]>,  pub latitude_ref: Option<u8>,   // 0x0002, 0x0001 ('N'/'S')
    pub longitude: Option<[Rational; 3]>, pub longitude_ref: Option<u8>,  // 0x0004, 0x0003 ('E'/'W')
    pub altitude: Option<Rational>,       pub altitude_ref: Option<u8>,   // 0x0006, 0x0005 (0 above, 1 below)
    pub time_stamp: Option<[Rational; 3]>,                                 // 0x0007 UTC h, m, s
    pub date_stamp: Option<String>,                                        // 0x001D "YYYY:MM:DD"
}
impl Gps {
    pub fn latitude_deg(&self) -> Option<f64>;   // signed: S is negative
    pub fn longitude_deg(&self) -> Option<f64>;  // signed: W is negative
    pub fn altitude_m(&self) -> Option<f64>;     // signed: any ref but 0 is negative (ExifTool's Composite)
}
// crate-internal, used by src/rewrite.rs:
pub(crate) fn orientation_value_range(tiff: &[u8]) -> Option<(Range<usize>, ByteOrder)>; // in src/tiff.rs
// the bytes of the first value of IFD0 0x0112 (the first entry the walk keeps, inline or not; None unless an integer type)

// src/xmp.rs
pub struct Xmp { /* raw packets and the parsed simple properties */ }
pub struct Property { pub ns: String, pub name: String, pub value: String, pub top_level: bool }
impl Xmp {
    pub fn parse(packet: &[u8], extended: Option<&[u8]>, limits: &Limits, cancel: &AtomicBool) -> Result<Xmp, Error>;
    pub(crate) fn parse_with(packet: &[u8], extended: Option<&[u8]>, limits: &Limits, budget: &Budget) -> Result<Xmp, Error>;
    pub fn raw(&self) -> &[u8];
    pub fn properties(&self) -> &[Property];        // simple values, document order, extended last
    pub fn get(&self, ns: &str, name: &str) -> Option<&str>; // first top-level property
    pub fn orientation(&self) -> Option<u16>;       // first top-level tiff:Orientation (http://ns.adobe.com/tiff/1.0/)
    pub fn create_date(&self) -> Option<&str>;      // first top-level xmp:CreateDate (http://ns.adobe.com/xap/1.0/), raw text
    pub fn rating(&self) -> Option<&str>;           // last top-level xmp:Rating, raw text
    pub fn hdrgm(&self) -> impl Iterator<Item = &Property>; // ns http://ns.adobe.com/hdr-gain-map/1.0/, raw text
}
pub(crate) fn orientation_value_span(packet: &[u8], limits: &Limits, budget: &Budget) -> Result<Option<std::ops::Range<usize>>, Error>;
// the byte range in `packet` of the raw text of the first top-level tiff:Orientation value
// (attribute value without quotes, or element text), charged to the call's budget;
// max_xmp_bytes, max_xmp_nodes, max_alloc and cancel apply

// src/rewrite.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keep { pub orientation: bool, pub icc: bool, pub unknown: bool, pub mpf_images: bool, pub trailing: bool }
impl Keep { pub const NONE: Keep; }        // all false: the v1 Keep::default()
impl Default for Keep { /* all true */ }   // keep everything that is not the metadata strip is for
pub fn strip(data: &[u8], keep: Keep, limits: &Limits, cancel: &AtomicBool) -> Result<Vec<u8>, Error>;
pub fn reset_orientation(data: &[u8], limits: &Limits, cancel: &AtomicBool) -> Result<Vec<u8>, Error>;
```

## XMP parsing

A small tolerant XML reader, no DTD, no external entities (none are ever fetched): elements,
attributes (`'` or `"`), namespace declarations with scope, the five named entities and numeric
character references, comments, processing instructions, CDATA. A property is simple when it is
an attribute of `rdf:Description` (other than `rdf:about` and `xmlns:*`) or a child element of
`rdf:Description` with text only. Structures and `rdf:Seq` / `rdf:Bag` / `rdf:Alt` arrays: each
`rdf:li` text becomes one property with the array's name (so an `rdf:Alt` title with one entry is
one property). A property is top-level (`Property::top_level`) when it belongs to an
`rdf:Description` that is not inside another property, or is an item of such a property's array;
fields of structures (an `rdf:Description` or `rdf:parseType="Resource"` inside a property, such
as Photoshop's `xmpMM:Pantry` items) are listed by `properties()` but are not top-level, and
`get`, the typed accessors and `reset_orientation` look at top-level properties only (ExifTool
gives struct fields flattened names, so `tiff:Orientation` inside a Pantry item is
`XMP-xmpMM:PantryOrientation`, not `XMP-tiff:Orientation`). Malformed XML: return what was parsed
before the error; `Error::Malformed` only when nothing was parsed and the packet does not start
with `<` after optional whitespace and BOM.

## Containers

- **JPEG**: walk the segments from SOI to the first SOS. APP1 `Exif\0\0` (the first one) is EXIF;
  APP1 `http://ns.adobe.com/xap/1.0/\0` is the standard XMP; APP1
  `http://ns.adobe.com/xmp/extension/\0` + 32-byte GUID + u32 full length + u32 offset are the
  extended XMP chunks (only for the GUID named by `xmpNote:HasExtendedXMP` in the standard packet,
  compared exactly; a later chunk at the same offset replaces an earlier one; from offset 0 each
  chunk leads to the offset after it, and the packet is read only when that chain ends exactly at
  the full length of the last chunk, as ExifTool does; bounded by `max_xmp_bytes`); APP2
  `ICC_PROFILE\0` + number + total are the ICC chunks, collected as ExifTool does: the total of
  the first chunk, then chunks (numbered from 0 or 1; a repeated number is appended) until as many
  as the total were seen (a total of 0: the first chunk), joined in number order; a chunk with
  another total before that gives no profile. APP1 `Exif\0\0` segments right after the EXIF
  segment whose data has no TIFF header continue the block (ExifTool's multi-segment EXIF) and are
  appended to it. A file that ends before SOS still gives what was read.
- **PNG**: signature, then chunks to IEND (CRC not checked on read). `eXIf` is EXIF (an
  `Exif\0\0` prefix is removed if present). A `tEXt`, `zTXt` or `iTXt` (compression method 0)
  with keyword `XML:com.adobe.xmp` is XMP, as stored (inflated when compressed; as ExifTool, not
  only `iTXt`). Text chunks with keyword `Raw profile type <name>` hold ImageMagick hex text
  (`\n<name>\n<spaces><decimal length>\n<hex lines>`; fewer hex digits than the length: not a
  profile): `exif` and `APP1` give EXIF when the bytes start with `Exif\0\0` (removed) or a TIFF
  header, or XMP when they start with the APP1 XMP signature (removed); `xmp` gives XMP; `icc`
  and `icm` give ICC. The first source of each block wins, except that `eXIf` and `iCCP` win over
  a raw profile. `iCCP` is ICC (inflate). Inflate with `deflate::zlib::decode_limit` under the
  remaining budget and `max_exif_bytes` / `max_xmp_bytes`.
- **WebP**: `RIFF` size `WEBP`, then chunks (FourCC, u32 LE size, data, pad byte when odd).
  `EXIF` (an `Exif\0\0` prefix is removed), `XMP ` (or `XMP\0`, which some writers use and
  ExifTool reads), `ICCP`.

- **HEIF, HEIC and AVIF** (read only; `src/container/heif.rs`): `detect` takes a file whose first
  box is `ftyp` and whose major or compatible brands include one of `mif1`, `mif2`, `mif3`
  (the `mini` box), `msf1`, `heic`, `heix`, `heim`, `heis`, `hevc`, `hevx`, `avif`, `avis`,
  `miaf`; it is `Container::Avif` when the brands include `avif` or `avis` (or the minor version
  is `avif`, a `mini` file), else `Container::Heif`. An MP4 or MOV (`isom`, `mp42`, `qt  `) is
  not detected. `isobmff::parse` (dobbo-ca/isobmff-rs, which owns the item graph) gives the
  items; the primary image (`pitm`) is the only image read:
  - Exif: the first `cdsc` Exif item, from the TIFF header (`Heif::metadata` skips the
    `exif_tiff_header_offset`).
  - XMP: the first `cdsc` XMP (`mime` `application/rdf+xml`) item, as stored.
  - ICC: the first `colr` property of the primary item with type `prof` or `rICC` (for a `grid`
    without one, that of its first `dimg` tile, as libheif does), copied from
    the file.
  Further Exif or XMP items, and the metadata of thumbnails, auxiliary and other top-level
  images, are not read. A file with items but no primary image (no `pitm`) gives no blocks; a
  file with no items at all (an image sequence: `moov`, no `meta` or `mini`) is `UnknownFormat`.
  In a `mini` box (AVIF `mif3`) the Exif and XMP items are deflate streams when its
  `exif_xmp_compressed` flag is set, and the `mime` XMP item of a `meta` file is one when its
  `content_encoding` is `deflate`. `deflate` is the HTTP content coding, so zlib (RFC 1950);
  raw deflate (RFC 1951) is tried when the zlib header is wrong. They are inflated with
  `deflate::zlib::decode_limit` (or `deflate::decode_limit`) under the remaining budget and the
  byte limit of each block, and a stream that does not inflate gives no block. A damaged Exif or
  XMP item gives no block of its kind and the others are still returned; only a limit, memory or
  cancel error fails the call. A file with a HEIF brand but no `meta` or `mini` box is
  `UnknownFormat`. The isobmff limits come from `Limits` (docs/limits.md): `max_segments` is its
  box limit, and `max_exif_bytes` and `max_xmp_bytes` are applied to the blocks as in JPEG.
  The Exif Orientation is returned as stored. A HEIF or AVIF reader ignores it: the display
  orientation of these files is the `irot` and `imir` properties (`isobmff::Image::transforms`,
  anticlockwise rotation, then mirror), and an encoder that carries the orientation puts it there
  and not in the Exif. exif-rs does not map one to the other. `strip` and `reset_orientation`
  refuse HEIF and AVIF with `Error::UnknownFormat`: originals are never rewritten.

The TIFF header check takes only the byte order (`II` / `MM`) and an IFD0 offset of at least 8:
a wrong magic number (not 42) is accepted, as ExifTool does (it only warns). `read` of a JPEG
reads the IFD1 thumbnail from the file when its offset and length end past the APP1 segment
(some cameras count the segment header in the length; ExifTool reads such a thumbnail from the
file too); the bytes are bounded by the file and charged to the budget and `max_value_bytes`. Not
for a multi-segment EXIF block, whose offsets past the first segment do not match the file.

The IFD walk follows ExifTool's order: a sub-IFD is walked when its pointer entry is met (so the
Interop IFD inside the Exif IFD, and GPS before Exif when its entry comes first), IFD1 after all
of IFD0's sub-IFDs. When two pointers share an offset, the IFD walked first keeps it; a GPS
pointer to the Interop IFD's offset reads it again as GPS (ExifTool's patch for a Windows Phone
bug).

## Strip and rewrite

As a library, strip keeps data by default and drops it only when asked (decision
2026-11-19, the "Metadata rule"). `strip` always removes the metadata it is named for: the EXIF
block, the XMP packet (standard and extended), IPTC / Photoshop (JPEG APP13), comments and
text (JPEG COM, PNG `tEXt` / `zTXt` / `iTXt`) and the PNG modification time (`tIME`).
`Keep` says what else stays; `Keep::default()` keeps all of it, `Keep::NONE` none (the v1
default, which dropped ICC and orientation too). `Keep.orientation` keeps the EXIF IFD0
Orientation (only it: a new minimal EXIF block in the source byte order: TIFF header, IFD0 with
one SHORT entry 0x0112, next IFD 0), from the first EXIF block strip drops that has a valid IFD0
Orientation: in a JPEG the APP1 segments strip drops as EXIF, in order (the first `Exif\0\0` one
read joined with its continuation segments, as `extract` gives it; any other from the TIFF header
after its `Exif\0` and one byte), in a PNG the block `extract` gives, then the `eXIf` and raw
EXIF profile chunks in file order, in a WebP the `EXIF` chunks within the RIFF size, then those
after it. So it can come from a block `read` does not report (an `EXIF\0\0` or `xxExif\0\0`
APP1, an `EXIF` chunk after a WebP's RIFF size). `Keep.icc` keeps the ICC profile bytes as stored.
`Keep.unknown` keeps the JPEG APPn segments and the PNG and WebP chunks that are not known
metadata or image data. `Keep.trailing` keeps the bytes after the image (the JPEG EOI, the PNG
IEND, the end the WebP RIFF size gives), as stored and not parsed (but for the WebP metadata
chunks there, below), and `Keep.mpf_images` (with
it) the MPF images among them (JPEG only). The image data bytes are never changed.

- **JPEG**: always dropped before the first SOS: APP1 EXIF (`Exif\0` in any case after at most
  4 bytes, as ExifTool finds it, continuation segments included), APP1 XMP (standard, extended,
  any other `http` or `XMP\0` header, or `<exif:` / `<?xpacket` in the data, which ExifTool also
  reads as XMP), APP13 `Photoshop 3.0\0` and `Adobe_Photoshop2.5:`, and COM. Always kept: SOI,
  APP0 `JFIF\0` byte for byte (with the uncompressed RGB thumbnail JFIF 1.02 allows in it, if
  there is one: image data, not metadata, which ExifTool does not report either), APP14 `Adobe`
  and every non-APPn, non-COM marker segment (DQT, DHT, SOFn, DRI, ...). APP2 `ICC_PROFILE` with
  `keep.icc`; APP2 `MPF\0` with `keep.mpf_images` and `keep.trailing`; every other APPn (APP0
  that is not JFIF, other APP1, APP2 FlashPix or ISO 21496-1, APP3 to APP15 but Photoshop and
  Adobe) with `keep.unknown`, as stored and in place. The minimal EXIF APP1 goes right after SOI,
  or after APP0 JFIF when that is the first segment; the new XMP packet (below) right after it.
  From the first SOS up to and including the EOI of the primary image the bytes are copied as
  they are (segments between scans included; that EOI is found as `scan_end` finds it). No EOI:
  copy to the end.
- **JPEG after the EOI** (`keep.trailing`): the bytes are copied as they are, except, without
  `keep.mpf_images`, the MPF images: the entries after the first of the first APP2 `MPF\0` of the
  header whose range (the TIFF header after `MPF\0` plus the offset, the size) lies after the
  EOI, starts with `FF D8` and overlaps no other such range (equal ranges count as one). Without `keep.trailing` nothing
  after the EOI stays, the MPF segment and the new XMP packet neither.
- **MPF fix-up** (src/container/mpf.rs): the rewrite records where each run of copied input
  bytes went (an offset map charged to the budget, a few entries per kept segment). In the
  output copy of the first kept MPF segment, in its own byte order, the MP Entry tag (0xB002,
  UNDEFINED, 16 bytes per entry, value inside the segment) is found in IFD0; entry 0 and every
  entry with offset 0 (the primary image) get the size of the output primary image (SOI to EOI),
  every other entry the offset of its image's first byte in the output, relative to the output
  TIFF header. A value that does not fit `u32`, an image the map does not map, and a bad count or
  type leave the entry or the segment as stored. Every read is bounds-checked.
- **Container description**: a Motion Photo needs the primary XMP to find its video, and Ultra
  HDR has `hdrgm:Version` and `Container:Directory` in the primary. When bytes after the EOI are
  kept and the standard XMP packet has `hdrgm:Version`
  (`http://ns.adobe.com/hdr-gain-map/1.0/`), Camera fields (`MotionPhoto`, `MotionPhotoVersion`,
  `MotionPhotoPresentationTimestampUs`, `MicroVideo`, `MicroVideoVersion`, `MicroVideoOffset`,
  `MicroVideoPresentationTimestampUs` of `http://ns.google.com/photos/1.0/camera/`) or directory
  items (`Container:Item` of `http://ns.google.com/photos/1.0/container/`, fields `Mime`,
  `Semantic`, `Length`, `Padding`, `Label`, `URI` of `.../container/item/`, as attributes of the
  item or simple properties inside it), strip writes one new XMP APP1 packet with only those
  (top level, the first of each; items in source order). The source is matched by namespace URI,
  never by prefix; the output uses the prefixes hdrgm, Camera, Container and Item, all fields as
  attributes, values decoded and escaped again. The scan is the XML scanner of src/xmp.rs (same
  node limits, budget charge and cancel checks), with the start tags of property elements and
  their attributes reported too. Item lengths stay true, as the bytes after the EOI are copied
  as they are. When MPF images were dropped, `hdrgm:Version` is left out and so are the items
  that were those images: items after the first are located as readers do, from the end of the
  file, each `Item:Length` bytes followed by its `Item:Padding` bytes, and the first item's
  padding must lead from the primary EOI to the second item; when that layout does not hold, an
  item after the first has no number for its length, a dropped image is not exactly one item, or
  a dropped item has padding, the packet has no directory at all. No packet when nothing is left
  or the APP1 length would not fit 16 bits. The packet is charged to the budget and the output
  buffer reserves room for it.
- **PNG**: always drop `eXIf` (and the once-proposed compressed EXIF chunks `zxIf` / `zXIf`),
  `tIME` and the text chunks `tEXt`, `zTXt`, `iTXt` (XMP, ImageMagick raw profiles, comments).
  Keep IHDR, PLTE, IDAT, IEND, tRNS, cHRM, gAMA, sBIT, sRGB, cICP, mDCV, cLLI, bKGD, hIST, pHYs,
  sPLT, acTL, fcTL, fdAT; with `keep.icc` iCCP and the `Raw profile type icc` / `icm` text
  chunks; with `keep.unknown` every other chunk (private chunks, C2PA `caBX`, gain map chunks,
  `oFFs`, `vpAg`, ...). Kept chunks are copied verbatim (CRC as stored) and in their input
  order, so a chunk that had to come before PLTE or IDAT still does. The minimal EXIF goes into
  a new `eXIf` chunk (CRC computed) right before the first IDAT (before IEND when there is no
  IDAT), where the PNG specification wants it, or before Apple's `iDOT` when that comes first
  (iDOT holds the offset of the first IDAT from its own start). With `keep.trailing` the bytes
  after IEND are copied as they are.
- **WebP**: always drop `EXIF`, `XMP ` and `XMP\0`, and every VP8X but the first one with at
  least 10 bytes (a second or short VP8X, as v1 did). Keep that VP8X, VP8 , VP8L, ALPH, ANIM, ANMF; ICCP with `keep.icc`; with `keep.unknown` every other
  chunk, verbatim with its pad byte (a 0 is added when the data ends before it), in place.
  Clear the VP8X flags of what was dropped (EXIF 0x08, XMP 0x04, ICC 0x20), set EXIF when the
  minimal EXIF chunk is added (at the end), and write the new RIFF size. A simple file that
  gets the minimal EXIF gets a VP8X chunk first, before every kept chunk. With `keep.trailing`
  the bytes after the end the RIFF size gives (and its pad byte, when the size is odd, as
  ExifTool reads it) follow the new RIFF data, as they are, but for the `EXIF`, `XMP ` and
  `XMP\0` chunks there: ExifTool reads chunks to the end of the file, so strip reads them as
  chunks too (charged to `max_segments`) and drops those, and copies the rest from the first
  bytes that are not a whole chunk on. A RIFF size that ends before the metadata chunks (or is
  under 4) cannot hide them from strip, and the orientation of an `EXIF` chunk there is kept
  (with or without `keep.trailing`) when the RIFF data has a VP8X, or a VP8 / VP8L that gives
  the size.

`reset_orientation` changes only orientation values to 1, every other byte stays: the first value
of the EXIF IFD0 Orientation in place (the first entry; none when it is not an integer type), in
the width of its type (BYTE, SHORT, LONG, IFD or signed; a JPEG block continued in the next APP1
segments is read joined and the value written back to the segment that holds it;
PNG `eXIf` gets a new CRC), and the text of the first top-level XMP `tiff:Orientation` (the one
ExifTool reports) replaced by `1` (the JPEG APP1 length, PNG chunk length and CRC, WebP chunk
size, pad and RIFF size are updated). A chunk none of whose bytes change keeps its CRC as stored.
No orientation anywhere: the output equals the input. The XMP scan is charged to the call's
budget, checks its cancel flag, and its limits are errors as in `read`. Not rewritten:
compressed XMP and the hex text of PNG raw profiles (EXIF or XMP).

A JPEG keeps every byte, those after the EOI too. When the XMP value changes length (`" 6"`
becomes `1`, the bytes after it move by `1 - len`), the first APP2 `MPF\0` of the header is fixed
as in strip, with an offset map of the two runs around the value: the offsets of the images
after it, and the primary size. When the length does not change the MPF segment is left as
stored (so a file whose primary size uses another bookkeeping, as some Apple files do, is not
touched).
