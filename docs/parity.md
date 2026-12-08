# Parity with ExifTool

exif-rs is a new crate with no Go original. Its oracle is ExifTool 13.64, which runs only in CI.
The compared keys (table below) are emitted from the public accessors that expose them, and
compared as exact text with what `exiftool -j -n -G1 -a -b` prints; the oracle only formats the
accessor's value as ExifTool prints it, and an accessor that gives `None` gives no key. Every
strip mode is checked with ExifTool and with a pixel decode.

Counts: see the latest parity run summary

## The run

`tests/parity/run.sh <corpus> <oracle-binary> <report-dir>` (POSIX sh; needs perl, python3,
Pillow and ultrahdr_app; otherwise it exits 2):

1. `tests/parity/inputs.sh <corpus> /work/in` makes a flat dir of symlinks to the inputs (see
   Corpus). ExifTool and the oracle both follow symlinks. `PARITY_EVERY_N=<n>` keeps every n-th.
   The run fails when inputs.sh fails, when either source gives no input, or when there are
   fewer than `PARITY_MIN_INPUTS` (default 2419, the corpus at the pinned commits) divided by n.
2. `perl <corpus>/exiftool/exiftool -j -n -G1 -a -b -ext '*' /work/in` gives `exiftool.json`.
   `-n` turns off print conversion (the value after ValueConv), `-G1` puts the family-1 group in
   each key (`IFD0:Make`), `-a` keeps duplicates, `-b` prints binary values (base64). `-ext '*'`
   is needed because a directory scan skips files with unknown extensions (`*.fuzzed`).
3. The same with `-EXIF -XMP -ICC_Profile` gives `exiftool-blocks.json`: those three blocks are
   protected tags that `-b` with `-j` prints only when they are asked for by name.
4. `oracle read /work/in oracle.jsonl` (examples/oracle.rs, default `Limits` with
   `max_threads = 1`) writes one JSON object per file with the same keys and value text, or
   `{"SourceFile":..., "Error": <Error::class()>}`.
5. `tests/parity/compare.py` compares them (Read parity).
6. `oracle strip all|keep|default|orient1 /work/in /work/strip/<mode>`, ExifTool on each output
   dir, then `tests/parity/strip_check.py` (Strip checks).
7. `tests/parity/gainmap.py` makes the Ultra HDR and Motion Photo files and checks their strips
   (Ultra HDR and Motion Photo checks).
8. `<report-dir>/summary.md` holds the counts, `<report-dir>/status` is 0 (pass) or 1 (fail);
   the script itself exits 0. `/work` is deleted.

The oracle output is deterministic and the same on every platform (it formats numbers with Rust,
not the C library); the `parity-arm64` job diffs the x86_64 and aarch64 outputs.

## Corpus

Fetched by `tests/parity/fetch.sh` at pinned commits; nothing of it is copied into this repo.

- **ExifTool 13.64** (github.com/exiftool/exiftool, commit `3d7a0538`): the oracle, and from
  `t/images` the `*.jpg`, `*.png`, `*.webp` files (any case) and every other file that starts
  with JPEG, PNG or RIFF-WEBP magic bytes. Licence: same terms as Perl (GPL or Artistic). It is
  used as a program and as data only; no ExifTool code or table is copied. The rules below were
  written new from a reading of its behaviour.
- **metadata-extractor-images** (github.com/drewnoakes/metadata-extractor-images, commit
  `7b56b649`): every file under `jpg/`, `png/`, `webp/`, `avif/`, `heic/` and `heif/` (17 HEIC, HEIF and
  AVIF files, read only: the same keys and blocks are compared, and every strip mode refuses
  them as `unknown-format`, which `strip_check.py` expects of a file without JPEG, PNG or WebP
  magic) (not the `metadata/` dirs, not `*.txt`)
  — camera and phone files of many makes — and `fuzzing/*.fuzzed`, hostile files of any format.
  Its README: "You are free to use these media files however you wish."

No personal photos are used. A link is named `<source>__<path with / and spaces as _>`.

## Read parity

`compare.py` loads ExifTool's JSON with numbers kept as their exact text (`parse_float`/`parse_int`
give a `str` subclass), so `1.50` and `1.5` differ, and a number never equals a string. For each
input and each compared key: in both sides with the same type and text is a match; in one side
only, or different, is a mismatch. An input without JPEG, PNG, WebP, HEIF or AVIF magic bytes (HEIF and AVIF: an `ftyp` box with a still-image brand, as `src/container/heif.rs`) that exif-rs
refuses with `unknown-format` is skipped and counted. Any other exif-rs error, or a file the
oracle has no record of, is a mismatch of the key `Error`, whatever keys ExifTool has. A
mismatch listed in `tests/parity/known-differences.tsv` (`file<TAB>key<TAB>reason`) is counted
as known; any other mismatch fails the run.

Compared keys and the accessor each comes from:

| Key | exif-rs | ExifTool -n value |
|---|---|---|
| IFD0:Orientation | `Exif::orientation` | ReadValue |
| IFD0:Make, IFD0:Model | `Exif::make`, `model` | ReadValue; RawConv trims trailing `\s` |
| ExifIFD:DateTimeOriginal, SubSecTimeOriginal, OffsetTimeOriginal | `Exif::capture_time` | ReadValue; SubSecTimeOriginal ValueConv trims trailing spaces |
| ExifIFD:ExposureTime, FNumber, ISO, FocalLength | `Exif::exposure` | ReadValue |
| ExifIFD:ExifImageWidth, ExifImageHeight | `Exif::pixel_size` | ReadValue |
| ExifIFD:LensMake, LensModel | `Exif::lens_make`, `lens_model` | ReadValue |
| GPS:GPSLatitudeRef, GPSLongitudeRef, GPSAltitudeRef, GPSAltitude | `Exif::gps` fields | ReadValue |
| GPS:GPSLatitude, GPS:GPSLongitude | `Gps::latitude`, `longitude` | `ToDegrees` |
| GPS:GPSTimeStamp | `Gps::time_stamp` | `ConvertTimeStamp` |
| GPS:GPSDateStamp | `Gps::date_stamp` | `ExifDate` |
| Composite:GPSLatitude, Composite:GPSLongitude | `Gps::latitude_deg`, `longitude_deg` | ToDegrees, negated for `S`/`W` |
| Composite:GPSAltitude | `Gps::altitude_m` | the GPSAltitude text, or `-abs` of it when the ref is not 0 |
| Composite:GPSDateTime | `Gps::date_stamp`, `time_stamp` | `"<date> <time>Z"` |
| Composite:SubSecDateTimeOriginal | `Exif::capture_time` | sub-seconds and offset added (RawConv) |
| IFD1:ThumbnailImage | `Exif::thumbnail` | the bytes (binary) |
| XMP-tiff:Orientation | `Xmp::get` | the text |
| XMP-xmp:CreateDate | `Xmp::create_date` | `ConvertXMPDate` |
| XMP-xmp:Rating | `Xmp::rating` | the text |
| XMP-hdrgm:* | `Xmp::hdrgm` | the text; unknown names XMPAutoConv |
| EXIF:EXIF, XMP:XMP, ICC_Profile:ICC_Profile | `Metadata::raw` | the blocks (binary) |

### ExifTool rules the oracle reproduces

Value conversion (ExifTool.pm `ReadValue`, Exif.pm, GPS.pm, XMP.pm):

- Several values of one entry are joined with one space (`ISO` with two values is the string
  `"100 200"`).
- ASCII is cut at the first NUL. An UNDEFINED value of one byte is read as a number; longer
  UNDEFINED values are their bytes.
- A rational is `sprintf("%.10g", num/den)`; `x/0` is `inf`, `0/0` is `undef`. An exact integer
  quotient is a Perl integer, so `0/x` is `0`, never `-0`. Signed and unsigned alike.
- FLOAT and DOUBLE print as Perl prints a number: `%.15g`, `0` for either zero, `Inf`, `-Inf`,
  `NaN`.
- Make and Model: `s/\s+$//` (`\s` is space, tab, LF, CR, VT, FF). SubSecTimeOriginal:
  `s/ +$//`. Perl's `$` also matches before a final newline, which then stays.
- `GPS::ToDegrees`: `''` when the value holds the word `inf` or `undef`; else the first three
  numbers (`[+-]?(?=\d|\.\d)\d*(\.\d*)?([Ee][+-]\d+)?`) as `d + (m + s/60)/60`, printed as a Perl
  number.
- `GPS::ConvertTimeStamp`: `f = (h*60 + m)*60 + s` from the space-separated parts (Perl
  numification), then `h = int(f/3600)`, `m = int(f/60)` of the rest, seconds as `%012.9f`;
  `>= 60` gives `00` and a carry into minutes and hours, else trailing zeros and a bare `.` are
  removed; `%.2d:%.2d:<s>`. A part that is not a finite number is not reproduced (no key).
- GPSDateStamp has `Format => 'undef'` (the stored bytes whatever the type, `s/\0+$//`); the
  oracle takes `Gps::date_stamp` (ASCII up to the first NUL), then `Exif::ExifDate`:
  `s/(\d{4})[^\d]*(\d{2})[^\d]*(\d{2})$/$1:$2:$3/`.
- Composite:GPSLatitude/GPSLongitude (`Require` GPS:GPSLatitude and its ref, ValueConv
  `$val[1] =~ /^S/i ? -$val[0] : $val[0]`, `W` for the longitude): built when `Gps::latitude` and
  `latitude_ref` are both `Some`; `Gps::latitude_deg` as a Perl number. When `latitude_deg` is
  `None` (a rational `x/0`: ExifTool's GPS:GPSLatitude is ToDegrees' `''`, which `Require` still
  counts as present) the Composite is `''`, or, for an `S`/`W` ref, Perl's `-''`: the number -0,
  printed `0` (no corpus file has that case). InfiRay, Leica T, Nikon D5000, Olympus SH-1,
  OnePlus8 have `0/0` coordinates.
- Composite:GPSAltitude (`Desire` the altitude and its ref, needs the ref): `Gps::altitude_m`,
  with ref 0 the GPS:GPSAltitude text (`%.10g`), else `-abs(value)` printed as a Perl number; no
  key when it is `None`. The XMP GPSAltitude fallback of the same Composite is not reproduced.
  Composite:GPSDateTime is `"$date $time" . "Z"` of the two converted GPS keys.
- Composite:SubSecDateTimeOriginal (raw values): when SubSecTimeOriginal starts with digits,
  `.<digits>` goes after the first ` hh:mm:ss` not already followed by `.digit` (no such time: no
  sub-seconds); when OffsetTimeOriginal matches `^([-+])(\d{1,2}):(\d{2})` and the date has no
  `-` or `+`, `sprintf('%s%.2d:%.2d')` is appended. Neither: no key.
- ThumbnailImage is a Composite with the IFD1 group, built when the length is not 0. When the
  offset and length end past the EXIF block, ExifTool (`ExtractImage`) reads the bytes from the
  file; exif-rs `read` does the same for JPEG (Sony DCR-PC110, Sigma DP2 Quattro: the length
  runs 1-2 bytes into the next segment).
- A TIFF header with a wrong magic number (not 42) is read; ExifTool only warns.
- XMP: `tiff:Orientation` and `xmp:Rating` are the text. `xmp:CreateDate` (a `date`) goes through
  `ConvertXMPDate`: `^(\d{4})-(\d{2})-(\d{2})[T ](\d{2}:\d{2})(:\d{2})?\s*(\S*)$` becomes
  `$1:$2:$3 $4$5$6`, else a value starting with four digits has every `-` changed to `:`.
  hdrgm: `OffsetSDR`, `OffsetHDR`, `GainMapMin`, `GainMapMax`, `Gamma` are lists (one item prints
  as the item, more as a JSON array); `Version`, `BaseRenditionIsHDR`, `HDRCapacityMin`,
  `HDRCapacityMax` are single values. An unknown hdrgm property gets the name with its first
  letter upper-cased and XMPAutoConv (`n/d` to the quotient, `inf`, `undef`; else the full
  date-time form of `ConvertXMPDate`), and is a list when it repeats.
- The EXIF block tag exists only for a block of more than 16 bytes. ExifTool processes maker
  notes in place in the block it later prints, and `MakerNotes::ProcessKodakPatch` writes the
  2-byte IFD entry count at note offset 10: for MakerNoteKodak8b (Make has `Kodak`, note
  `MM\0*\0\0\0\x08\0?\0\0`) and MakerNoteKodak11 (Make without `Kodak`, Model has `Kodak` or
  `PixPro`, note `II*\0\x08\0\0\0?\0\0\0`) that is a copy of note bytes 8-9 to 10-11. The oracle
  applies it to EXIF:EXIF (Kodak PIXPRO AZ521, SP360).
- PNG XMP and ICC (`Metadata::raw`) also come from `tEXt`/`zTXt` `XML:com.adobe.xmp` and
  ImageMagick `Raw profile type xmp`/`APP1`/`icc`/`icm` chunks; WebP XMP also from `XMP\0`
  (docs/design.md, Containers). XMP:XMP is the packet as stored, so a packet that is not UTF-8
  prints as base64.

Duplicates (ExifTool.pm `FoundTag`, the `exiftool` JSON writer): with `-j` one key is printed per
group and name, the priority one. A later tag of priority 1 replaces an earlier one, a priority-0
tag does not. So in one IFD the last entry wins, except IFD0 Orientation (priority 0, and IFD0 is
not the priority directory in these files) where the first wins; `tiff:Orientation` (table
priority 0) and `xmp:CreateDate` (priority 0) keep the first, `xmp:Rating` and the hdrgm
single values the last, `hdrgm:Version` (`Avoid`) the first.

JSON writing (the `exiftool` script, `EscapeJSON` and `ConvertBinary`):

- A value that matches `^-?(\d|[1-9]\d{1,14})(\.\d{1,16})?(e[-+]?\d{1,3})?$` (any case `e`) is an
  unquoted number; `true`/`false` in any case is an unquoted lower-case boolean; anything else
  is a string (so `"0.004"` is the number `0.004`, `"1e-05"` the number `1e-05`, `"inf"` a
  string).
- A string that is not UTF-8 (ExifTool's `IsUTF8`, which also refuses U+FFFE and U+FFFF) is
  `"base64:<data>"`. Else `"`, `\`, tab, LF and CR are escaped, NULs removed and the other control
  characters written `\uXXXX`.
- A binary value (thumbnail, blocks) is `base64:<data>` unless every byte is tab, LF, CR,
  printable ASCII or 0x80-0xF7 and the bytes are UTF-8; then it is the text itself (an XMP
  packet usually is). Base64 is the standard alphabet with `=` padding and no line breaks.

### Known exif-rs choices that can differ

These follow the exif-rs API on purpose; a mismatch they cause goes in `known-differences.tsv`
with the reason:

- The typed accessors read typed values: `Gps::latitude`/`longitude`/`time_stamp` need three
  values and `altitude` and the exposure values one, each a RATIONAL, an SRATIONAL that is not
  negative (FLIR Vue Pro 640 GPS, Issue 313 ExposureTime and FocalLength, OnePlus8
  ExposureTime) or an integer type (as `n/1`), and finite parts for
  `latitude_deg`/`longitude_deg`/`altitude_m`; FLOAT, DOUBLE, strings and negative values give
  `None`. `iso` and `pixel_size` take any integer type that is not negative (Issue 313 ISO is an
  SLONG; `iso` the first value: ExifTool prints `100 200` for two), the strings ASCII (or EXIF
  3.0 UTF-8) that is valid UTF-8, the GPS refs their first byte (`altitude_ref` as a number: an
  ASCII `"0"` is 48), `orientation` the first value of the first entry when it is of an integer
  type (a later entry is never used, and `reset_orientation` leaves a non-integer one). ExifTool
  reads any type, so such a value is a mismatch (no key on the exif-rs side).
- An XMP packet that starts with a UTF-8 BOM and `<?xml ` is parsed. ExifTool's `ProcessXMP`
  takes a BOM followed by `<?xml ` as UTF-16/32 XML and picks the decoding from the BOM bytes,
  where only `\xfe\xff` means big-endian; every other BOM, the UTF-8 one included, gives `'v'`
  (UTF-16LE). The UTF-8 packet decoded as UTF-16LE has no markup, so ExifTool warns `[minor]
  Empty XMP` and gives no XMP-* tag (XMP:XMP, extracted before the decoding, still matches).
  Copying that would leave a valid UTF-8 packet unread (Issue 204: a PNG `Raw profile type
  xmp` zTXt whose packet starts `\xef\xbb\xbf<?xml version=`; ExifTool's PNG:Xmp* tags come
  from separate tEXt chunks).
- `CaptureTime` needs DateTimeOriginal: without it there is no SubSecTimeOriginal or
  OffsetTimeOriginal key either.
- `Exif::capture_time` reads the Exif IFD only; ExifTool's Composite also takes an IFD0
  DateTimeOriginal.
- exif-rs reads the first EXIF block and XMP packet of a file; ExifTool reads all of them.
- The JPEG APP1 EXIF and XMP headers must be exact (`Exif\0\0`, the XMP namespace); ExifTool
  also takes up to 4 bytes before `Exif\0`, any byte after it, any case, and an `XMP\0` header.
- WebP chunks after the end the RIFF size gives are not read (nor reset; strip drops the EXIF and
  XMP chunks there); ExifTool reads to the end of the file.
- A PNG raw profile whose hex holds fewer digits than its length says is not read, and one with
  more is cut at the length; ExifTool decodes all of the hex and warns.

## Strip checks

`strip_check.py` reads ExifTool's JSON of each output and of its original. Every output of a mode
is checked; the files exif-rs refused are counted by error class (`<mode>.errors`). A refusal
fails the run unless it is a file without JPEG/PNG/WebP magic refused as `unknown-format`, or
(modes all, keep and default only) a file that `tests/parity/strip-refusals.tsv` lists with that
class: the truncated and malformed JPEG/PNG/WebP files strip refuses on purpose. In modes all,
keep and default, when ExifTool reads the original without `ExifTool:Error`, the output must have
no `ExifTool:Error` and the same `File:MIMEType` (`File:FileType` may change: a WebP file that
gets a VP8X chunk becomes Extended WEBP); mode orient1 compares every key anyway.

- **all** (`strip(Keep::NONE)`, the v1 default): only these keys may remain: groups `ExifTool`,
  `System`, `JFIF`, `Adobe` (APP14), `PNG-pHYs`, `PNG-cICP`; `File` except `File:Comment` and
  `File:ExifByteOrder`; `Composite:ImageSize`, `Megapixels`, `Duration`; `PNG:` tags of the
  kept chunks (ImageWidth, ImageHeight, BitDepth, ColorType, Compression, Filter, Interlace,
  Palette, Transparency, WhitePointX/Y, RedX/Y, GreenX/Y, BlueX/Y, Gamma, SignificantBits,
  SRGBRendering, BackgroundColor, PaletteHistogram, SuggestedPalette, AnimationFrames,
  AnimationPlays); `RIFF:` tags of VP8, VP8L, VP8X, ANIM, ANMF and ALPH (VP8Version, ImageWidth,
  ImageHeight, HorizontalScale, VerticalScale, AlphaIsUsed, WebP_Flags, BackgroundColor,
  AnimationLoopCount, Duration, AlphaPreprocessing, AlphaFiltering, AlphaCompression). Anything
  else (IFD0, IFD1, ExifIFD, GPS, InteropIFD, MakerNotes, maker groups, XMP-*, IPTC, Photoshop,
  ICC*, PNG text, ...) is a failure.
- **keep** (`strip(Keep { orientation: true, icc: true, ..Keep::NONE })`): as `all`, plus
  `IFD0:Orientation` equal to the original's (absent when the original has none),
  `File:ExifByteOrder` only with it, and every `ICC*` key (and `PNG:ProfileName`, and
  `PNG:ICC_Profile`, ExifTool's tag for an ICC chunk it cannot decode) equal to the original's,
  none added or lost.
- **default** (`strip(Keep::default())`): as `keep` for the orientation and the ICC keys; no key
  of the groups IFD0 (but `IFD0:Orientation`), IFD1, ExifIFD, GPS, InteropIFD, SubIFD*,
  MakerNotes and Photoshop, and no XMP key but `XMP-hdrgm:Version`, `XMP-GContainer:*` and the
  Motion Photo / MicroVideo keys of `XMP-GCamera` (`XMP-rdf:About` is ignored). Every other key
  (from the unknown APPn segments, unknown PNG and WebP chunks, the MPF segment, trailers) must
  be in the original with the
  same value, except the values that move with the dropped segments before them: file positions
  outside XMP (tags ending in `Start` or `Offset`, such as `MPImage<n>:MPImageStart` or the
  `PreviewImageStart` of a kept Pentax APP7), `MPImage<n>:MPImageLength` for any n (strip sets
  the primary size in entry 0 and in every entry with offset 0, which is the primary too), and
  `Composite:*`, which ExifTool derives in part from the dropped EXIF. For a JPEG the output must
  end with the bytes after the original's primary image (its EOI found as exif-rs finds it), and
  when the original's `MPImage1:MPImageLength` is the size of its primary image (SOI to EOI) the
  output's must be the size of the output's.
  A PNG output must have no `eXIf`, `zxIf`, `zXIf`, `tIME`, `tEXt`, `zTXt` or `iTXt` chunk
  (but a `Raw profile type icc` / `icm` text chunk), and a WebP output no `EXIF`, `XMP ` or
  `XMP\0` chunk; other unknown chunks may remain. One `eXIf` / `EXIF` chunk is allowed when the
  output has `IFD0:Orientation` (the new minimal EXIF block; the tag check above makes sure it
  holds nothing else).
- **orient1** (`reset_orientation`): every key equal to the original's except the `System`
  group (file name, size, dates) and `IFD0:Orientation` and `XMP-tiff:Orientation`, which are
  `1` when the original has them and absent when it does not.

Pixel check (all modes): Pillow decodes the original and the output (`Image.open`, then for every
frame `seek`, `load`, and mode, size and a SHA-256 of `tobytes()`); they must be equal. For JPEG
only the first frame counts: Pillow opens a JPEG with an MPF segment as MPO, whose other frames
are the images after EOI, which modes all and keep drop and mode default keeps (checked above and
in the Ultra HDR and Motion Photo checks). An original that Pillow cannot decode (truncated,
hostile, decompression bomb) is skipped and counted by exception class. An output that Pillow
cannot decode while its original decodes is a failure.

## Ultra HDR and Motion Photo checks

No public Ultra HDR or Motion Photo JPEG with a clear licence was found (libultrahdr's
`tests/data` holds Apple gain maps only; the ExifTool and metadata-extractor-images samples have
no gain map bytes or video, or no licence per file), so `tests/parity/gainmap.py` makes five
files in CI, deterministically:

- `uhdr.jpg`: libultrahdr v2.0.2 `ultrahdr_app` (built with `UHDR_WRITE_XMP=1`; CI-only, see
  docs/dependencies.md) encodes a 64x64 P010 HDR and YUV420 SDR gradient (`-a 0 -b 1 -C 1 -c 1
  -t 1 -M 0`): primary with `hdrgm:Version`, a `Container:Directory`, the ISO 21496-1 APP2 and
  MPF, then the gain map JPEG.
- `uhdr-orient.jpg`: `uhdr.jpg` with `exiftool -Orientation#=6`, and the MPF primary size set
  again (ExifTool does not rewrite MPF).
- `uhdr-mpf-first.jpg`: `uhdr.jpg` with the MPF segment moved first (after SOI, or after APP0
  JFIF) and `tiff:Orientation=" 6"` added to the primary XMP packet, the MPF entries set again.
  libultrahdr writes MPF last, after the XMP, so strip and reset_orientation of the other files
  move the MPF header and the gain map by the same amount; here strip drops the XMP and
  reset_orientation shortens it (`" 6"` becomes `1`) between them, so the gain map's MPF offset
  and the primary size change.
- `motion.jpg`: a Pillow JPEG with a Motion Photo XMP packet (`Camera:MotionPhoto` and a
  directory of the primary and the video) and a fake mp4 (an `ftyp` and an `mdat` box) after
  the EOI.
- `uhdr-motion.jpg`: `uhdr.jpg` with that video after the gain map, a directory of the three
  items, and the MPF entries set for the new primary length.

Each is stripped in modes default, keep and orient1. Every output: Pillow pixels of the primary
equal the input's. Modes default and orient1: `exiftool -b -MPImage2` of input and output equal
the gain map bytes, so do the output bytes at `MPImage2:MPImageStart`/`MPImageLength`,
`MPImage1:MPImageStart` is 0 and `MPImage1:MPImageLength` the primary image's size (SOI to EOI)
in input and output, Pillow pixels of that gain map equal, `ultrahdr_app -m 1 -o 2 -O 5` decodes
the output to the same raw pixels as the input (it finds the gain map by its SOI, not by MPF), and
`Google:MotionPhotoVideo` (ExifTool finds it from the directory) equals the video; the output
ends with the gain map and the video; `XMP-hdrgm:Version`,
`XMP-GContainer:DirectoryItemSemantic`, `DirectoryItemLength` and `XMP-GCamera:MotionPhoto`
equal the input's. Mode orient1: `IFD0:Orientation` and `XMP-tiff:Orientation` are 1 where the
input has them. Mode keep: no
MPF image, no video, nothing after the primary image's EOI. A failed check, or inputs that cannot
be made, set the status to 1. The summary lists the checks per file and mode.

## Reading the report

`summary.md`: the result, the ExifTool and corpus commits, then

- Read parity: inputs, inputs per container (magic bytes), inputs ExifTool reads as
  JPEG/PNG/WEBP, ExifTool file types, exif-rs error classes, skipped inputs, and per key the
  number of files compared, matched, mismatched and known. A key with 0 compared is not in the
  corpus.
- Strip checks: per mode (all, keep, default, orient1) the outputs, exif-rs errors, unexpected
  refusals, files with tag failures, pixel checks done, identical, failed and skipped (with
  reasons).
- Ultra HDR and Motion Photo checks: per file and mode the checks run and passed, and the
  failures.

Lists: `read-mismatches.tsv` (file, key, ExifTool value, oracle value, as type and text),
`strip-failures.tsv` (mode, file, tags or pixels, detail), `strip-<mode>.errors`, and
`exiftool.stderr`.

## Known differences

`tests/parity/known-differences.tsv` lists `mei__png_Issue_204_(dotnet).png` `XMP-xmp:CreateDate`:
the UTF-8 BOM `<?xml` packet above.
