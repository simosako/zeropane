# Design

## Context

See `proposal.md` for motivation and scope.

Quick Look preview loading currently runs off the UI thread via `rune::Latest<PreviewOutcome>` in `src/app.rs` with a 35 ms debounce (`PREVIEW_DEBOUNCE`). `src/preview.rs` classifies entries into `PreviewKind::{Code, PlainText, Image, Metadata}` and currently maps `.zip` to `PreviewKind::Metadata { kind_label: "Archive file" }`. `src/ui.rs` renders `PreviewContent::{Loading, Text, Image, Metadata, Empty, Error}`, already using Rune's virtualized row primitive (`virtual_rows_version` + `virtual_rows_key_with`) for text previews and file panes.

Key project constraints shaping this design:
- `#![forbid(unsafe_code)]` is enforced crate-wide in `Cargo.toml`.
- Dependencies must stay lean; adding crates or spawning external processes per preview must be avoided unless clearly necessary.
- Idle CPU/GPU usage must stay zero and preview payloads must be dropped immediately when closing or switching previews.

## Goals / Non-Goals

**Goals:**
- Inspect `.zip` archive contents (entry paths, directory flags, uncompressed size, compressed size, total counts, encryption status) in O(1) seek time without decompressing file data.
- Keep binary size, compile time, and dependency count unchanged (zero new crates, zero `unsafe`).
- Support standard ZIP and ZIP64 archives while enforcing strict read and entry caps against pathological or malformed archives.
- Reuse Rune's virtualized row rendering and zeropane's existing icons/typography so large listings stay smooth and visually consistent with the dual-pane UI.
- Provide a generic `ArchivePreview` data model and UI view that future read-only archive formats could reuse without duplicating UI code.

**Non-Goals:**
- Extracting files, modifying archives, or previewing the contents of files inside a `.zip`.
- Supporting non-`.zip` archive formats (`.tar`, `.gz`, `.7z`, `.rar`) or ZIP-based document/package extensions (`.jar`, `.epub`, `.docx`, etc.).
- Interactive tree expansion/collapse inside the preview pane (flat sorted relative paths keep state and memory minimal).
- Multi-disk/split `.zip` archives.

## Decisions

### 1. Pure-Rust Central Directory + ZIP64 reader (zero new dependencies)
**Decision:** Implement a small, safe-Rust ZIP Central Directory parser in `src/preview.rs` (or a dedicated private submodule `src/zip_index.rs` if cleaner) using only `std::fs::File` and `std::io::{Read, Seek}`.

**How it works:**
1. Inspect file length `file_len` via `file.metadata()`. Reject files smaller than 22 bytes (minimum EOCD size).
2. Read the tail window `min(file_len, 22 + 65_535)` bytes from the end of the file and scan backward for the End of Central Directory (EOCD) signature `0x06054b50` whose declared comment length matches the remaining trailing bytes.
3. Reject multi-disk archives where `disk_number != 0 || cd_start_disk != 0 || entries_on_disk != entries_total` (unless overridden by ZIP64 fields).
4. If the 20 bytes immediately preceding EOCD begin with the ZIP64 EOCD Locator signature `0x07064b50` (and EOCD sentinel fields indicate ZIP64 or locator offset is valid), seek to the ZIP64 EOCD record (`0x06064b50`) and read 64-bit `total_entries`, `cd_size`, and `cd_offset` (also rejecting multi-disk ZIP64 archives).
5. Validate `cd_offset` against `file_len`, cap the Central Directory read buffer at `ARCHIVE_CD_MAX_BYTES` (`4 * 1024 * 1024` bytes), seek directly to `cd_offset`, and read up to `min(cd_size, ARCHIVE_CD_MAX_BYTES)` bytes in a single bounded read.
6. Parse sequential Central Directory File Headers (`0x02014b50`, 46-byte fixed header + `name_len` + `extra_len` + `comment_len`):
   - `encrypted`: `(general_purpose_flag & 0x0001) != 0`
   - `uncompressed_size` / `compressed_size`: 32-bit header fields, resolved from ZIP64 extra field (`header_id == 0x0001`) whenever either field is `0xFFFF_FFFF` (respecting ZIP64 field ordering: uncompressed size first if sentinel, then compressed size if sentinel).
   - `is_dir`: entry name ends with `'/'`, or Unix mode (`version_made_by >> 8 == 3`) has directory bit `(external_attrs >> 16) & 0o170000 == 0o040000`.
   - `path`: decode name bytes as UTF-8 (`String::from_utf8_lossy` for legacy non-UTF-8 archives so decoding never panics or drops entries).
   - Stop storing `ArchiveEntry` items once `entries.len() == ARCHIVE_PREVIEW_MAX_ENTRIES` (`2_000`) or when the bounded CD buffer ends before `total_entries`, setting `truncated = true`.
   - Accumulate `total_uncompressed`, `total_compressed`, and `has_encrypted` across all parsed headers (note: when truncated at the CD byte cap or entry cap, totals reflect parsed entries and `total_entries` reflects the EOCD declared count, with the banner clearly signaling truncation).
7. Sort collected entries by path (case-insensitive lexicographical with exact tie-breaker) so directories naturally precede their children without maintaining a tree structure.

**Alternatives considered:**
- **`zip` crate (`default-features = false`)**: Adds ~10+ transitive crates and compile/binary overhead for features (extraction, writing, CRC verification) we do not use.
- **macOS CLI (`/usr/bin/zipinfo` or `/usr/bin/tar -tvf`)**: Spawns a subprocess on every preview change, adds latency and child-process cancellation complexity during fast arrow-key navigation, and introduces fragile text-output parsing for spaces, newlines, and Unicode paths.

### 2. Data model and `PreviewPayload` / `PreviewContent` integration
**Decision:** Add a format-agnostic `ArchivePreview` model in `src/preview.rs`:
- `PreviewKind::Archive { kind_label: &'static str }` (for `.zip` -> `"ZIP archive"`).
- `ArchiveEntry { path: String, is_dir: bool, uncompressed_size: u64, compressed_size: u64, encrypted: bool }`.
- `ArchivePreview { entries: Vec<ArchiveEntry>, total_entries: u64, total_uncompressed: u64, total_compressed: u64, has_encrypted: bool, truncated: bool }`.
- `PreviewPayload::Archive(ArchivePreview)` and `PreviewContent::Archive(ArchivePreview)`.

**Fallback strategy:** Mirror `load_image_handoff` / `ImageStatus::Error` semantics: if reading/parsing the `.zip` fails due to invalid format, truncation, or multi-disk archive, return `PreviewPayload::Metadata(MetadataPreview)` with `kind_label: "ZIP archive"` and a concise `note` explaining the parse failure (while I/O permission/not-found errors continue to return `PreviewPayload::Error`).

### 3. Virtualized Archive UI in `src/ui.rs`
**Decision:** Add `preview_archive_body` matching zeropane's existing visual grammar:
- **Header subtitle (`PreviewState::subtitle`)**: Append `<N> items` (or `1 item`) when `PreviewContent::Archive` is active (e.g., `4.1 MB • ZIP archive • 42 items`).
- **Summary strip**: Compact top bar showing item count, total uncompressed size, compression savings percentage (omitted when uncompressed size is 0 or packed >= uncompressed), and an `Encrypted` badge when `has_encrypted` is true.
- **Truncation banner**: When `truncated` is true, display a banner styled identically to `quick-look-truncated` (e.g., `Showing first 2,000 of 15,432 items (truncated for fast preview)`).
- **Column header + Virtualized list**:
  - Columns: `Name` (flex grow, truncated), `Size` (`SIZE_COL_WIDTH`), `Packed` (`SIZE_COL_WIDTH`).
  - Rows rendered via `virtual_rows_version(preview.revision)` + `virtual_rows_key_with` (keys `qa-{index}`) with `theme::folder_icon` / `theme::file_icon`, entry path, optional subtle lock/encrypted badge for encrypted entries, right-aligned `fs::format_bytes` (or `--` for directories).
  - Scroll container uses `preview.scroll_key()` with vertical scrolling (`ScrollSpec::default()`), so cursor switches reset cleanly and zero idle redraws occur.
- **Empty archive**: When `entries.is_empty()`, show a centered status placeholder (`Empty ZIP archive (0 items)`).
- **`Wrap` button**: Remains shown strictly for `PreviewContent::Text`, automatically hidden for `PreviewContent::Archive`.

### 4. Faithful listing of macOS metadata entries
**Decision:** Display all entries present in the Central Directory—including macOS Finder's `__MACOSX/` resource fork entries and `.DS_Store`—without filtering them out. This keeps the displayed count and sizes faithful to the actual archive contents and avoids hidden surprises when inspecting archives created on macOS.

## Risks / Trade-offs

- **[Risk] Legacy Windows Shift-JIS / CP437 filenames inside ZIP archives without UTF-8 flag (bit 11)** -> Mitigation: Decode with `String::from_utf8_lossy` so the archive still previews safely without adding a character-encoding table crate (`encoding_rs`).
- **[Risk] Crafted/malicious ZIP files (zip bombs, negative/out-of-bounds offsets, self-referential sizes, huge Central Directories)** -> Mitigation: Never decompress entry payloads; validate all offsets and lengths with checked arithmetic (`checked_add`, `checked_sub`); cap Central Directory reads at 4 MiB and stored rows at 2,000; fall back gracefully to `MetadataPreview` on any structural mismatch.
- **[Risk] Truncated archives report partial uncompressed/compressed sums when CD exceeds 4 MiB or 2,000 entries** -> Mitigation: Display a clear truncation banner and qualify summary totals (or note `first N items`) when `truncated` is true so users are not misled.
- **[Risk] Prepended data (self-extracting ZIPs) where `cd_offset` is relative to archive start rather than file offset 0** -> Mitigation: Compare actual EOCD file position against `cd_offset + cd_size` to compute any prepended archive base offset, or fall back cleanly to `MetadataPreview` if inconsistent.
