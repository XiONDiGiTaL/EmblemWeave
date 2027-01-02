//! ExeFS code patches: IPS, IPS32 and IPSwitch `.pchtxt`, applied to the
//! uncompressed `main` NSO before the lifter and compiler see it.
//!
//! Atmosphère's loader documents the contract this follows: an IPS/IPS32 patch
//! is made between the uncompressed NSO and the modified uncompressed NSO, and
//! its offsets count the 0x100-byte NSO header. IPSwitch files carry main
//! addresses and normally put `@flag offset_shift 0x100` before their records.
//! The launcher never applies these to the user's dump: it applies them to the
//! launcher-owned copy at `game/dump/exefs/main`, which is exactly the file the
//! lifter reads.
//!
//! Only `main` is supported. The other ExeFS modules are not written
//! uncompressed by `prepare_exefs.py`, so patching one would be applying a
//! format that expects uncompressed bytes to compressed storage. Such a patch
//! is refused by name instead of being silently skipped or misapplied.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const MODULES: [&str; 6] = ["main", "sdk", "subsdk0", "subsdk1", "subsdk2", "rtld"];
const MAX_PATCH_BYTES: u64 = 16 * 1024 * 1024;
const NSO_HEADER: usize = 0x100;
const NSO_FLAGS: usize = 0x0C;
/// Compression bits 0-2 and the ZBIC bit 7. Hash bits 3-5 are not compression.
const NSO_COMPRESSION_MASK: u32 = 0x87;
/// Dynamic tags of the in-place relative relocation table (DT_RELRSZ / DT_RELR; see the runtime loader's elf.h).
const DT_RELR: u64 = 36;
const DT_RELRSZ: u64 = 35;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Ips,
    Ips32,
    Pchtxt,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::Ips => "IPS",
            Format::Ips32 => "IPS32",
            Format::Pchtxt => "pchtxt",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub offset: usize,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    pub mod_name: String,
    /// The file inside the mod, for the audit trail.
    pub file: String,
    pub format: Format,
    pub module: String,
    pub build_id: Option<String>,
    pub sha256: String,
    pub records: Vec<Record>,
    pub error: Option<String>,
    pub disabled: bool,
    /// Set when the patch is well formed but made for another game build. On
    /// its own that is an error; beside a patch for this build it is skipped.
    pub other_build: bool,
}

impl Patch {
    pub fn label(&self) -> String {
        format!("{} / {}", self.mod_name, self.file)
    }

    pub fn ranges(&self) -> Vec<String> {
        self.records
            .iter()
            .map(|r| {
                format!(
                    "0x{:X}-0x{:X}",
                    r.offset,
                    r.offset.saturating_add(r.bytes.len())
                )
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub left: String,
    pub right: String,
    pub start: usize,
    pub end: usize,
    /// False when the overlap is byte-identical: a duplicate write, not a
    /// disagreement. It is reported but does not refuse the build.
    pub differing: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Inspection {
    pub main_build: Option<String>,
    pub main_size: Option<u64>,
    pub patches: Vec<Patch>,
    pub conflicts: Vec<Conflict>,
}

impl Inspection {
    pub fn errors(&self) -> Vec<&Patch> {
        self.patches.iter().filter(|p| p.error.is_some()).collect()
    }

    pub fn has_active(&self) -> bool {
        self.patches
            .iter()
            .any(|p| p.error.is_none() && !p.records.is_empty())
    }

    pub fn can_build(&self) -> bool {
        self.errors().is_empty() && !self.conflicts.iter().any(|c| c.differing)
    }

    pub fn refusal(&self) -> String {
        let mut lines = Vec::new();
        for p in self.errors() {
            lines.push(format!(
                "{}: {}",
                p.label(),
                p.error.as_deref().unwrap_or("invalid patch")
            ));
        }
        for c in self.conflicts.iter().filter(|c| c.differing) {
            lines.push(format!(
                "{} and {} both write 0x{:X}-0x{:X} with different bytes",
                c.left, c.right, c.start, c.end
            ));
        }
        lines.join("\n")
    }

    /// A deterministic identity for this active set. It contains every active
    /// patch's mod, relative path, content hash, target module and build ID, so
    /// moving, renaming, enabling, removing or editing one changes it. RomFS
    /// changes do not, so a RomFS-only mod does not force a recompile.
    pub fn fingerprint(&self) -> String {
        let mut entries: Vec<String> = self
            .patches
            .iter()
            .filter(|p| p.error.is_none() && !p.records.is_empty())
            .map(|p| {
                format!(
                    "{}|{}|{}|{}|{}|{}",
                    p.mod_name,
                    p.file,
                    p.format.label(),
                    p.module,
                    p.build_id.as_deref().unwrap_or("-"),
                    p.sha256
                )
            })
            .collect();
        entries.sort();
        let mut h = Sha256::new();
        h.update(b"emblemweave-exefs-patches-v1\n");
        h.update(self.main_build.as_deref().unwrap_or("unknown").as_bytes());
        h.update(b"\n");
        for e in entries {
            h.update(e.as_bytes());
            h.update(b"\n");
        }
        ew_format::hex(h.finalize())
    }

    /// Patches left out because the same mod also has one for this game build.
    pub fn skipped(&self) -> Vec<&Patch> {
        self.patches
            .iter()
            .filter(|p| p.other_build && p.error.is_none())
            .collect()
    }

    pub fn for_mod(&self, name: &str) -> Vec<&Patch> {
        self.patches
            .iter()
            .filter(|p| p.mod_name.eq_ignore_ascii_case(name))
            .collect()
    }
}

fn hash(bytes: &[u8]) -> String {
    ew_format::hex(Sha256::digest(bytes))
}

/// The 40-hex build ID from an NSO header. It is the first 20 bytes of the
/// 32-byte build ID field, which is the length the recomp's `BUILDS` table and
/// IPSwitch files use; a 32-hex declaration is compared as its 16-byte prefix.
pub fn main_build_id(path: &Path) -> Option<String> {
    let mut head = [0u8; 0x60];
    let mut f = std::fs::File::open(path).ok()?;
    use std::io::Read;
    f.read_exact(&mut head).ok()?;
    if &head[..4] != b"NSO0" {
        return None;
    }
    Some(
        head[0x40..0x54]
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect(),
    )
}

fn hex_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Whether a declared ID matches the current main build. Declarations of 32 or
/// 40 hex digits are accepted; a shorter declaration is ambiguous and refused.
fn build_matches(declared: &str, current: &str) -> bool {
    let d = declared.trim().to_ascii_uppercase();
    let c = current.trim().to_ascii_uppercase();
    (d.len() == 32 || d.len() == 40) && hex_digits(&d) && c.starts_with(&d)
}

fn parse_hex_byte(token: &str) -> Result<u8, String> {
    u8::from_str_radix(token, 16)
        .map_err(|_| format!("'{token}' is not a two-digit hexadecimal byte"))
}

/// The bytes of one token: `A8`, or several bytes written together (`A8124079`).
fn parse_hex_bytes(token: &str) -> Result<Vec<u8>, String> {
    if !token.len().is_multiple_of(2) || !hex_digits(token) {
        return Err(format!("'{token}' is not two-digit hexadecimal bytes"));
    }
    (0..token.len())
        .step_by(2)
        .map(|i| parse_hex_byte(&token[i..i + 2]))
        .collect()
}

/// An `@nsobid` value in upper case. The NSO header field is 32 bytes, so some
/// tools write all 64 digits; the zero padding after the 20-byte ID is dropped.
fn normalize_build_id(text: &str) -> String {
    let id = text.trim().to_ascii_uppercase();
    match id.split_at_checked(40) {
        Some((build, padding)) if padding.len() == 24 && padding.bytes().all(|b| b == b'0') => {
            build.to_string()
        }
        _ => id,
    }
}

/// The build a `.pchtxt` declares, or None when it has no usable `@nsobid`.
fn declared_build(data: &[u8]) -> Option<String> {
    let id = std::str::from_utf8(data)
        .ok()?
        .lines()
        .find_map(|line| line.trim().strip_prefix("@nsobid-"))
        .map(normalize_build_id)?;
    ((id.len() == 32 || id.len() == 40) && hex_digits(&id)).then_some(id)
}

/// C-style string escapes from the IPSwitch format. Anything not a byte escape
/// is refused rather than guessed.
fn parse_quoted(text: &str) -> Result<Vec<u8>, String> {
    let mut chars = text.chars();
    if chars.next() != Some('"') {
        return Err("a string value must start with a quote".into());
    }
    let mut out = Vec::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if chars.as_str().trim().is_empty() {
                    return Ok(out);
                }
                return Err("unexpected text after the closing quote".into());
            }
            '\\' => match chars.next().ok_or("a backslash at the end of a string")? {
                'n' => out.push(b'\n'),
                'r' => out.push(b'\r'),
                't' => out.push(b'\t'),
                '0' => out.push(0),
                '\\' => out.push(b'\\'),
                '"' => out.push(b'"'),
                'x' => {
                    let a = chars.next().ok_or("\\x needs two hex digits")?;
                    let b = chars.next().ok_or("\\x needs two hex digits")?;
                    out.push(parse_hex_byte(&format!("{a}{b}"))?);
                }
                other => return Err(format!("unsupported string escape \\{other}")),
            },
            c if c.is_ascii() => out.push(c as u8),
            c => return Err(format!("'{c}' is not an ASCII byte")),
        }
    }
    Err("the string value has no closing quote".into())
}

/// Parse an IPS or IPS32 file. Offsets are absolute in the uncompressed NSO,
/// including its 0x100-byte header. No final-size extension is supported: a
/// patch that tries to change the NSO's size is refused rather than truncating
/// an executable.
pub fn parse_ips(data: &[u8], main_size: Option<u64>) -> Result<(Format, Vec<Record>), String> {
    let (format, addr_len, end) = if data.starts_with(b"PATCH") {
        (Format::Ips, 3usize, 3usize)
    } else if data.starts_with(b"IPS32") {
        (Format::Ips32, 4usize, 4usize)
    } else {
        return Err("not an IPS or IPS32 file (no PATCH or IPS32 header)".into());
    };
    let end_magic: &[u8] = if format == Format::Ips {
        b"EOF"
    } else {
        b"EEOF"
    };
    let mut pos = 5usize;
    let mut records = Vec::new();
    loop {
        if pos + end > data.len() {
            return Err("the file ends before its EOF marker".into());
        }
        if data[pos..pos + end] == *end_magic {
            break;
        }
        let mut offset = 0usize;
        for b in &data[pos..pos + addr_len] {
            offset = offset
                .checked_mul(256)
                .and_then(|v| v.checked_add(*b as usize))
                .ok_or("the record offset overflows")?;
        }
        pos += addr_len;
        if pos + 2 > data.len() {
            return Err("a record is missing its two-byte length".into());
        }
        let len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        pos += 2;
        let bytes = if len == 0 {
            if pos + 3 > data.len() {
                return Err("an RLE record is missing its run length or value".into());
            }
            let run = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
            let value = data[pos + 2];
            pos += 3;
            if run == 0 {
                return Err("an RLE record has a zero run length".into());
            }
            vec![value; run]
        } else {
            if pos + len > data.len() {
                return Err(format!(
                    "a record at 0x{offset:X} says {len} bytes, but the file ends first"
                ));
            }
            let bytes = data[pos..pos + len].to_vec();
            pos += len;
            bytes
        };
        if offset < NSO_HEADER {
            return Err(format!(
                "a record at 0x{offset:X} writes into the NSO header; offsets start at 0x100"
            ));
        }
        let end = offset
            .checked_add(bytes.len())
            .ok_or("the record range overflows")?;
        if let Some(size) = main_size {
            if end as u64 > size {
                return Err(format!(
                    "a record at 0x{offset:X}-0x{end:X} is past the end of main ({size} bytes)"
                ));
            }
        }
        records.push(Record { offset, bytes });
    }
    if records.is_empty() {
        return Err("the patch contains no records".into());
    }
    check_within_patch(&records)?;
    Ok((format, records))
}

fn check_within_patch(records: &[Record]) -> Result<(), String> {
    let mut ranges: Vec<(usize, usize)> = records
        .iter()
        .map(|r| (r.offset, r.offset + r.bytes.len()))
        .collect();
    ranges.sort_unstable();
    for pair in ranges.windows(2) {
        if pair[1].0 < pair[0].1 {
            return Err(format!(
                "records at 0x{:X} and 0x{:X} overlap inside one patch",
                pair[0].0, pair[1].0
            ));
        }
    }
    Ok(())
}

fn parse_shift(text: &str) -> Result<i64, String> {
    let t = text.trim();
    let (neg, body) = if let Some(t) = t.strip_prefix('-') {
        (true, t)
    } else {
        (false, t)
    };
    let body = body
        .strip_prefix("0x")
        .or_else(|| body.strip_prefix("0X"))
        .unwrap_or(body);
    let n = i64::from_str_radix(body, 16)
        .map_err(|_| format!("'{text}' is not a hexadecimal offset shift"))?;
    Ok(if neg { -n } else { n })
}

fn parse_offset(text: &str) -> Result<usize, String> {
    let body = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    if !hex_digits(body) {
        return Err(format!("'{text}' is not a hexadecimal offset"));
    }
    usize::from_str_radix(body, 16).map_err(|_| format!("'{text}' is too large for an offset"))
}

/// Parse an IPSwitch `.pchtxt`. The build ID is mandatory and must name main.
/// `@enabled` / `@disabled` sections are honored, `@stop` ends the file, and an
/// `@flag offset_shift` must come before the first record. A section disabled in
/// the file is a valid no-op, not an error.
pub fn parse_pchtxt(
    data: &[u8],
    current_build: Option<&str>,
    main_size: Option<u64>,
) -> Result<(String, Vec<Record>, bool), String> {
    let text = std::str::from_utf8(data).map_err(|_| "the pchtxt is not UTF-8 text".to_string())?;
    let mut declared = None;
    let mut enabled = true;
    let mut shift: i64 = 0;
    let mut records = Vec::new();
    let mut saw_header = false;
    let mut saw_record = false;
    let mut stopped = false;
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with("//")
            || line.starts_with(';')
            || line.starts_with('#')
        {
            continue;
        }
        if let Some(rest) = line.strip_prefix("@nsobid-") {
            if saw_header || saw_record {
                return Err(format!(
                    "line {}: @nsobid must be the first directive and appear once",
                    n + 1
                ));
            }
            let id = normalize_build_id(rest);
            if !(id.len() == 32 || id.len() == 40) || !hex_digits(&id) {
                return Err(format!(
                    "line {}: @nsobid needs 32 or 40 hexadecimal digits, or 64 with zero padding",
                    n + 1
                ));
            }
            saw_header = true;
            declared = Some(id);
            continue;
        }
        if let Some(flag) = line.strip_prefix("@flag") {
            if !saw_header {
                return Err(format!(
                    "line {}: the first directive must be @nsobid-<build id>",
                    n + 1
                ));
            }
            if saw_record {
                return Err(format!(
                    "line {}: @flag must come before the first patch record",
                    n + 1
                ));
            }
            let mut parts = flag.split_whitespace();
            match parts.next() {
                Some("offset_shift") => {
                    let value = parts
                        .next()
                        .ok_or_else(|| format!("line {}: offset_shift needs a value", n + 1))?;
                    if parts.next().is_some() {
                        return Err(format!("line {}: offset_shift takes one value", n + 1));
                    }
                    shift = shift
                        .checked_add(parse_shift(value)?)
                        .ok_or("the offset shift overflows")?;
                }
                Some("print_values") => {}
                Some(other) => return Err(format!("line {}: unsupported @flag {other}", n + 1)),
                None => return Err(format!("line {}: @flag needs a name", n + 1)),
            }
            continue;
        }
        if line == "@enabled" {
            if !saw_header {
                return Err(format!(
                    "line {}: the first directive must be @nsobid-<build id>",
                    n + 1
                ));
            }
            enabled = true;
            continue;
        }
        if line == "@disabled" {
            if !saw_header {
                return Err(format!(
                    "line {}: the first directive must be @nsobid-<build id>",
                    n + 1
                ));
            }
            enabled = false;
            continue;
        }
        if line == "@stop" {
            stopped = true;
            break;
        }
        if line.starts_with('@') {
            return Err(format!("line {}: unsupported directive {line}", n + 1));
        }
        if !saw_header {
            return Err(format!(
                "line {}: the first directive must be @nsobid-<build id>",
                n + 1
            ));
        }
        let (offset_text, rest) = line
            .split_once(char::is_whitespace)
            .ok_or_else(|| format!("line {}: a patch line needs an offset and bytes", n + 1))?;
        let raw_offset = parse_offset(offset_text)?;
        let shifted = (raw_offset as i64)
            .checked_add(shift)
            .ok_or_else(|| format!("line {}: the offset shift overflows", n + 1))?;
        if shifted < 0 {
            return Err(format!(
                "line {}: the offset shift makes the offset negative",
                n + 1
            ));
        }
        let offset = shifted as usize;
        let rest = rest.trim();
        let bytes = if rest.starts_with('"') {
            parse_quoted(rest).map_err(|e| format!("line {}: {e}", n + 1))?
        } else {
            let mut out = Vec::new();
            for token in rest.split_whitespace() {
                out.extend(parse_hex_bytes(token).map_err(|e| format!("line {}: {e}", n + 1))?);
            }
            out
        };
        if bytes.is_empty() {
            return Err(format!("line {}: the patch line has no bytes", n + 1));
        }
        saw_record = true;
        if !enabled {
            continue;
        }
        if offset < NSO_HEADER {
            return Err(format!(
                "line {}: offset 0x{offset:X} writes into the NSO header; offsets start at 0x100",
                n + 1
            ));
        }
        let end = offset
            .checked_add(bytes.len())
            .ok_or_else(|| format!("line {}: the range overflows", n + 1))?;
        if let Some(size) = main_size {
            if end as u64 > size {
                return Err(format!(
                    "line {}: 0x{offset:X}-0x{end:X} is past the end of main ({size} bytes)",
                    n + 1
                ));
            }
        }
        records.push(Record { offset, bytes });
    }
    if !saw_header {
        return Err("the first directive must be @nsobid-<build id>".into());
    }
    let declared = declared.expect("saw_header implies a build id");
    if !build_matches(
        &declared,
        current_build.ok_or("main's build ID is not available, so the patch cannot be checked")?,
    ) {
        return Err(format!(
            "the patch targets build {} but this main is {}",
            declared,
            current_build.unwrap_or("unknown")
        ));
    }
    if !saw_record {
        return Err("the pchtxt has no patch records".into());
    }
    if records.is_empty() && !stopped {
        // Every patch line was in a @disabled section. It is a valid no-op.
        return Ok((declared, records, false));
    }
    if records.is_empty() {
        return Ok((declared, records, false));
    }
    check_within_patch(&records)?;
    Ok((declared, records, true))
}

fn walk_files(root: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for e in entries.flatten() {
        // A link is not a file of the mod: never follow one out of the folder.
        if e.file_type().map(|t| t.is_symlink()).unwrap_or(true) {
            continue;
        }
        let p = e.path();
        if p.is_dir() {
            walk_files(&p, base, out);
        } else if let Ok(rel) = p.strip_prefix(base) {
            out.push((rel.display().to_string().replace('\\', "/"), p));
        }
    }
}

fn extension(p: &Path) -> Option<String> {
    p.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
}

fn module_for_stem(stem: &str) -> Option<&'static str> {
    MODULES
        .iter()
        .copied()
        .find(|m| stem.eq_ignore_ascii_case(m))
}

fn target_module(stem: &str, format: Format, current: Option<&str>) -> Result<String, String> {
    if let Some(m) = module_for_stem(stem) {
        return Ok(m.to_string());
    }
    if format == Format::Pchtxt {
        return Ok("main".into());
    }
    let t = stem.trim().to_ascii_uppercase();
    if (t.len() == 32 || t.len() == 40) && hex_digits(&t) {
        let current = current.ok_or("main's build ID is not available")?;
        if build_matches(&t, current) {
            return Ok("main".into());
        }
        return Err(format!(
            "the file name names build {t}, but this main is {current}"
        ));
    }
    Err("the file name does not identify main's build ID or a known module".into())
}

fn inspect_file(
    m: &str,
    rel: &str,
    path: &Path,
    current: Option<&str>,
    main_size: Option<u64>,
) -> Patch {
    let ext = extension(path).unwrap_or_default();
    let format = match ext.as_str() {
        "ips" | "ips32" => {
            // The extension chooses the parser's preferred answer, but the
            // magic in the file decides; an .ips that says IPS32 is valid.
            if ext == "ips32" {
                Format::Ips32
            } else {
                Format::Ips
            }
        }
        "pchtxt" => Format::Pchtxt,
        _ => unreachable!("the caller filters extensions"),
    };
    let mut patch = Patch {
        mod_name: m.to_string(),
        file: rel.to_string(),
        format,
        module: "main".into(),
        build_id: None,
        sha256: String::new(),
        records: Vec::new(),
        error: None,
        disabled: false,
        other_build: false,
    };
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) => {
            patch.error = Some(format!("cannot read the file: {e}"));
            return patch;
        }
    };
    if meta.len() > MAX_PATCH_BYTES {
        patch.error = Some(format!(
            "the file is {} bytes; patches over 16 MiB are refused",
            meta.len()
        ));
        return patch;
    }
    let data = match std::fs::read(path) {
        Ok(data) => data,
        Err(e) => {
            patch.error = Some(format!("cannot read the file: {e}"));
            return patch;
        }
    };
    patch.sha256 = hash(&data);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let module = match target_module(&stem, format, current) {
        Ok(m) => m,
        Err(e) => {
            let named = stem.trim().to_ascii_uppercase();
            patch.other_build = (named.len() == 32 || named.len() == 40)
                && hex_digits(&named)
                && current.is_some()
                && parse_ips(&data, None).is_ok();
            patch.error = Some(e);
            return patch;
        }
    };
    patch.module = module;
    if patch.module != "main" {
        patch.error = Some(format!(
            "patches for {} are not supported: only main is written uncompressed before the lifter",
            patch.module
        ));
        return patch;
    }
    match format {
        Format::Ips | Format::Ips32 => {
            let named = stem.trim().to_ascii_uppercase();
            if named.len() == 32 || named.len() == 40 {
                if let Some(current) = current {
                    if !build_matches(&named, current) {
                        patch.error = Some(format!(
                            "the file name names build {named}, but this main is {current}"
                        ));
                        return patch;
                    }
                    patch.build_id = Some(named);
                } else {
                    patch.error = Some(
                        "main's build ID is not available, so the file name cannot be checked"
                            .into(),
                    );
                    return patch;
                }
            } else {
                patch.error = Some("an IPS file must be named after main's build ID; a generic main.ips is not verifiable".into());
                return patch;
            }
            match parse_ips(&data, main_size) {
                Ok((actual, records)) => {
                    patch.format = actual;
                    patch.records = records;
                }
                Err(e) => patch.error = Some(e),
            }
        }
        Format::Pchtxt => match parse_pchtxt(&data, current, main_size) {
            Ok((declared, records, enabled)) => {
                patch.build_id = Some(declared);
                patch.records = records;
                patch.disabled = !enabled;
            }
            Err(e) => {
                // Checked against its own build and without this main's size, so
                // only a well-formed patch for another build counts as one.
                patch.other_build = declared_build(&data).is_some_and(|id| {
                    current.is_some_and(|c| !build_matches(&id, c))
                        && parse_pchtxt(&data, Some(&id), None).is_ok()
                });
                patch.error = Some(e);
            }
        },
    }
    patch
}

/// Read every enabled mod's ExeFS folders and parse its patch files. Nothing is
/// written here, so the Mods page can call it safely.
pub fn inspect(mods: &Path, main_build: Option<String>, main_size: Option<u64>) -> Inspection {
    inspect_list(&crate::mods::list(mods), main_build, main_size)
}

/// [`inspect`] over an installed list the caller already has, so a caller that just read the mods folder does not walk
/// it again for every check. Only switched-on mods' patches are inspected: the active configuration decides.
pub fn inspect_list(
    installed: &[crate::mods::Mod],
    main_build: Option<String>,
    main_size: Option<u64>,
) -> Inspection {
    let mut out = Inspection {
        main_build,
        main_size,
        ..Inspection::default()
    };
    for m in installed.iter().filter(|m| m.enabled) {
        let mut dirs = crate::mods::exefs_dirs(&m.path);
        dirs.sort();
        let mut files = Vec::new();
        for dir in dirs {
            walk_files(&dir, &dir, &mut files);
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let first = out.patches.len();
        for (rel, path) in files {
            if !matches!(
                extension(&path).as_deref(),
                Some("ips" | "ips32" | "pchtxt")
            ) {
                continue;
            }
            out.patches.push(inspect_file(
                &m.name,
                &rel,
                &path,
                out.main_build.as_deref(),
                out.main_size,
            ));
        }
        // A mod that supports several game versions ships one patch per build.
        // With one for this build present, the others are skipped, as
        // `sites::collect_from` does. A mod with none for it is still refused.
        let of_mod = &mut out.patches[first..];
        if of_mod.iter().any(|p| p.error.is_none()) {
            for p in of_mod.iter_mut().filter(|p| p.other_build) {
                p.error = None;
            }
        }
    }
    out.patches.sort_by(|a, b| {
        a.mod_name
            .to_lowercase()
            .cmp(&b.mod_name.to_lowercase())
            .then_with(|| a.file.cmp(&b.file))
    });
    // Compare every pair of valid records. A patch is small; this is a few
    // hundred comparisons at most and never depends on filesystem order.
    let valid: Vec<&Patch> = out.patches.iter().filter(|p| p.error.is_none()).collect();
    for (i, a) in valid.iter().enumerate() {
        for b in valid.iter().skip(i + 1) {
            let mut reported = Vec::new();
            for ra in &a.records {
                for rb in &b.records {
                    let start = ra.offset.max(rb.offset);
                    let end = (ra.offset + ra.bytes.len()).min(rb.offset + rb.bytes.len());
                    if start >= end {
                        continue;
                    }
                    let differing = ra.bytes[start - ra.offset..end - ra.offset]
                        != rb.bytes[start - rb.offset..end - rb.offset];
                    if reported.iter().any(|(s, e)| *s == start && *e == end) {
                        continue;
                    }
                    reported.push((start, end));
                    out.conflicts.push(Conflict {
                        left: a.label(),
                        right: b.label(),
                        start,
                        end,
                        differing,
                    });
                }
            }
        }
    }
    out.conflicts.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| a.left.cmp(&b.left))
            .then_with(|| a.right.cmp(&b.right))
    });
    out
}

/// Check one patch file's syntax and limits without a game dump or a main
/// size. This is the install-time preflight: it does not compare the patch
/// with the current game build (that needs `main` and happens at build time).
pub fn validate_patch_file(path: &Path) -> Result<Format, String> {
    let ext = extension(path).ok_or_else(|| "not a supported patch file".to_string())?;
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot read the file: {e}"))?;
    if meta.len() > MAX_PATCH_BYTES {
        return Err(format!(
            "the file is {} bytes; patches over 16 MiB are refused",
            meta.len()
        ));
    }
    let data = std::fs::read(path).map_err(|e| format!("cannot read the file: {e}"))?;
    match ext.as_str() {
        "ips" | "ips32" => parse_ips(&data, None).map(|(f, _)| f),
        "pchtxt" => {
            let text = std::str::from_utf8(&data)
                .map_err(|_| "the pchtxt is not UTF-8 text".to_string())?;
            let declared = text
                .lines()
                .find_map(|line| line.trim().strip_prefix("@nsobid-"))
                .map(normalize_build_id);
            let _ = parse_pchtxt(&data, declared.as_deref(), None)?;
            Ok(Format::Pchtxt)
        }
        other => Err(format!("'{other}' is not a supported patch format")),
    }
}

fn audit_path() -> Option<PathBuf> {
    crate::engine::run_dir().map(|d| d.join("patch-audit.json"))
}

fn state_path() -> Option<PathBuf> {
    crate::engine::run_dir().map(|d| d.join("patch-state.json"))
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct AuditPatch {
    pub module: String,
    pub name: String,
    pub file: String,
    pub format: String,
    pub build_id: Option<String>,
    pub sha256: String,
    pub ranges: Vec<String>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Audit {
    pub fingerprint: String,
    pub build_id: Option<String>,
    pub original_sha256: String,
    pub patched_sha256: String,
    pub patches: Vec<AuditPatch>,
    pub conflicts: Vec<String>,
    pub applied_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub fingerprint: String,
    pub original_sha256: String,
    pub patched_sha256: String,
    pub count: usize,
    /// Merged, word-aligned patched ranges in main's memory address space (offsets from the module base), for the lifter's
    /// `--plain`: functions that hold any of these bytes are lifted without the flags / tregs optimizations.
    pub plain_ranges: Vec<(u64, u64)>,
}

/// An instruction site defined by `main.sites` or an installed mod's `.sites` list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteRef {
    pub kind: String,
    pub addr: u64,
    pub from: String,
}

const MAIN_BASE: u64 = 0x71_0000_0000;
const NEXT_MODULE: u64 = 0x75_0000_0000;

/// One file-backed NSO segment: where it starts in the file, where it is mapped in memory, and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Segment {
    name: &'static str,
    file: u64,
    mem: u64,
    size: u64,
}

/// The text, rodata and data segments of an uncompressed NSO header, checked against the file's length. A patch offset is a
/// file offset in the uncompressed image (the 0x100-byte header included); this maps it to the memory offset the lifter and
/// the runtime use. Padding between segments, page padding and `.bss` are not file-backed bytes and are refused.
fn nso_segments(header: &[u8], file_len: u64) -> Result<Vec<Segment>, String> {
    if header.len() < NSO_HEADER || &header[..4] != b"NSO0" {
        return Err("not an NSO0 image, so ExeFS patch offsets cannot be mapped".into());
    }
    let u32_at =
        |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().expect("four bytes")) as u64;
    let mut segs = Vec::new();
    for (i, name) in ["text", "rodata", "data"].into_iter().enumerate() {
        let at = 0x10 + 0x10 * i;
        let (file, mem, size) = (u32_at(at), u32_at(at + 4), u32_at(at + 8));
        if size == 0 {
            continue;
        }
        if file < NSO_HEADER as u64 {
            return Err(format!(
                "main's NSO header is invalid: its {name} segment starts at file offset 0x{file:X}, inside the 0x100-byte header"
            ));
        }
        let file_end = file.checked_add(size).ok_or_else(|| {
            format!("main's NSO header is invalid: the {name} segment range overflows")
        })?;
        if file_end > file_len {
            return Err(format!(
                "main's NSO header is invalid: its {name} segment (0x{file:X}-0x{file_end:X}) runs past the end of the file ({file_len} bytes)"
            ));
        }
        if mem.checked_add(size).is_none() {
            return Err(format!(
                "main's NSO header is invalid: the {name} segment's memory range overflows"
            ));
        }
        segs.push(Segment {
            name,
            file,
            mem,
            size,
        });
    }
    if segs.is_empty() {
        return Err("main's NSO header lists no file-backed text, rodata or data segment, so ExeFS patch offsets cannot be mapped safely".into());
    }
    let mut by_file = segs.clone();
    by_file.sort_by_key(|s| s.file);
    for pair in by_file.windows(2) {
        if pair[0].file + pair[0].size > pair[1].file {
            return Err(format!(
                "main's NSO header is invalid: its {} segment (0x{:X}-0x{:X}) overlaps its {} segment (0x{:X}-0x{:X}) in the file",
                pair[0].name,
                pair[0].file,
                pair[0].file + pair[0].size,
                pair[1].name,
                pair[1].file,
                pair[1].file + pair[1].size
            ));
        }
    }
    Ok(segs)
}

/// Map one patch record (a file range including the NSO header) to its memory range in its own segment, with a precise
/// reason when it is not wholly inside one file-backed segment.
fn record_memory_range<'a>(
    segs: &'a [Segment],
    r: &Record,
) -> Result<(&'a Segment, u64, u64), String> {
    let off = r.offset as u64;
    let end = off
        .checked_add(r.bytes.len() as u64)
        .ok_or("the record range overflows")?;
    for seg in segs {
        let seg_end = seg.file + seg.size;
        if off >= seg.file && end <= seg_end {
            let mem_lo = seg.mem + (off - seg.file);
            let mem_hi = mem_lo
                .checked_add(r.bytes.len() as u64)
                .ok_or("the record's memory range overflows")?;
            return Ok((seg, mem_lo, mem_hi));
        }
    }
    for seg in segs {
        let seg_end = seg.file + seg.size;
        if off < seg_end && end > seg.file {
            if off >= seg.file && end > seg_end {
                return Err(format!(
                    "straddles the end of main's {} segment (file 0x{:X}-0x{:X})",
                    seg.name, seg.file, seg_end
                ));
            }
            if off < seg.file && end > seg.file {
                return Err(format!(
                    "straddles the start of main's {} segment (file 0x{:X})",
                    seg.name, seg.file
                ));
            }
        }
    }
    Err("is outside main's file-backed text, rodata and data segments; padding between segments, page padding and .bss cannot be written (code caves that grow a segment are not supported by this build)".into())
}

/// The file range of the 4-byte instruction word at memory offset `word` (already aligned down), when it is file-backed.
fn memory_word_file(segs: &[Segment], word: u64) -> Option<(u64, u64)> {
    for seg in segs {
        if word >= seg.mem && word + 4 <= seg.mem + seg.size {
            let flo = seg.file + (word - seg.mem);
            return Some((flo, flo + 4));
        }
    }
    None
}

/// Every problem with the active plan's records: not wholly inside one file-backed segment, or writing the instruction
/// word at an active hook site. Empty when the plan can be applied as it is; `apply` and `check_plan` both use this.
fn plan_problems(ins: &Inspection, segs: &[Segment], sites: &[SiteRef]) -> Vec<String> {
    let active: Vec<&Patch> = ins
        .patches
        .iter()
        .filter(|p| p.error.is_none() && !p.records.is_empty())
        .collect();
    let mut problems: Vec<String> = Vec::new();
    for p in active {
        for r in &p.records {
            let end = r.offset.saturating_add(r.bytes.len());
            match record_memory_range(segs, r) {
                Err(why) => problems.push(format!(
                    "{}: record 0x{:X}-0x{:X} {why}",
                    p.label(),
                    r.offset,
                    end
                )),
                Ok((seg, mem_lo, mem_hi)) => {
                    if r.bytes.is_empty() {
                        continue;
                    }
                    for s in sites {
                        if !(MAIN_BASE..NEXT_MODULE).contains(&s.addr) {
                            continue;
                        }
                        let word = (s.addr - MAIN_BASE) & !3;
                        let Some((flo, fhi)) = memory_word_file(&segs, word) else {
                            continue;
                        };
                        if (r.offset as u64) < fhi && (end as u64) > flo {
                            let msg = format!(
                                "{}: record 0x{:X}-0x{:X} (main 0x{:X}-0x{:X}, {} section) writes the instruction at 0x{:X}, which is a {} site from {}; the site and its hook were made for the unpatched instruction, so the patch and this site cannot be combined. Remove one of them or move the site.",
                                p.label(),
                                r.offset,
                                end,
                                MAIN_BASE + mem_lo,
                                MAIN_BASE + mem_hi,
                                seg.name,
                                MAIN_BASE + word,
                                s.kind,
                                s.from
                            );
                            if !problems.contains(&msg) {
                                problems.push(msg);
                            }
                        }
                    }
                }
            }
        }
    }
    problems
}

/// Check the active plan against main's NSO segment table and the instruction sites the lift will use (`main.sites` plus
/// the installed mods' `.sites`). Returns every problem with the patch file and record address, or `Ok(())`. This is
/// checked before anything is written, so a patch that would be refused cannot leave a partially patched `main`.
pub fn check_plan(ins: &Inspection, main: &Path, sites: &[SiteRef]) -> Result<(), String> {
    if !ins.can_build() {
        return Err(ins.refusal());
    }
    if !ins
        .patches
        .iter()
        .any(|p| p.error.is_none() && !p.records.is_empty())
    {
        return Ok(());
    }
    use std::io::Read;
    let mut file =
        std::fs::File::open(main).map_err(|e| format!("reading {}: {e}", main.display()))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("reading {}: {e}", main.display()))?
        .len();
    let mut header = vec![0u8; NSO_HEADER];
    file.read_exact(&mut header)
        .map_err(|e| format!("reading {}: {e}", main.display()))?;
    let segs = nso_segments(&header, file_len)?;
    let problems = plan_problems(ins, &segs, sites);
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// The instruction words the active patches write, as absolute main addresses (word-aligned): the words a hook site
/// must not sit on. Empty when no patch is active or `main` cannot be read as an NSO image. The build uses this to leave
/// a switched-off mod's site out when a patch writes its instruction (sites.rs).
pub fn patched_words(ins: &Inspection, main: &Path) -> Vec<u64> {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(main) else {
        return Vec::new();
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return Vec::new();
    };
    let mut header = vec![0u8; NSO_HEADER];
    if file.read_exact(&mut header).is_err() {
        return Vec::new();
    }
    let Ok(segs) = nso_segments(&header, len) else {
        return Vec::new();
    };
    let mut words = std::collections::BTreeSet::new();
    for p in ins
        .patches
        .iter()
        .filter(|p| p.error.is_none() && !p.records.is_empty())
    {
        for r in &p.records {
            if r.bytes.is_empty() {
                continue;
            }
            let Ok((_, lo, hi)) = record_memory_range(&segs, r) else {
                continue;
            };
            let mut w = lo & !3;
            while w < hi {
                words.insert(MAIN_BASE + w);
                w += 4;
            }
        }
    }
    words.into_iter().collect()
}

/// Write the ranges of bytes the active mods patched in main, as merged word-aligned `lo hi` memory offsets in hex (the
/// lifter's `--plain` file). Removes a stale file when there are no ranges. Returns the path when written.
pub fn write_plain_ranges(path: &Path, ranges: &[(u64, u64)]) -> Result<Option<PathBuf>, String> {
    if ranges.is_empty() {
        if path.exists() {
            std::fs::remove_file(path).map_err(|e| format!("removing {}: {e}", path.display()))?;
        }
        return Ok(None);
    }
    let mut out = String::from(
        "# bytes the installed mods patched in main (memory offsets): functions holding them are lifted without flags / tregs\n",
    );
    for (lo, hi) in ranges {
        out.push_str(&format!("{lo:x} {hi:x}\n"));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    if std::fs::read_to_string(path).ok().as_deref() == Some(out.as_str()) {
        return Ok(Some(path.to_path_buf()));
    }
    std::fs::write(path, out).map_err(|e| format!("writing {}: {e}", path.display()))?;
    Ok(Some(path.to_path_buf()))
}

fn audit_for(ins: &Inspection, original: &str, patched: &str) -> Audit {
    Audit {
        fingerprint: ins.fingerprint(),
        build_id: ins.main_build.clone(),
        original_sha256: original.to_string(),
        patched_sha256: patched.to_string(),
        patches: ins
            .patches
            .iter()
            .filter(|p| p.error.is_none())
            .map(|p| AuditPatch {
                module: p.module.clone(),
                name: p.mod_name.clone(),
                file: p.file.clone(),
                format: p.format.label().to_string(),
                build_id: p.build_id.clone(),
                sha256: p.sha256.clone(),
                ranges: p.ranges(),
                status: if p.other_build {
                    "skipped: for another game build"
                } else if p.records.is_empty() {
                    "disabled or empty"
                } else {
                    "applied"
                }
                .into(),
            })
            .collect(),
        conflicts: ins
            .conflicts
            .iter()
            .map(|c| {
                format!(
                    "{} + {} at 0x{:X}-0x{:X}: {}",
                    c.left,
                    c.right,
                    c.start,
                    c.end,
                    if c.differing {
                        "different bytes"
                    } else {
                        "identical bytes"
                    }
                )
            })
            .collect(),
        applied_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    }
}

/// Every pointer slot the loader relocates in place (DT_RELR): its image address and its file offset, plus the image
/// size. The loader adds the module base to the value already in such a slot, so the value in the image is a module
/// address. None when the image has no readable MOD0 / dynamic / RELR table: the caller then skips the check rather
/// than refusing a build over an image this parse does not understand.
fn relr_slots(image: &[u8]) -> Option<(Vec<(u64, u64)>, u64)> {
    if image.len() < NSO_HEADER {
        return None;
    }
    let u32_at = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().expect("four bytes"));
    let mut segs = [(0u32, 0u32, 0u32); 3]; // text, rodata, data: file offset, memory offset, size
    for (i, seg) in segs.iter_mut().enumerate() {
        let at = 0x10 + 0x10 * i;
        *seg = (u32_at(at), u32_at(at + 4), u32_at(at + 8));
    }
    let image_end = segs
        .iter()
        .map(|s| s.1 as u64 + s.2 as u64)
        .max()
        .unwrap_or(0)
        + u32_at(0x3C) as u64; // .bss follows the file-backed segments
    if image_end == 0 {
        return None;
    }
    // The file offset of the byte at image address `vaddr`, when a segment maps it from the file.
    let file_of = |vaddr: u64| -> Option<usize> {
        segs.iter().find_map(|&(fo, mo, ds)| {
            let mo = mo as u64;
            (vaddr >= mo && vaddr - mo < ds as u64).then(|| fo as usize + (vaddr - mo) as usize)
        })
    };
    let read = |vaddr: u64, n: usize| -> Option<&[u8]> {
        let file = file_of(vaddr)?;
        (file.checked_add(n)? <= image.len()).then(|| &image[file..file + n])
    };
    let u32_vaddr = |vaddr: u64| -> Option<u32> {
        read(vaddr, 4).map(|b| u32::from_le_bytes(b.try_into().expect("four bytes")))
    };
    let i32_vaddr = |vaddr: u64| -> Option<i32> {
        read(vaddr, 4).map(|b| i32::from_le_bytes(b.try_into().expect("four bytes")))
    };
    let u64_vaddr = |vaddr: u64| -> Option<u64> {
        read(vaddr, 8).map(|b| u64::from_le_bytes(b.try_into().expect("eight bytes")))
    };
    // MOD0 sits where image address 4 says; its dynamic section is at MOD0 + the signed offset in its header.
    let mod0 = u32_vaddr(4)? as u64;
    if read(mod0, 4)? != &b"MOD0"[..] {
        return None;
    }
    let dyn_vaddr = mod0.checked_add_signed(i32_vaddr(mod0 + 4)? as i64)?;
    let (mut relr, mut relr_sz) = (0u64, 0u64);
    for i in 0..4096u64 {
        let at = dyn_vaddr.checked_add(i * 16)?;
        let (tag, val) = (u64_vaddr(at)?, u64_vaddr(at + 8)?);
        match tag {
            0 => break,
            DT_RELR => relr = val,
            DT_RELRSZ => relr_sz = val,
            _ => {}
        }
    }
    if relr == 0 || relr_sz == 0 || relr_sz % 8 != 0 || relr_sz > image_end {
        return None;
    }
    let mut slots = Vec::new();
    let mut next = 0u64;
    for i in 0..relr_sz / 8 {
        let e = u64_vaddr(relr.checked_add(i * 8)?)?;
        if e & 1 == 0 {
            // One slot at address e; bitmap entries after it count from e + 8.
            if let Some(file) = file_of(e) {
                slots.push((e, file as u64));
            }
            next = e.wrapping_add(8);
        } else {
            // Bit n (1..63) selects the slot at next + (n - 1) * 8; the next bitmap starts 63 slots later.
            for bit in 1..64u32 {
                if (e >> bit) & 1 != 0 {
                    let vaddr = next.wrapping_add(((bit - 1) * 8) as u64);
                    if let Some(file) = file_of(vaddr) {
                        slots.push((vaddr, file as u64));
                    }
                }
            }
            next = next.wrapping_add(63 * 8);
        }
    }
    Some((slots, image_end))
}

/// Why a record must not be applied: the write leaves an out-of-image value in a pointer slot the loader relocates
/// in place (DT_RELR), so the pointer would point outside the image at run time. The 0.1.48-beta.2 Continue-load
/// GUEST TRAP was this: the "Gift Taste Helper (Now on Lichii)" code-cave record at 0x1F8CD58-0x1F8CEE4 covered the
/// Spine AnimationStateData vtable (image 0x1F8DD20), and its relocated +8 slot held 0xb400031217f16ed8 at run time.
fn corrupted_relocated_pointer(
    ins: &Inspection,
    original: &[u8],
    patched: &[u8],
) -> Option<String> {
    let (slots, image_end) = relr_slots(original)?;
    for p in ins.patches.iter().filter(|p| p.error.is_none()) {
        for r in &p.records {
            let end = r.offset.saturating_add(r.bytes.len());
            for &(vaddr, file) in &slots {
                let file = file as usize;
                if file < r.offset || file + 8 > end || file + 8 > patched.len() {
                    continue;
                }
                let value =
                    u64::from_le_bytes(patched[file..file + 8].try_into().expect("eight bytes"));
                if value >= image_end {
                    return Some(format!(
                        "{}: the record 0x{:X}-0x{:X} overwrites the relocated pointer at 0x{:X} (image address 0x{:X}) with 0x{:X}, which is outside the image (0x{:X} bytes). This corrupts the image; the build stopped and the file was left unchanged. Update, disable or remove this mod.",
                        p.label(),
                        r.offset,
                        end,
                        file,
                        vaddr,
                        value,
                        image_end
                    ));
                }
            }
        }
    }
    None
}

/// Apply the active plan to the launcher's uncompressed copy. Every active record is first checked against main's NSO
/// segment table and `sites` (the engine's and the installed mods' hook sites) with the same rules as `check_plan`, so a
/// plan that would be refused writes nothing even when a caller did not run `check_plan` itself. The output is
/// written to a temporary file and renamed into place, so an interrupted write
/// cannot leave a half-patched executable. The audit is written whether or not
/// there are patches, so a support report can see exactly what the build used.
pub fn apply(ins: &Inspection, main: &Path, sites: &[SiteRef]) -> Result<Applied, String> {
    if !ins.can_build() {
        return Err(format!(
            "the active code patches cannot be applied:\n{}",
            ins.refusal()
        ));
    }
    let original = std::fs::read(main).map_err(|e| format!("reading {}: {e}", main.display()))?;
    if original.len() < NSO_HEADER || &original[..4] != b"NSO0" {
        return Err(format!(
            "{} is not an NSO0 image, so ExeFS patch offsets cannot be applied to it",
            main.display()
        ));
    }
    let flags = u32::from_le_bytes(
        original[NSO_FLAGS..NSO_FLAGS + 4]
            .try_into()
            .expect("four bytes"),
    );
    if flags & NSO_COMPRESSION_MASK != 0 {
        return Err(format!(
            "{} is a compressed NSO (header flags 0x{flags:X}); ExeFS patches apply only to the uncompressed copy in game/dump/exefs. The file was left unchanged, and the build stopped before lifting code.",
            main.display()
        ));
    }
    let segs = nso_segments(&original, original.len() as u64)?;
    let problems = plan_problems(ins, &segs, sites);
    if !problems.is_empty() {
        return Err(format!("{}; nothing was written", problems.join("\n")));
    }
    let original_sha = hash(&original);
    let mut bytes = original.clone();
    let mut count = 0;
    let mut patched_memory: Vec<(u64, u64)> = Vec::new();
    for p in ins.patches.iter().filter(|p| p.error.is_none()) {
        for r in &p.records {
            let end = r
                .offset
                .checked_add(r.bytes.len())
                .ok_or_else(|| format!("{}: the range overflows", p.label()))?;
            let (_, mem_lo, mem_hi) = record_memory_range(&segs, r).map_err(|why| {
                format!(
                    "{}: record 0x{:X}-0x{:X} {why}; nothing was written",
                    p.label(),
                    r.offset,
                    end
                )
            })?;
            if end > bytes.len() {
                return Err(format!(
                    "{}: 0x{:X}-0x{:X} is past the end of {}",
                    p.label(),
                    r.offset,
                    end,
                    main.display()
                ));
            }
            bytes[r.offset..end].copy_from_slice(&r.bytes);
            patched_memory.push((mem_lo, mem_hi));
            count += 1;
        }
    }
    patched_memory.sort_unstable();
    let mut plain_ranges: Vec<(u64, u64)> = Vec::new();
    for (lo, hi) in patched_memory {
        let lo = lo & !3;
        let hi = (hi.saturating_add(3)) & !3;
        if let Some(last) = plain_ranges.last_mut() {
            if lo <= last.1 {
                last.1 = last.1.max(hi);
                continue;
            }
        }
        plain_ranges.push((lo, hi));
    }
    if let Some(why) = corrupted_relocated_pointer(ins, &original, &bytes) {
        return Err(why);
    }
    let patched_sha = hash(&bytes);
    if bytes != original {
        let tmp = main.with_extension("patched.tmp");
        std::fs::write(&tmp, &bytes).map_err(|e| format!("writing {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, main).map_err(|e| format!("replacing {}: {e}", main.display()))?;
    }
    let audit = audit_for(ins, &original_sha, &patched_sha);
    if let Some(path) = audit_path() {
        if let Err(e) = std::fs::write(
            &path,
            serde_json::to_string_pretty(&audit).unwrap_or_default(),
        ) {
            eprintln!("writing {}: {e}", path.display());
        }
    }
    Ok(Applied {
        fingerprint: ins.fingerprint(),
        original_sha256: original_sha,
        patched_sha256: patched_sha,
        count,
        plain_ranges,
    })
}

/// Record the applied set after the build has succeeded. Until this is done,
/// Play treats the active set as newer than the executable.
pub fn record(ins: &Inspection, applied: &Applied) -> Result<(), String> {
    let path = state_path().ok_or(crate::platform::NO_DATA_DIR)?;
    let state = audit_for(ins, &applied.original_sha256, &applied.patched_sha256);
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&state).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("writing {}: {e}", path.display()))
}

pub fn read_state() -> Option<Audit> {
    let text = std::fs::read_to_string(state_path()?).ok()?;
    serde_json::from_str(&text).ok()
}

/// Whether the executable predates the current active patch set. No active
/// patches and no recorded state is a normal build; active patches with no
/// recorded state are always stale.
pub fn is_stale(ins: &Inspection, state: Option<&Audit>) -> bool {
    let Some(state) = state else {
        return ins.has_active();
    };
    state.fingerprint != ins.fingerprint() || state.build_id != ins.main_build
}

pub fn needs_build(ins: &Inspection) -> bool {
    is_stale(ins, read_state().as_ref())
}

/// The error Play returns when the installed ExeFS patches cannot be applied.
///
/// A prebuilt engine that was never built in this folder has no lifted `main`
/// (`game\dump\exefs\main`), so the patch checks have no build ID to compare
/// against. Say plainly that the game must be rebuilt first instead of leaving
/// "main's build ID is not available" as the reason, then list each patch.
pub fn play_refusal(main_build: Option<&str>, ins: &Inspection) -> String {
    let why = ins.refusal();
    if main_build.is_none() && !ins.patches.is_empty() {
        return format!(
            "the installed ExeFS patches cannot be applied: the game must be rebuilt first. This install has no usable lifted main (game\\dump\\exefs\\main) to check them against, so the prebuilt engine cannot include them. Press Build the game, then Play again.\n{why}"
        );
    }
    format!("the installed ExeFS patches cannot be applied: {why}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ew-patches-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn ips(offset: u32, data: &[u8], wide: bool) -> Vec<u8> {
        let mut v = if wide {
            b"IPS32".to_vec()
        } else {
            b"PATCH".to_vec()
        };
        if wide {
            v.extend_from_slice(&offset.to_be_bytes());
        } else {
            v.extend_from_slice(&offset.to_be_bytes()[1..]);
        }
        v.extend_from_slice(&(data.len() as u16).to_be_bytes());
        v.extend_from_slice(data);
        v.extend_from_slice(if wide { b"EEOF" } else { b"EOF" });
        v
    }

    #[test]
    fn validation_checks_patch_syntax_without_a_game_build() {
        let d = temp("validate");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let ips_path = d.join("a.ips");
        std::fs::write(&ips_path, ips(0x120, &[1, 2], false)).unwrap();
        assert_eq!(validate_patch_file(&ips_path).unwrap(), Format::Ips);
        let ips32_path = d.join("b.ips32");
        std::fs::write(&ips32_path, ips(0x120, &[3], true)).unwrap();
        assert_eq!(validate_patch_file(&ips32_path).unwrap(), Format::Ips32);
        let pch = d.join("c.pchtxt");
        std::fs::write(
            &pch,
            format!("@nsobid-{id}\n@flag offset_shift 0x100\n1000 AA BB\n"),
        )
        .unwrap();
        assert_eq!(validate_patch_file(&pch).unwrap(), Format::Pchtxt);
        let bad = d.join("d.ips");
        std::fs::write(&bad, "not a patch").unwrap();
        assert!(validate_patch_file(&bad).unwrap_err().contains("PATCH"));
        let bad_pch = d.join("e.pchtxt");
        std::fs::write(&bad_pch, "1000 AA\n").unwrap();
        assert!(validate_patch_file(&bad_pch)
            .unwrap_err()
            .contains("@nsobid"));
        let bad_utf = d.join("f.pchtxt");
        std::fs::write(&bad_utf, [0xff, 0xfe, 0x00]).unwrap();
        assert!(validate_patch_file(&bad_utf).unwrap_err().contains("UTF-8"));
        assert!(validate_patch_file(&d.join("a.txt")).is_err());
        assert!(validate_patch_file(&d.join("missing.ips")).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn reads_ips_and_ips32() {
        let (f, r) = parse_ips(&ips(0x120, &[1, 2, 3], false), Some(0x1000)).unwrap();
        assert_eq!(f, Format::Ips);
        assert_eq!(r[0].offset, 0x120);
        assert_eq!(r[0].bytes, vec![1, 2, 3]);
        let (f, r) = parse_ips(&ips(0x200, &[9, 8], true), Some(0x1000)).unwrap();
        assert_eq!(f, Format::Ips32);
        assert_eq!(r[0].offset, 0x200);
    }

    #[test]
    fn reads_rle_and_refuses_malformed_rle() {
        let mut v = b"PATCH".to_vec();
        v.extend_from_slice(&[0, 1, 0x20, 0, 0, 0, 4, 0xAB]);
        v.extend_from_slice(b"EOF");
        let (_, r) = parse_ips(&v, Some(0x1000)).unwrap();
        assert_eq!(r[0].bytes, vec![0xAB; 4]);
        let mut bad = b"PATCH".to_vec();
        bad.extend_from_slice(&[0, 1, 0x20, 0, 0, 0, 0, 0xAB]);
        bad.extend_from_slice(b"EOF");
        assert!(parse_ips(&bad, None).unwrap_err().contains("zero run"));
    }

    #[test]
    fn refuses_truncated_and_out_of_bounds() {
        assert!(parse_ips(b"PATCH\x00", None).unwrap_err().contains("EOF"));
        let mut v = ips(0x100, &[1, 2], false);
        v.truncate(v.len() - 4);
        assert!(parse_ips(&v, None).is_err());
        assert!(parse_ips(&ips(0x100, &[1; 4], false), Some(0x102))
            .unwrap_err()
            .contains("past the end"));
        assert!(parse_ips(&ips(0x20, &[1], false), None)
            .unwrap_err()
            .contains("NSO header"));
    }

    #[test]
    fn refuses_overlapping_records_and_empty_files() {
        let mut v = b"PATCH".to_vec();
        v.extend_from_slice(&[0, 1, 0x10, 0, 2, 1, 2]);
        v.extend_from_slice(&[0, 1, 0x11, 0, 2, 3, 4]);
        v.extend_from_slice(b"EOF");
        assert!(parse_ips(&v, None).unwrap_err().contains("overlap"));
        assert!(parse_ips(b"PATCHEOF", None)
            .unwrap_err()
            .contains("no records"));
    }

    #[test]
    fn pchtxt_needs_a_matching_build_and_a_shift() {
        let d = temp("pch");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let path = d.join("fps.pchtxt");
        std::fs::write(
            &path,
            format!(
                "@nsobid-{id}\n@flag print_values\n@flag offset_shift 0x100\n@enabled\n// comment\n0x1000 DE AD BE EF\n@stop\n"
            ),
        )
        .unwrap();
        let (declared, r, enabled) =
            parse_pchtxt(&std::fs::read(&path).unwrap(), Some(id), Some(0x2000)).unwrap();
        assert_eq!(declared, id);
        assert!(enabled);
        assert_eq!(
            r,
            vec![Record {
                offset: 0x1100,
                bytes: vec![0xDE, 0xAD, 0xBE, 0xEF]
            }]
        );
        let wrong = "FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF";
        assert!(
            parse_pchtxt(&std::fs::read(&path).unwrap(), Some(wrong), Some(0x2000))
                .unwrap_err()
                .contains("targets build")
        );
        let missing = "0x1000 DE AD\n";
        assert!(parse_pchtxt(missing.as_bytes(), Some(id), Some(0x2000))
            .unwrap_err()
            .contains("first directive"));
    }

    #[test]
    fn pchtxt_handles_disabled_sections_crlf_and_strings() {
        let d = temp("pch-disabled");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let path = d.join("x.pchtxt");
        std::fs::write(
            &path,
            format!("@nsobid-{id}\r\n@flag offset_shift 0x100\r\n@disabled\r\n1000 00\r\n@enabled\r\n1004 \"AB\\x43\"\r\n"),
        )
        .unwrap();
        let (_, r, enabled) =
            parse_pchtxt(&std::fs::read(&path).unwrap(), Some(id), Some(0x2000)).unwrap();
        assert!(enabled);
        assert_eq!(
            r,
            vec![Record {
                offset: 0x1104,
                bytes: b"ABC".to_vec()
            }]
        );
        let all_off = format!("@nsobid-{id}\n@flag offset_shift 0x100\n@disabled\n1000 00\n");
        let (_, r, on) = parse_pchtxt(all_off.as_bytes(), Some(id), Some(0x2000)).unwrap();
        assert!(r.is_empty() && !on);
    }

    #[test]
    fn pchtxt_rejects_unknown_syntax_and_bad_offsets() {
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let base = format!("@nsobid-{id}\n@flag offset_shift 0x100\n");
        assert!(parse_pchtxt(format!("{base}1000 GG\n").as_bytes(), Some(id), None).is_err());
        assert!(
            parse_pchtxt(format!("@nsobid-{id}\n20 00\n").as_bytes(), Some(id), None)
                .unwrap_err()
                .contains("header")
        );
        assert!(parse_pchtxt(
            format!("{base}FFFFFFFF 00\n").as_bytes(),
            Some(id),
            Some(0x100)
        )
        .unwrap_err()
        .contains("past the end"));
        assert!(
            parse_pchtxt(format!("{base}@what\n").as_bytes(), Some(id), None)
                .unwrap_err()
                .contains("unsupported directive")
        );
        // A file without offset_shift uses absolute uncompressed-NSO offsets,
        // which is also the IPSwitch format; it is valid, not an error.
        let (_, r, on) = parse_pchtxt(
            format!("@nsobid-{id}\n1000 00\n").as_bytes(),
            Some(id),
            None,
        )
        .unwrap();
        assert!(on);
        assert_eq!(r[0].offset, 0x1000);
    }

    #[test]
    fn pchtxt_reads_joined_bytes_and_a_padded_build_id() {
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let pad = "0".repeat(24);
        let text = format!("@nsobid-{id}{pad}\n1000 A8124079\n1010 A812 40 79\n");
        let (declared, r, on) = parse_pchtxt(text.as_bytes(), Some(id), None).unwrap();
        assert_eq!(declared, id);
        assert!(on);
        assert_eq!(r[0].bytes, vec![0xA8, 0x12, 0x40, 0x79]);
        assert_eq!(r[1].bytes, r[0].bytes);
        for bad in ["A81", "A8 1", "A8124G"] {
            let text = format!("@nsobid-{id}\n1000 {bad}\n");
            assert!(parse_pchtxt(text.as_bytes(), Some(id), None).is_err());
        }
        let not_padding = format!("@nsobid-{id}{}\n1000 00\n", "1".repeat(24));
        assert!(parse_pchtxt(not_padding.as_bytes(), Some(id), None).is_err());
    }

    #[test]
    fn a_mod_with_a_patch_per_game_build_uses_only_the_matching_one() {
        let d = temp("builds");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let other = "FEDCBA9876543210FEDCBA9876543210FEDCBA98";
        let mods = d.join("mods");
        let ex = mods.join("Multi/exefs");
        std::fs::create_dir_all(&ex).unwrap();
        let look = || inspect(&mods, Some(id.into()), Some(0x2000));
        // Past the end of this main, which says nothing about the other build's.
        let wrong = ex.join("b.pchtxt");
        std::fs::write(&wrong, format!("@nsobid-{other}\n9000 AA BB\n")).unwrap();
        std::fs::write(
            ex.join(format!("{other}.ips")),
            ips(0x120, &[1, 2, 3], false),
        )
        .unwrap();
        assert!(
            !look().can_build(),
            "only patches for another build: refused"
        );

        std::fs::write(ex.join("a.pchtxt"), format!("@nsobid-{id}\n1000 CC DD\n")).unwrap();
        let i = look();
        assert!(i.can_build(), "{}", i.refusal());
        assert_eq!(i.skipped().len(), 2);
        let main = d.join("main");
        let mut bytes = vec![0u8; 0x2000];
        bytes[..4].copy_from_slice(b"NSO0");
        bytes[0x10..0x14].copy_from_slice(&0x100u32.to_le_bytes()); // text: file offset
        bytes[0x18..0x1C].copy_from_slice(&0x1F00u32.to_le_bytes()); // text: size
        std::fs::write(&main, &bytes).unwrap();
        assert_eq!(apply(&i, &main, &[]).unwrap().count, 1);
        bytes[0x1000..0x1002].copy_from_slice(&[0xCC, 0xDD]);
        assert_eq!(std::fs::read(&main).unwrap(), bytes);

        // Another mod's matching patch does not excuse a mod that has none.
        let lone = mods.join("Lone/exefs");
        std::fs::create_dir_all(&lone).unwrap();
        std::fs::copy(&wrong, lone.join("b.pchtxt")).unwrap();
        assert_eq!(look().errors().len(), 1);
        std::fs::remove_dir_all(mods.join("Lone")).unwrap();

        // A malformed file still stops the build, whatever build it names.
        std::fs::write(&wrong, format!("@nsobid-{other}\n1000 GG\n")).unwrap();
        assert!(!look().can_build());
        let _ = std::fs::remove_dir_all(d);
    }

    /// Play on an install with a prebuilt engine and no lifted main cannot check
    /// the mods' patches against a build ID: the refusal must say plainly that
    /// the game has to be rebuilt first, and still name the patches.
    #[test]
    fn play_refusal_without_a_lifted_main_asks_for_a_rebuild_first() {
        let d = temp("play-refusal");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let ex = d.join("mods/RuntimePatcher/exefs");
        std::fs::create_dir_all(&ex).unwrap();
        std::fs::write(
            ex.join("reliance.pchtxt"),
            format!(
                "@nsobid-{id}{}\n@flag offset_shift 0x100\n@enabled\n1000 A8124079\n",
                "0".repeat(24)
            ),
        )
        .unwrap();
        let no_main = inspect(&d.join("mods"), None, None);
        assert!(!no_main.can_build(), "no main means no build ID to check");
        let msg = play_refusal(None, &no_main);
        assert!(msg.contains("the game must be rebuilt first"), "{msg}");
        assert!(
            msg.contains("Press Build the game, then Play again"),
            "{msg}"
        );
        assert!(msg.contains("no usable lifted main"), "{msg}");
        assert!(msg.contains("RuntimePatcher / reliance.pchtxt"), "{msg}");

        // With a lifted main the reason is the patch itself, not a missing
        // build: the message must not tell the player to rebuild.
        let other = "FEDCBA9876543210FEDCBA9876543210FEDCBA98";
        let known = inspect(&d.join("mods"), Some(other.into()), Some(0x2000));
        assert!(!known.can_build());
        let msg = play_refusal(Some(other), &known);
        assert!(!msg.contains("must be rebuilt first"), "{msg}");
        assert!(msg.contains("targets build"), "{msg}");

        // No patch files: nothing is refused, even without a lifted main.
        let empty = temp("play-refusal-empty");
        let clean = inspect(&empty.join("mods"), None, None);
        assert!(clean.can_build());
        let _ = std::fs::remove_dir_all(d);
        let _ = std::fs::remove_dir_all(empty);
    }

    #[test]
    fn inspection_finds_conflicts_and_identical_overlaps() {
        let d = temp("inspect");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let mods = d.join("mods");
        let a = mods.join("Alpha/exefs");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(a.join(format!("{id}.ips")), ips(0x120, &[1, 2, 3], false)).unwrap();
        let b = mods.join("Beta/exefs");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join(format!("{id}.ips")), ips(0x122, &[4, 5], false)).unwrap();
        let i = inspect(&mods, Some(id.into()), Some(0x1000));
        assert_eq!(i.errors().len(), 0, "{:?}", i.errors());
        assert!(i
            .conflicts
            .iter()
            .any(|c| c.start == 0x122 && c.end == 0x123 && c.differing));
        // Same bytes at the same place is an overlap, not a conflict.
        let d2 = temp("inspect-same");
        std::fs::create_dir_all(d2.join("mods/Alpha/exefs")).unwrap();
        std::fs::create_dir_all(d2.join("mods/Beta/exefs")).unwrap();
        std::fs::write(
            d2.join("mods/Alpha/exefs").join(format!("{id}.ips")),
            ips(0x120, &[1, 2], false),
        )
        .unwrap();
        std::fs::write(
            d2.join("mods/Beta/exefs").join(format!("{id}.ips")),
            ips(0x120, &[1, 2], false),
        )
        .unwrap();
        let i = inspect(&d2.join("mods"), Some(id.into()), Some(0x1000));
        assert!(i.can_build());
        assert!(i.conflicts.iter().any(|c| !c.differing));
    }

    #[test]
    fn multiple_patches_in_a_mod_and_multiple_mods_apply_in_deterministic_order() {
        let d = temp("multi-order");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let mods = d.join("mods");
        // Created out of order: filesystem enumeration must not decide the order.
        let beta = mods.join("Beta/exefs");
        std::fs::create_dir_all(&beta).unwrap();
        std::fs::write(beta.join("z.pchtxt"), format!("@nsobid-{id}\n140 DE AD\n")).unwrap();
        let alpha = mods.join("Alpha/exefs");
        std::fs::create_dir_all(alpha.join("b")).unwrap();
        std::fs::write(alpha.join("a.pchtxt"), format!("@nsobid-{id}\n120 11 22\n")).unwrap();
        std::fs::write(
            alpha.join("b").join(format!("{id}.ips")),
            ips(0x130, &[33, 44], false),
        )
        .unwrap();
        let i = inspect(&mods, Some(id.into()), Some(0x2000));
        assert!(i.can_build(), "{}", i.refusal());
        let order: Vec<(&str, &str)> = i
            .patches
            .iter()
            .map(|p| (p.mod_name.as_str(), p.file.as_str()))
            .collect();
        assert_eq!(
            order,
            vec![
                ("Alpha", "a.pchtxt"),
                ("Alpha", "b/0123456789ABCDEF0123456789ABCDEF01234567.ips"),
                ("Beta", "z.pchtxt"),
            ]
        );
        assert_eq!(
            i.fingerprint(),
            inspect(&mods, Some(id.into()), Some(0x2000)).fingerprint()
        );
        let main = d.join("main");
        let mut bytes = vec![0u8; 0x2000];
        bytes[..4].copy_from_slice(b"NSO0");
        bytes[0x10..0x14].copy_from_slice(&0x100u32.to_le_bytes()); // text: file offset
        bytes[0x18..0x1C].copy_from_slice(&0x1F00u32.to_le_bytes()); // text: size
        std::fs::write(&main, &bytes).unwrap();
        assert_eq!(apply(&i, &main, &[]).unwrap().count, 3);
        let after = std::fs::read(&main).unwrap();
        assert_eq!(&after[0x120..0x122], &[0x11, 0x22]);
        assert_eq!(&after[0x130..0x132], &[33, 44]);
        assert_eq!(&after[0x140..0x142], &[0xDE, 0xAD]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_patch_only_mod_is_installed_and_applied_to_the_copy() {
        let d = temp("end-to-end");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let staged = d.join("staged");
        std::fs::create_dir_all(staged.join("exefs")).unwrap();
        std::fs::write(
            staged.join("exefs").join(format!("{id}.ips")),
            ips(0x120, &[0xAA, 0xBB], false),
        )
        .unwrap();
        let mods = d.join("mods");
        let installed = crate::mods::install_from(
            &staged,
            &mods,
            &crate::mods::Info {
                title: "Patch only".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(installed.mods, vec!["Patch only".to_string()]);
        assert!(installed.needs_build);
        assert!(!installed.exefs_only);
        // The synthetic uncompressed main has an NSO header and enough room.
        let main = d.join("main");
        let dump = d.join("dump");
        let mut bytes = vec![0u8; 0x400];
        bytes[..4].copy_from_slice(b"NSO0");
        bytes[0x10..0x14].copy_from_slice(&0x100u32.to_le_bytes()); // text: file offset
        bytes[0x18..0x1C].copy_from_slice(&0x300u32.to_le_bytes()); // text: size
        bytes[0x40..0x54].copy_from_slice(&(0..20).map(|i| i as u8).collect::<Vec<_>>());
        std::fs::write(&dump, &bytes).unwrap();
        std::fs::copy(&dump, &main).unwrap();
        let bid = main_build_id(&main).unwrap();
        // The installed folder: a patch for another build installs switched
        // off, so its name is not fixed here.
        let mut folder = std::fs::read_dir(&mods)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_dir())
            .unwrap();
        // A patch for another build installs switched off; this test patches the copy directly.
        let name = folder.file_name().unwrap().to_string_lossy().into_owned();
        if let Some(on) = name.strip_prefix('_') {
            std::fs::rename(&folder, folder.with_file_name(on)).unwrap();
            folder = folder.with_file_name(on);
        }
        // Rename the installed patch for this synthetic build ID.
        let source = folder.join("exefs").join(format!("{id}.ips"));
        let target = folder.join("exefs").join(format!("{bid}.ips"));
        std::fs::rename(&source, &target).unwrap();
        let ins = inspect(&mods, Some(bid.clone()), Some(0x400));
        assert!(ins.can_build(), "{:?}", ins.errors());
        let applied = apply(&ins, &main, &[]).unwrap();
        assert_eq!(applied.count, 1);
        assert_eq!(applied.plain_ranges, vec![(0x20, 0x24)]); // file 0x120 - text file 0x100 = memory 0x20
        assert_ne!(applied.original_sha256, applied.patched_sha256);
        let after = std::fs::read(&main).unwrap();
        assert_eq!(&after[0x120..0x122], &[0xAA, 0xBB]);
        assert_eq!(
            std::fs::read(&dump).unwrap(),
            bytes,
            "the dump was not modified"
        );
        // A changed file changes the identity, and the build is stale.
        std::fs::write(&target, ips(0x124, &[0xCC], false)).unwrap();
        let changed = inspect(&mods, Some(bid), Some(0x400));
        assert_ne!(ins.fingerprint(), changed.fingerprint());
    }

    #[test]
    fn apply_refuses_a_compressed_nso_without_touching_it() {
        let d = temp("compressed");
        let main = d.join("main");
        let mut bytes = vec![0u8; 0x400];
        bytes[..4].copy_from_slice(b"NSO0");
        bytes[NSO_FLAGS..NSO_FLAGS + 4].copy_from_slice(&0xBFu32.to_le_bytes());
        bytes[0x40..0x54].copy_from_slice(&(0..20).map(|i| i as u8).collect::<Vec<_>>());
        std::fs::write(&main, &bytes).unwrap();
        let ins = inspect(
            &d.join("mods"),
            main_build_id(&main),
            Some(bytes.len() as u64),
        );
        let error = apply(&ins, &main, &[]).unwrap_err();
        assert!(error.contains("compressed NSO"), "{error}");
        assert!(error.contains("left unchanged"), "{error}");
        assert_eq!(
            std::fs::read(&main).unwrap(),
            bytes,
            "a refused patch must not rewrite the input"
        );
    }

    /// A small uncompressed NSO with MOD0 and one DT_RELR table: two in-place relocated pointer slots, image
    /// address 0x500 (a plain entry) and 0x508 (through the bitmap). The text segment maps file 0x100 to image 0,
    /// so image address == file offset - 0x100 and the slots live at file 0x600 and 0x608.
    fn relr_main() -> Vec<u8> {
        let mut b = vec![0u8; 0x100 + 0x800];
        b[..4].copy_from_slice(b"NSO0");
        b[0x10..0x14].copy_from_slice(&0x100u32.to_le_bytes()); // text: file offset
        b[0x18..0x1C].copy_from_slice(&0x800u32.to_le_bytes()); // text: memory size
        let img = &mut b[0x100..];
        img[4..8].copy_from_slice(&0x200u32.to_le_bytes()); // MOD0 at image 0x200
        img[0x200..0x204].copy_from_slice(b"MOD0");
        img[0x204..0x208].copy_from_slice(&0x10i32.to_le_bytes()); // dynamic table at 0x210
        for (i, (tag, val)) in [(DT_RELR, 0x300u64), (DT_RELRSZ, 16), (0, 0)]
            .into_iter()
            .enumerate()
        {
            let at = 0x210 + 16 * i;
            img[at..at + 8].copy_from_slice(&tag.to_le_bytes());
            img[at + 8..at + 16].copy_from_slice(&val.to_le_bytes());
        }
        img[0x300..0x308].copy_from_slice(&0x500u64.to_le_bytes()); // first slot
        img[0x308..0x310].copy_from_slice(&3u64.to_le_bytes()); // bitmap: bit 1 -> 0x508
        img[0x500..0x508].copy_from_slice(&0x180u64.to_le_bytes()); // the addends: in-image addresses
        img[0x508..0x510].copy_from_slice(&0x200u64.to_le_bytes());
        b
    }

    #[test]
    fn apply_refuses_a_patch_that_breaks_a_relocated_pointer() {
        let d = temp("relr");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let main = d.join("main");
        let bytes = relr_main();
        std::fs::write(&main, &bytes).unwrap();
        let ex = d.join("mods/Cave/exefs");
        std::fs::create_dir_all(&ex).unwrap();
        let file = ex.join(format!("{id}.ips"));
        let ins = || inspect(&d.join("mods"), Some(id.into()), Some(bytes.len() as u64));

        // A cave at file 0x5F0, 0x20 bytes long, like the Gift Taste Helper record: it covers both slots.
        let mut cave = vec![0xAAu8; 0x20];
        cave[0x10..0x18].copy_from_slice(&0x180u64.to_le_bytes()); // slot 0x500 (file 0x600) stays in the image
        cave[0x18..0x20].copy_from_slice(&0xB40002A117F16ED8u64.to_le_bytes()); // slot 0x508 (file 0x608) does not
        std::fs::write(&file, ips(0x5F0, &cave, false)).unwrap();
        let plan = ins();
        assert!(plan.can_build(), "{:?}", plan.errors());
        let why = apply(&plan, &main, &[]).unwrap_err();
        assert!(why.contains(&format!("Cave / {id}.ips")), "{why}");
        assert!(why.contains("0x5F0-0x610"), "{why}");
        assert!(why.contains("0x608"), "{why}");
        assert!(why.contains("0x508"), "{why}");
        assert!(why.contains("0xB40002A117F16ED8"), "{why}");
        assert!(why.contains("left unchanged"), "{why}");
        assert_eq!(
            std::fs::read(&main).unwrap(),
            bytes,
            "a refused patch must not rewrite the input"
        );

        // The same cave with in-image values in both slots is allowed: retargeting a pointer inside the image is fine.
        cave[0x18..0x20].copy_from_slice(&0x200u64.to_le_bytes());
        std::fs::write(&file, ips(0x5F0, &cave, false)).unwrap();
        let plan = ins();
        let applied = apply(&plan, &main, &[]).unwrap();
        assert_eq!(applied.count, 1);
        let mut want = bytes.clone();
        want[0x5F0..0x610].copy_from_slice(&cave);
        assert_eq!(std::fs::read(&main).unwrap(), want);

        // The plain entry at file 0x600 is checked too, and a value equal to the image size is already outside.
        std::fs::write(&main, &bytes).unwrap();
        cave[0x10..0x18].copy_from_slice(&0x800u64.to_le_bytes());
        std::fs::write(&file, ips(0x5F0, &cave, false)).unwrap();
        let why = apply(&ins(), &main, &[]).unwrap_err();
        assert!(
            why.contains("0x600") && why.contains("0x500") && why.contains("0x800"),
            "{why}"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_changed_patch_set_is_stale_and_an_empty_one_is_normal() {
        let d = temp("stale");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let ex = d.join("mods/Foo/exefs");
        std::fs::create_dir_all(&ex).unwrap();
        let file = ex.join(format!("{id}.ips"));
        std::fs::write(&file, ips(0x120, &[1], false)).unwrap();
        let ins = inspect(&d.join("mods"), Some(id.into()), Some(0x1000));
        assert!(ins.has_active());
        assert!(
            is_stale(&ins, None),
            "active patches and no recorded build must ask for a build"
        );
        let state = Audit {
            fingerprint: ins.fingerprint(),
            build_id: ins.main_build.clone(),
            ..Audit::default()
        };
        assert!(!is_stale(&ins, Some(&state)));
        std::fs::write(&file, ips(0x120, &[2], false)).unwrap();
        let changed = inspect(&d.join("mods"), Some(id.into()), Some(0x1000));
        assert!(
            is_stale(&changed, Some(&state)),
            "a changed patch must invalidate the build"
        );
        // Removing the patch also needs one rebuild to take it out of the exe.
        std::fs::remove_file(&file).unwrap();
        let empty = inspect(
            &d.join("mods"),
            Some(state.build_id.clone().unwrap()),
            Some(0x1000),
        );
        assert!(!empty.has_active());
        assert!(
            is_stale(&empty, Some(&state)),
            "removing the last patch must invalidate the build"
        );
        let empty_state = Audit {
            fingerprint: empty.fingerprint(),
            build_id: empty.main_build.clone(),
            ..Audit::default()
        };
        assert!(
            !is_stale(&empty, Some(&empty_state)),
            "a build with no patches is current"
        );
        assert!(
            !is_stale(&empty, None),
            "a build with no patches and no recorded state is normal"
        );
    }

    #[test]
    fn disabled_mods_are_not_inspected() {
        let d = temp("disabled");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let ex = d.join("mods/_Off/exefs");
        std::fs::create_dir_all(&ex).unwrap();
        std::fs::write(ex.join(format!("{id}.ips")), ips(0x120, &[1], false)).unwrap();
        let i = inspect(&d.join("mods"), Some(id.into()), Some(0x1000));
        assert!(
            i.patches.is_empty(),
            "a switched-off mod must not contribute patches"
        );
    }

    #[test]
    fn mixed_romfs_and_patch_mods_install_together() {
        let d = temp("mixed");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let staged = d.join("staged/Variant");
        std::fs::create_dir_all(staged.join("romfs/GameData")).unwrap();
        std::fs::create_dir_all(staged.join("exefs")).unwrap();
        std::fs::write(staged.join("romfs/GameData/Person.bin"), b"x").unwrap();
        std::fs::write(
            staged.join("exefs").join(format!("{id}.ips")),
            ips(0x120, &[1], false),
        )
        .unwrap();
        let mods = d.join("mods");
        let installed = crate::mods::install_from(
            &staged,
            &mods,
            &crate::mods::Info {
                title: "Mixed".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(installed.mods, vec!["Mixed".to_string()]);
        assert!(installed.needs_build && !installed.patch_only);
        let list = crate::mods::list(&mods);
        assert_eq!(list.len(), 1);
        assert!(
            list[0].has_romfs && list[0].has_patches,
            "both halves must stay in one mod"
        );
        // A patch for another build installs switched off: the folder name is not fixed here.
        let folder = std::fs::read_dir(&mods)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_dir())
            .unwrap();
        assert!(folder.join("romfs/GameData/Person.bin").is_file());
        assert!(folder.join("exefs").join(format!("{id}.ips")).is_file());
    }

    #[test]
    fn wrong_build_id_and_non_main_are_refused() {
        let d = temp("wrong");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let other = "FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF";
        let ex = d.join("mods/Foo/exefs");
        std::fs::create_dir_all(&ex).unwrap();
        std::fs::write(ex.join(format!("{other}.ips")), ips(0x120, &[1], false)).unwrap();
        let i = inspect(&d.join("mods"), Some(id.into()), Some(0x1000));
        assert!(!i.can_build());
        assert!(i.errors()[0]
            .error
            .as_deref()
            .unwrap_or("")
            .contains("this main is"));
        let d2 = temp("nonmain");
        let ex2 = d2.join("mods/Foo/exefs");
        std::fs::create_dir_all(&ex2).unwrap();
        std::fs::write(ex2.join("sdk.ips"), ips(0x120, &[1], false)).unwrap();
        let i = inspect(&d2.join("mods"), Some(id.into()), Some(0x1000));
        assert!(i.errors()[0]
            .error
            .as_deref()
            .unwrap_or("")
            .contains("only main"));
    }

    /// An NSO header with separated text, rodata and data segments (file offsets, memory offsets, sizes):
    /// text 0x100..0x200 -> memory 0..0x100, rodata 0x220..0x260 -> memory 0x1000..0x1040,
    /// data 0x260..0x280 -> memory 0x2000..0x2020. The 0x200..0x220 gap is padding no patch may write.
    fn segmented_main() -> Vec<u8> {
        let mut b = vec![0u8; 0x280];
        b[..4].copy_from_slice(b"NSO0");
        b[0x40..0x54].copy_from_slice(&(0..20).map(|i| i as u8).collect::<Vec<_>>());
        let mut seg = |i: usize, file: u32, mem: u32, size: u32| {
            let at = 0x10 + 0x10 * i;
            b[at..at + 4].copy_from_slice(&file.to_le_bytes());
            b[at + 4..at + 8].copy_from_slice(&mem.to_le_bytes());
            b[at + 8..at + 12].copy_from_slice(&size.to_le_bytes());
        };
        seg(0, 0x100, 0, 0x100);
        seg(1, 0x220, 0x1000, 0x40);
        seg(2, 0x260, 0x2000, 0x20);
        b
    }

    fn one_patch(id: &str, pchtxt: &str) -> (PathBuf, Inspection) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let d = temp(&format!("plan-{}", NEXT.fetch_add(1, Ordering::SeqCst)));
        let ex = d.join("mods/Patch/exefs");
        std::fs::create_dir_all(&ex).unwrap();
        std::fs::write(ex.join("changes.pchtxt"), pchtxt).unwrap();
        let ins = inspect(&d.join("mods"), Some(id.into()), Some(0x280));
        (d, ins)
    }

    #[test]
    fn segment_boundaries_padding_and_bss_are_refused() {
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let main = temp("segments").join("main");
        let bytes = segmented_main();
        std::fs::write(&main, &bytes).unwrap();
        let head = format!("@nsobid-{id}\n@flag offset_shift 0x100\n");
        for (line, want) in [
            ("fe AABBCCDD", "straddles the end of main's text segment"),
            ("110 AABB", "outside main's file-backed"),
            ("15e AABBCCDD", "straddles the end of main's rodata segment"),
        ] {
            let (_d, ins) = one_patch(id, &format!("{head}{line}\n"));
            assert!(ins.can_build(), "{line}: {:?}", ins.errors());
            let why = check_plan(&ins, &main, &[]).unwrap_err();
            assert!(why.contains(want), "{line}: {why}");
            assert!(why.contains("Patch / changes.pchtxt"), "{line}: {why}");
            assert!(why.contains("record 0x"), "{line}: {why}");
        }
        // A record wholly inside rodata or data is mapped through its own segment and accepted.
        let (_d, ins) = one_patch(id, &format!("{head}122 5A\n160 11223344\n"));
        assert!(ins.can_build(), "{:?}", ins.errors());
        assert!(check_plan(&ins, &main, &[]).is_ok());
        let applied = apply(&ins, &main, &[]).unwrap();
        assert_eq!(
            applied.plain_ranges,
            vec![(0x1000, 0x1004), (0x2000, 0x2004)]
        );
        let after = std::fs::read(&main).unwrap();
        assert_eq!(after[0x222], 0x5A);
        assert_eq!(&after[0x260..0x264], &[0x11, 0x22, 0x33, 0x44]);
    }

    #[test]
    fn plain_ranges_merge_words_and_the_file_is_removed_when_empty() {
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let main = temp("plain").join("main");
        std::fs::write(&main, segmented_main()).unwrap();
        let head = format!("@nsobid-{id}\n@flag offset_shift 0x100\n");
        let (_d, ins) = one_patch(id, &format!("{head}10 0102\n12 0304\n14 05060708\n18 09\n"));
        let applied = apply(&ins, &main, &[]).unwrap();
        assert_eq!(applied.plain_ranges, vec![(0x10, 0x1C)]);
        let path = main.with_file_name("main.plain");
        assert_eq!(
            write_plain_ranges(&path, &applied.plain_ranges)
                .unwrap()
                .as_deref(),
            Some(path.as_path())
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("10 1c\n"), "{text}");
        assert!(write_plain_ranges(&path, &[]).unwrap().is_none());
        assert!(
            !path.exists(),
            "no ranges must remove the stale file so the lifter stops using --plain"
        );
    }

    #[test]
    fn a_patch_that_writes_a_hook_instruction_is_refused_with_its_files_and_addresses() {
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let main = temp("sites").join("main");
        std::fs::write(&main, segmented_main()).unwrap();
        let head = format!("@nsobid-{id}\n@flag offset_shift 0x100\n");
        let (_d, ins) = one_patch(id, &format!("{head}12 FF\n"));
        let hit = SiteRef {
            kind: "inline".into(),
            addr: MAIN_BASE + 0x10,
            from: "Customizer/exefs/Customizer.sites:2".into(),
        };
        // Writing any byte of the instruction word at memory 0x10 (file 0x110..0x114) collides with the site.
        let why = check_plan(&ins, &main, std::slice::from_ref(&hit)).unwrap_err();
        assert!(why.contains("Patch / changes.pchtxt"), "{why}");
        assert!(why.contains("record 0x112-0x113"), "{why}");
        assert!(why.contains("0x7100000010"), "{why}");
        assert!(
            why.contains("inline site from Customizer/exefs/Customizer.sites:2"),
            "{why}"
        );
        // Another instruction beside it does not collide.
        let away = SiteRef {
            kind: "inline".into(),
            addr: MAIN_BASE + 0x14,
            from: "main.sites".into(),
        };
        assert!(check_plan(&ins, &main, &[away]).is_ok());
        // apply() runs the same check itself, so calling it without check_plan cannot write past a hook site.
        let before = std::fs::read(&main).unwrap();
        let why = apply(&ins, &main, std::slice::from_ref(&hit)).unwrap_err();
        assert!(
            why.contains("record 0x112-0x113") && why.contains("; nothing was written"),
            "{why}"
        );
        assert_eq!(
            std::fs::read(&main).unwrap(),
            before,
            "a refused apply must leave main unchanged"
        );
        // A base main.sites patch/hook at that instruction is a collision too, named as such.
        let mut base = hit;
        base.kind = "patch".into();
        base.from = "main.sites".into();
        let why = check_plan(&ins, &main, &[base]).unwrap_err();
        assert!(why.contains("patch site from main.sites"), "{why}");
    }

    /// A patch that writes the instruction of a switched-off mod's hook site applies: the active configuration decides,
    /// so switching the conflicting mod off unblocks the patch and the build leaves that site out. Switching the mod on
    /// again brings the conflict back, and removing the mod clears it for good.
    #[test]
    fn a_switched_off_mods_site_yields_to_an_active_patch_and_returns_with_the_mod() {
        let root = temp("site-yield");
        let exefs = root.join("game").join("dump").join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        std::fs::write(exefs.join("main"), segmented_main()).unwrap();
        let bid = crate::sites::main_build_id(&root).expect("main's build ID");
        let mods = root.join("mods");
        // Mod B: a patch that writes the instruction word at main 0x10 (file 0x110..0x114).
        let patcher = mods.join("Patcher").join("exefs");
        std::fs::create_dir_all(&patcher).unwrap();
        std::fs::write(
            patcher.join("changes.pchtxt"),
            format!("@nsobid-{bid}\n@flag offset_shift 0x100\n12 FF\n"),
        )
        .unwrap();
        // Mod A: a hook site on that same instruction.
        let hooker = mods.join("Hooker");
        std::fs::create_dir_all(hooker.join("exefs")).unwrap();
        std::fs::write(
            hooker.join("exefs").join("hooker.sites"),
            format!("@nsobid {bid}\ninline 0x7100000010\n"),
        )
        .unwrap();
        let base = crate::sites::base_list(&root);
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        std::fs::write(&base, "midhook 0x7100000020\n").unwrap();

        // The refusal for the current configuration: empty when the plan can be applied, else the message.
        let refusal = |label: &str| -> String {
            let ins = inspect(&mods, crate::sites::main_build_id(&root), Some(0x280));
            assert!(ins.can_build(), "{label}: {:?}", ins.errors());
            assert_eq!(
                ins.patches.len(),
                1,
                "{label}: only the switched-on mod's patch is inspected"
            );
            assert!(ins.conflicts.is_empty(), "{label}: {:?}", ins.conflicts);
            let sites = crate::sites::conflict_sites(&root, &mods).unwrap();
            check_plan(&ins, &exefs.join("main"), &sites)
                .err()
                .unwrap_or_default()
        };

        // Both mods on: the site and the patch collide, and the refusal names the patch, the word and the site's file.
        let why = refusal("both on");
        assert!(
            why.contains("Patcher / changes.pchtxt")
                && why.contains("0x7100000010")
                && why.contains("inline site from Hooker/exefs/hooker.sites"),
            "{why}"
        );
        assert!(crate::sites::left_out_for_patches(&root, &crate::mods::list(&mods)).is_empty());

        // Switch the hooking mod off: its site yields to the patch, so the plan applies and the build says why.
        let off = mods.join("_Hooker");
        std::fs::rename(&hooker, &off).unwrap();
        assert_eq!(refusal("hooking mod off"), "");
        let notes = crate::sites::left_out_for_patches(&root, &crate::mods::list(&mods));
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].contains("'Hooker'")
                && notes[0].contains("0x7100000010")
                && notes[0].contains("switched off"),
            "{:?}",
            notes[0]
        );
        // The merged list for the build keeps main.sites and leaves that one site out; a build stamped with it is current.
        let (path, sites) =
            crate::sites::prepare_at(&root, &mods, &crate::sites::merged_path(&root)).unwrap();
        assert!(sites.is_empty(), "{sites:?}");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("0x7100000020") && !text.contains("0x7100000010"),
            "{text}"
        );
        crate::sites::stamp(&root, &path).unwrap();
        assert_eq!(
            crate::sites::stale_for(&root, &crate::mods::list(&mods)),
            Some(false),
            "the build that left the site out is not stale"
        );
        assert!(
            crate::sites::missing_for(&root, &off).is_empty(),
            "the Mods page must not ask for a rebuild because of the site the patch overrides"
        );
        // Switch the mod on again: its site is back in the merged list and the conflict refuses the build again.
        std::fs::rename(&off, &hooker).unwrap();
        let why = refusal("hooking mod on again");
        assert!(
            why.contains("inline site from Hooker/exefs/hooker.sites"),
            "{why}"
        );
        let (_, sites) =
            crate::sites::prepare_at(&root, &mods, &crate::sites::merged_path(&root)).unwrap();
        assert_eq!(sites.len(), 1, "{sites:?}");

        // Replace the patch with one for another instruction: the site no longer collides, so the mod stays usable.
        std::fs::write(
            patcher.join("changes.pchtxt"),
            format!("@nsobid-{bid}\n@flag offset_shift 0x100\n16 FF\n"),
        )
        .unwrap();
        assert_eq!(refusal("patch moved to another instruction"), "");
        let (_, sites) =
            crate::sites::prepare_at(&root, &mods, &crate::sites::merged_path(&root)).unwrap();
        assert_eq!(
            sites.len(),
            1,
            "the site stays in the build beside the moved patch"
        );

        // Remove the conflicting mod: the patch is eligible and no site is left out.
        std::fs::rename(&hooker, &off).unwrap();
        assert_eq!(refusal("hooking mod off again"), "");
        std::fs::remove_dir_all(&off).unwrap();
        assert_eq!(refusal("hooking mod removed"), "");
        assert!(crate::sites::left_out_for_patches(&root, &crate::mods::list(&mods)).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
