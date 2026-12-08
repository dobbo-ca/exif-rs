# Limits

`Limits` (src/limits.rs) has public fields and a finite `Default`. Every public entry point takes
`&Limits` and `&AtomicBool`. A limit gives `Error::LimitExceeded(Limit::X)`; its class token (the
parity oracle writes it) is `limit-<field>`.

| Field | Default | Unit | `Limit` | Class token | Checked |
|---|---|---|---|---|---|
| `max_alloc` | 256 MiB | bytes, peak | `Alloc` | `limit-alloc` | `Budget::charge`, before each allocation sized from input |
| `max_threads` | `available_parallelism()` (1 if unknown) | threads | none | none | never fails; see threading.md |
| `max_exif_bytes` | 16 MiB (`16 << 20`) | bytes | `ExifBytes` | `limit-exif-bytes` | EXIF block size, in the container layer and in `Exif::parse` |
| `max_xmp_bytes` | 16 MiB | bytes, standard + extended | `XmpBytes` | `limit-xmp-bytes` | XMP packet size (extended chunks put together, PNG inflate cap), in the container layer and in `Xmp::parse` |
| `max_ifds` | 64 | IFDs, all kinds | `Ifds` | `limit-ifds` | IFD walk, before each IFD is read |
| `max_entries` | 4096 | entries in one IFD | `Entries` | `limit-entries` | IFD walk, from the entry count of the IFD, before its entries are read |
| `max_total_entries` | 65536 | entries, all IFDs | `TotalEntries` | `limit-total-entries` | IFD walk, running total |
| `max_depth` | 8 | nesting (IFD0 = 0, Exif = 1, Interop = 2) | `Depth` | `limit-depth` | IFD walk, when following a sub-IFD pointer |
| `max_value_bytes` | 64 MiB | bytes, all values | `ValueBytes` | `limit-value-bytes` | IFD walk, running total of value bytes, before a value is read |
| `max_segments` | 100 000 | JPEG segments, PNG chunks or RIFF chunks; for HEIF and AVIF the isobmff structural limits (below) | `Segments` | `limit-segments` | container walk, per segment or chunk |
| `max_xmp_nodes` | 1 000 000 | XML elements + attributes | `XmpNodes` | `limit-xmp-nodes` | XMP parser, per node |

The other errors are not limits: `UnknownFormat`, `Truncated`, `Malformed(token)`, `OutOfMemory`
(the allocator refused a size that is within the limits), `Cancelled`.

## max_alloc and the budget

`max_alloc` is the peak working memory of one call, not a total. `src/budget.rs` keeps one ledger
per public call (`read` makes one `Budget` for the container, EXIF and XMP stages together):

- `Budget::charge(n)` adds `n` to the bytes in use, or fails with `LimitExceeded(Alloc)` and
  charges nothing. The charge comes before the allocation, so an input cannot make the crate
  allocate and then notice. The sum uses `checked_add`.
- `Budget::vec(n)` charges `n * size_of::<T>()` (checked), then `try_reserve_exact(n)`. If the
  allocator refuses, the charge is given back and the error is `OutOfMemory`.
- `Budget::copy(src)` is `vec(src.len())` plus the copy.
- `Budget::release(n)` gives bytes back when a temporary buffer is dropped (an inflated PNG text
  chunk once it is parsed, a joined extended-XMP buffer). Results that the caller keeps stay
  charged until the call returns.
- `Budget::remaining()` is passed down to nested calls: PNG inflate runs with
  `deflate::zlib::decode_limit` under the remaining budget, `max_exif_bytes` and `max_xmp_bytes`.
  The decoder grows its buffer by doubling, so the whole capacity it returns is charged; the
  buffer is then shrunk to the output and the rest given back.
- The XMP element and namespace stacks charge the capacity they grow by, and keep it charged
  until the scan ends (a `Vec` does not shrink when elements close).
- `strip` with `keep.orientation` gives back what its parse of the EXIF block charged once the
  orientation is read (`Budget::used` / `reset_to`).

What is charged: copies of the EXIF, XMP and ICC blocks, parsed entry lists and values, XMP
property strings and stacks, inflated PNG text, the output buffer of `strip` and
`reset_orientation` (with room for the new XMP packet of a JPEG strip), the XMP scans of
`reset_orientation` and of a JPEG strip that keeps the bytes after the EOI (with its directory
items and the new packet), the list of dropped MPF images, and the offset map of the MPF fix-up.
What is not: small fixed-size allocations that do not scale with the input. `tests/resources.rs`
measures the real peak with a counting allocator and asserts it stays within `max_alloc` plus a
fixed slack, for `read`, `strip` (`Keep::NONE`, orientation and ICC, `Keep::default()`) and
`reset_orientation`, a PNG whose iCCP inflates just past a doubling, and an XMP packet that nests
deep, closes, then fills the budget.

## HEIF and AVIF: the isobmff limits

`read` and `extract` of a HEIF, HEIC or AVIF file call `isobmff::parse` and `Heif::metadata`
(src/container/heif.rs) with `isobmff::Limits` made from `Limits`:

| isobmff field | Set from | Why |
|---|---|---|
| `max_alloc` | `Budget::remaining()` at each call | each isobmff call spends at most what is left; after `parse` the items and properties of the graph (`size_of::<Item>()` and `size_of::<Property>()` each, strings and extents not counted) are charged, because the graph stays alive while the metadata is read |
| `max_threads` | `max_threads` | isobmff never spawns a thread either |
| `max_metadata_bytes` | the larger of `max_exif_bytes` and `max_xmp_bytes` | each result is then checked against its own limit when it is copied |
| every other field | `isobmff::Limits::default()` | boxes 1 000 000, depth 32, items and properties 65 535, references and extents 1 000 000, grid tiles 65 536, pixels `1 << 30`, `meta` and `mini` 64 MiB |

The cancel flag is passed through. isobmff errors become exif-rs errors; no text of the file is
carried over (a `Malformed` token is a `&'static str` of isobmff):

| isobmff | exif-rs |
|---|---|
| `LimitExceeded(Alloc)` | `LimitExceeded(Alloc)` |
| `LimitExceeded(MetadataBytes)` | `LimitExceeded(ExifBytes)` (`XmpBytes` when `max_xmp_bytes` is the larger of the two) |
| any other `LimitExceeded` (boxes, depth, items, properties, references, extents, grid tiles, pixels, meta bytes, moov bytes) | `LimitExceeded(Segments)`: a count of the structure walk, as the segments of a JPEG |
| `Truncated`, `Io` | `Truncated` |
| `Malformed(token)` | `Malformed(token)` |
| `NoSuchItem` | `Malformed("item")` |
| `UnknownFormat`, `NoMeta`, `NoMoov`, `Unsupported` | `UnknownFormat` |
| `OutOfMemory`, `Cancelled` | the same |

The Exif and XMP of the primary image are copied under `max_exif_bytes` and `max_xmp_bytes`
(`ExifBytes`, `XmpBytes`) and charged to `max_alloc`; the inflate of a `mini` box's compressed
items is capped by the same two limits and the remaining budget.

## Cancel

`Budget::check_cancel` is called once per IFD, per JPEG segment, PNG chunk or RIFF chunk, before each isobmff call (which checks the flag itself every 1024 boxes), and every
1024 XML nodes. A set flag gives `Error::Cancelled`.
