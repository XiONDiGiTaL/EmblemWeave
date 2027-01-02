//! Composing several mods' edits to one shared game asset.
//!
//! The engine is Trinity's `trinity-modweave` (C++); the launcher only
//! orchestrates. For a file two switched-on mods both replace it reads the
//! layout out of the player's own copy of that file, hands the tool the
//! baseline and each mod's version, and reports what came back: composed, or
//! refused with the reason. Nothing here writes into a mod folder, and nothing
//! here decides what the game loads: the panel is the result of the same
//! question the "last mod wins" warning used to answer by name order alone.
//!
//! A GameData table declares its own layout in a header of 32-byte column
//! descriptors, so the table offset, the row stride and the field offsets come
//! from the baseline instead of from a table of hardcoded numbers. A shared
//! file that is not such a table is composed as byte regions, which the engine
//! accepts only when the host asks for it explicitly (`--allow-binary`).

use std::path::{Path, PathBuf};

/// The tool's name on disk, and the name the panel uses for it.
pub const TOOL: &str = "trinity-modweave";

/// The Windows build, embedded the way Trinity Core is, so a clean install
/// composes shared assets without anyone building Trinity's tools first.
const BUNDLED: &[u8] = include_bytes!("../../../assets/modweave/trinity-modweave.exe");

fn exe_name() -> String {
    if cfg!(windows) {
        format!("{TOOL}.exe")
    } else {
        TOOL.to_string()
    }
}

/// Where the composition tool is looked for, in order: the environment (a
/// developer or packager can point at a build), beside the launcher, the
/// launcher's `tools` folder, and the managed tools folder. A missing tool is
/// reported, never worked around.
pub fn tool() -> Option<PathBuf> {
    let exe = exe_name();
    if let Some(set) = std::env::var_os("EMBLEMWEAVE_MODWEAVE").map(PathBuf::from) {
        if set.is_file() {
            return Some(set);
        }
    }
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        candidates.push(dir.join(&exe));
        candidates.push(dir.join("tools").join(&exe));
    }
    if let Some(dir) = crate::config::Config::dir() {
        candidates.push(dir.join("tools").join(TOOL).join(&exe));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Install the embedded copy where `tool()` looks for it. `Ok(Some(message))`
/// means the file was written; `Ok(None)` means the installed copy already is
/// the bundled one. An error is a startup diagnostic, not a reason to stop the
/// launcher: the page then says the tool is missing.
pub fn ensure_installed() -> Result<Option<String>, String> {
    let dir = crate::config::Config::dir()
        .ok_or_else(|| "the launcher data folder is unavailable".to_string())?
        .join("tools")
        .join(TOOL);
    install_in(&dir, BUNDLED)
}

/// The testable part: write `bytes` as the tool under `dir` unless that file
/// already holds exactly them. The launcher owns this folder, so a different
/// copy is replaced; a copy named by `EMBLEMWEAVE_MODWEAVE`, beside the
/// launcher or in its `tools` folder is never touched (`tool()` uses it first).
fn install_in(dir: &Path, bytes: &[u8]) -> Result<Option<String>, String> {
    let name = exe_name();
    let target = dir.join(&name);
    if std::fs::read(&target)
        .map(|have| have == bytes)
        .unwrap_or(false)
    {
        return Ok(None);
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let temporary = dir.join(format!("{name}.tmp"));
    std::fs::write(&temporary, bytes)
        .map_err(|e| format!("writing {}: {e}", temporary.display()))?;
    // Keep the copy being replaced until the new one is in place, so a failed
    // swap leaves a working tool rather than none. Renaming a running program
    // is allowed on Windows, and a half-written one is never what is renamed in.
    let updated = target.exists();
    let previous = dir.join(format!("{name}.old"));
    if updated {
        let _ = std::fs::remove_file(&previous);
        std::fs::rename(&target, &previous).map_err(|e| {
            let _ = std::fs::remove_file(&temporary);
            format!("replacing {}: {e}", target.display())
        })?;
    }
    if let Err(e) = std::fs::rename(&temporary, &target) {
        if updated {
            let _ = std::fs::rename(&previous, &target);
        }
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("moving the tool to {}: {e}", target.display()));
    }
    if updated {
        let _ = std::fs::remove_file(&previous);
    }
    Ok(Some(format!(
        "trinity-modweave {} for the Conflicts panel ({})",
        if updated { "updated" } else { "installed" },
        target.display()
    )))
}

/// Compositions are cached by their fingerprint, so re-opening the page (or a
/// second launcher start) does not recompose the same inputs.
pub fn cache_dir() -> Option<PathBuf> {
    crate::config::Config::dir().map(|dir| dir.join("modweave-cache"))
}

/// A path the engine calls a file inside the RomFS: `gamedata/item.bin`. The
/// file system in the game ignores case, and so does the launcher's conflict
/// list, so a path is resolved by matching each part when it does not exist as
/// written (on Linux, where names are case-sensitive).
pub fn resolve_ci(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        let exact = path.join(part);
        if exact.is_file() || exact.is_dir() {
            path = exact;
            continue;
        }
        let entry = std::fs::read_dir(&path)
            .ok()?
            .flatten()
            .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(part))?;
        path = entry.path();
    }
    path.is_file().then_some(path)
}

/// A fixed-size table inside an asset, as the engine's `fixed-record` adapter
/// wants it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableSpec {
    pub table_offset: u64,
    pub stride: u32,
    /// `(name, offset in the row, width)`. Only whole numeric fields (1, 2, 4
    /// or 8 bytes) are declared: the adapter cannot express a wider one, and a
    /// mod that moves a wider one is a structural change the engine refuses
    /// rather than a field write.
    pub fields: Vec<(String, u32, u32)>,
}

fn text_at(bytes: &[u8], ptr: u64) -> Option<String> {
    let start = 32usize.checked_add(usize::try_from(ptr).ok()?)?;
    let rest = bytes.get(start..)?;
    let end = rest.iter().position(|&c| c == 0)?;
    let text = std::str::from_utf8(&rest[..end]).ok()?;
    (!text.is_empty() && text.len() < 96).then(|| text.to_string())
}

/// The table layout a GameData asset declares for itself: 32-byte column
/// descriptors from offset 32 (`name pointer, type pointer, ?, width, offset`),
/// the rows after them, and a row as long as the widest field, rounded up to
/// eight. `None` when the bytes are not such a table.
pub fn table_spec(bytes: &[u8]) -> Option<TableSpec> {
    let u64_at = |o: usize| {
        bytes
            .get(o..o + 8)
            .map(|s| u64::from_le_bytes(s.try_into().unwrap()))
    };
    let i32_at = |o: usize| {
        bytes
            .get(o..o + 4)
            .map(|s| i32::from_le_bytes(s.try_into().unwrap()))
    };
    let mut i = 32usize;
    let mut end = 0usize;
    let mut seen = std::collections::HashSet::new();
    let mut fields = Vec::new();
    while i + 32 <= bytes.len() {
        let (Some(name_ptr), Some(type_ptr)) = (u64_at(i), u64_at(i + 8)) else {
            break;
        };
        let (Some(width), Some(offset)) = (i32_at(i + 24), i32_at(i + 28)) else {
            break;
        };
        if width <= 0 || width > 4096 || offset < 0 {
            break;
        }
        let (Some(name), Some(_)) = (text_at(bytes, name_ptr), text_at(bytes, type_ptr)) else {
            break;
        };
        end = end.max(offset as usize + width as usize);
        // `NAME=OFFSET:WIDTH` is the tool's syntax, so a name carrying either
        // separator is left out rather than sent as a broken field.
        if matches!(width, 1 | 2 | 4 | 8) && seen.insert(name.clone()) && !name.contains(['=', ':'])
        {
            fields.push((name, offset as u32, width as u32));
        }
        i += 32;
    }
    if fields.is_empty() {
        return None;
    }
    let stride = ((end + 7) & !7) as u32;
    if stride < 8 || i + stride as usize > bytes.len() {
        return None;
    }
    fields.retain(|(_, offset, width)| (*offset as usize) + (*width as usize) <= stride as usize);
    Some(TableSpec {
        table_offset: i as u64,
        stride,
        fields,
    })
}

/// One field write the engine applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub record: String,
    pub field: String,
    pub offset: u64,
    pub width: u32,
    pub before: String,
    pub after: String,
    pub mod_name: String,
}

/// One reason the engine would not compose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub kind: String,
    pub detail: String,
    pub mods: Vec<String>,
    pub resolved: bool,
}

/// What came back for one shared file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Every change fitted together; these are the writes that make the file.
    Composed {
        mods: Vec<String>,
        applied: Vec<Applied>,
        output_hash: String,
    },
    /// The mods cannot be applied together; `reason` is the engine's sentence.
    Refused {
        reason: String,
        conflicts: Vec<Note>,
        applied: Vec<Applied>,
    },
    /// No composition was attempted (tool missing, baseline unreadable, or the
    /// tool failed). The page says why and keeps its old warning.
    Unavailable(String),
}

fn hidden(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn json_str(v: &serde_json::Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_string()
}

/// Reads the tool's own report. It prints provenance JSON in both cases: the
/// applied writes, and every conflict with the engine's sentence about it.
fn read_report(stdout: &str) -> Option<(Vec<Applied>, Vec<Note>)> {
    let start = stdout.find('{')?;
    let value: serde_json::Value = serde_json::from_str(&stdout[start..]).ok()?;
    let applied = value
        .get("applied")
        .and_then(|a| a.as_array())
        .map(|a| {
            a.iter()
                .map(|c| Applied {
                    record: json_str(c, "record"),
                    field: json_str(c, "field"),
                    offset: c.get("offset").and_then(|x| x.as_u64()).unwrap_or(0),
                    width: c.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                    before: json_str(c, "before"),
                    after: json_str(c, "after"),
                    mod_name: json_str(c, "mod"),
                })
                .collect()
        })
        .unwrap_or_default();
    let conflicts = value
        .get("conflicts")
        .and_then(|a| a.as_array())
        .map(|a| {
            a.iter()
                .map(|c| Note {
                    kind: json_str(c, "kind"),
                    detail: json_str(c, "detail"),
                    mods: c
                        .get("mods")
                        .and_then(|m| m.as_array())
                        .map(|m| {
                            m.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default(),
                    resolved: c.get("resolved").and_then(|x| x.as_bool()).unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default();
    Some((applied, conflicts))
}

/// Compose one shared asset from the player's baseline and each mod's copy.
/// Never writes the result anywhere: the report is the answer.
pub fn compose(
    base: &Path,
    asset: &str,
    mods: &[(String, PathBuf)],
    cache: Option<&Path>,
) -> Outcome {
    let Some(tool) = tool() else {
        return Outcome::Unavailable(format!("{TOOL} is not installed"));
    };
    let Ok(bytes) = std::fs::read(base) else {
        return Outcome::Unavailable(format!("the game's own {asset} could not be read"));
    };
    let mut cmd = std::process::Command::new(&tool);
    cmd.arg("compose")
        .arg("--base")
        .arg(base)
        .arg("--asset")
        .arg(asset)
        .arg("--game")
        .arg("fortunesweave");
    for (name, file) in mods {
        cmd.arg("--mod").arg(format!("{name}={}", file.display()));
    }
    match table_spec(&bytes) {
        Some(spec) => {
            cmd.arg("--adapter")
                .arg("fixed")
                .arg("--table-offset")
                .arg(spec.table_offset.to_string())
                .arg("--record-size")
                .arg(spec.stride.to_string());
            for (name, offset, width) in &spec.fields {
                cmd.arg("--field").arg(format!("{name}={offset}:{width}"));
            }
        }
        // Not a declared table: each mod's runs of differing bytes form the
        // changes, and the engine is told that is what the host wants.
        None => {
            cmd.arg("--adapter").arg("byte").arg("--allow-binary");
        }
    }
    if let Some(cache) = cache.filter(|dir| std::fs::create_dir_all(dir).is_ok()) {
        cmd.arg("--cache").arg(cache);
    }
    cmd.arg("--verbose");
    let run = hidden(&mut cmd).output();
    let out = match run {
        Ok(out) => out,
        Err(e) => return Outcome::Unavailable(format!("running {TOOL}: {e}")),
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let code = out.status.code().unwrap_or(-1);
    let Some((applied, conflicts)) = read_report(&stdout) else {
        let why = stderr.trim();
        return Outcome::Unavailable(if why.is_empty() {
            format!("{TOOL} printed no report (exit {code})")
        } else {
            why.to_string()
        });
    };
    if code == 0 {
        return Outcome::Composed {
            mods: mods.iter().map(|(name, _)| name.clone()).collect(),
            applied,
            output_hash: stdout
                .split("\"output_hash\": \"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .unwrap_or_default()
                .to_string(),
        };
    }
    // Exit 2 is the engine's refusal; its sentence is on stderr, and the same
    // sentence is the worst conflict's detail.
    let reason = stderr
        .lines()
        .find_map(|l| {
            l.trim()
                .strip_prefix("modweave: refused:")
                .map(|r| r.trim().to_string())
        })
        .or_else(|| conflicts.first().map(|c| c.detail.clone()))
        .unwrap_or_else(|| format!("the mods could not be composed (exit {code})"));
    Outcome::Refused {
        reason,
        conflicts,
        applied,
    }
}

/// The contributing changes, grouped the way the page shows them: one line per
/// mod and field, with how many records it touches and a few of them. A
/// composition of a large table has hundreds of writes, so the panel lists
/// what makes the result rather than every byte of it.
pub fn summary(applied: &[Applied]) -> Vec<String> {
    use std::collections::BTreeMap;
    let mut groups: BTreeMap<(String, String), (usize, Vec<String>)> = BTreeMap::new();
    for a in applied {
        let key = (a.mod_name.clone(), a.field.clone());
        let entry = groups.entry(key).or_default();
        entry.0 += 1;
        if entry.1.len() < 4 && !entry.1.contains(&a.record) {
            entry.1.push(a.record.clone());
        }
    }
    let mut lines: Vec<(usize, String)> = groups
        .into_iter()
        .map(|((mod_name, field), (count, records))| {
            let sample = records.join(", ");
            let more = if count > records.len() { ", …" } else { "" };
            (
                count,
                format!(
                    "{mod_name} · {field} · {count} record{} ({sample}{more})",
                    if count == 1 { "" } else { "s" }
                ),
            )
        })
        .collect();
    // Biggest contribution first; a tie keeps the mod and field names in order,
    // which is what the map already gives.
    lines.sort_by(|a, b| b.0.cmp(&a.0));
    lines.into_iter().take(8).map(|(_, line)| line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ew-modweave-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The payload that travels in the launcher is the real tool, and the folder
    /// `tool()` reads is written once rather than on every start.
    #[test]
    fn installs_the_bundled_tool_once() {
        assert!(
            BUNDLED.starts_with(b"MZ"),
            "the embedded payload is a Windows executable"
        );
        let dir = temp("tool");
        let message = install_in(&dir, BUNDLED)
            .unwrap()
            .expect("the first start writes the tool");
        assert!(
            message.starts_with("trinity-modweave installed"),
            "{message}"
        );
        assert_eq!(std::fs::read(dir.join(exe_name())).unwrap(), BUNDLED);
        assert!(install_in(&dir, BUNDLED).unwrap().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A build the user dropped in is replaced, and neither a temporary nor the
    /// previous copy is left behind for the panel to run.
    #[test]
    fn replaces_an_older_copy_in_place() {
        let dir = temp("tool-old");
        std::fs::write(dir.join(exe_name()), b"an older build").unwrap();
        let message = install_in(&dir, BUNDLED)
            .unwrap()
            .expect("a different copy is replaced");
        assert!(message.starts_with("trinity-modweave updated"), "{message}");
        assert_eq!(std::fs::read(dir.join(exe_name())).unwrap(), BUNDLED);
        assert!(!dir.join(format!("{}.old", exe_name())).exists());
        assert!(!dir.join(format!("{}.tmp", exe_name())).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A tiny GameData table: header, two fields, and a row long enough to hold
    /// them, so the spec can be checked without the game's data.
    fn table() -> Vec<u8> {
        let mut b = vec![0u8; 32 + 2 * 32];
        let strings = b.len();
        let push = |b: &mut Vec<u8>, text: &str| -> u64 {
            let at = b.len() as u64;
            b.extend_from_slice(text.as_bytes());
            b.push(0);
            at - 32
        };
        let (name_a, type_a) = (push(&mut b, "耐久"), push(&mut b, "u8"));
        let (name_b, type_b) = (push(&mut b, "値段"), push(&mut b, "u32"));
        let put = |b: &mut Vec<u8>, at: usize, v: u64, width: usize| {
            b[at..at + width].copy_from_slice(&v.to_le_bytes()[..width]);
        };
        put(&mut b, 32, name_a, 8);
        put(&mut b, 40, type_a, 8);
        put(&mut b, 32 + 24, 1, 4);
        put(&mut b, 32 + 28, 79, 4);
        put(&mut b, 64, name_b, 8);
        put(&mut b, 72, type_b, 8);
        put(&mut b, 64 + 24, 4, 4);
        put(&mut b, 64 + 28, 80, 4);
        // One row of 88 bytes: the widest field ends at 84, rounded up to 88.
        b.resize(strings + 88, 0);
        b
    }

    #[test]
    fn a_gamedata_table_gives_the_engine_its_layout() {
        let spec = table_spec(&table()).expect("the fixture is a table");
        assert_eq!(spec.table_offset, 96);
        assert_eq!(spec.stride, 88);
        assert_eq!(
            spec.fields,
            vec![("耐久".to_string(), 79, 1), ("値段".to_string(), 80, 4)]
        );
    }

    #[test]
    fn bytes_that_are_not_a_table_are_left_to_the_byte_adapter() {
        assert!(table_spec(b"not a table at all, just text").is_none());
        assert!(table_spec(&[0u8; 64]).is_none());
    }

    /// The tool's report is provenance JSON in both outcomes.
    #[test]
    fn a_composed_report_lists_the_writes_by_mod() {
        let report = r#"{
  "modweave": 1,
  "output_hash": "abc123",
  "applied": [{"record":"6","field":"耐久","offset":3135,"width":1,"before":"02","after":"63","mod":"Weapon Durability"}],
  "conflicts": []
}"#;
        let (applied, conflicts) = read_report(report).expect("a report");
        assert_eq!(conflicts.len(), 0);
        assert_eq!(applied.len(), 1);
        assert_eq!(applied[0].mod_name, "Weapon Durability");
        assert_eq!(applied[0].field, "耐久");
        assert_eq!(applied[0].offset, 3135);
        assert_eq!(applied[0].before, "02");
        assert_eq!(applied[0].after, "63");
    }

    #[test]
    fn a_refused_report_keeps_the_engine_sentence_and_the_mods() {
        let report = r#"{
  "applied": [],
  "conflicts": [{"kind":"different-base","record":"","field":"","resolved":false,
                 "mods":["Firebird's Weave"],"detail":"the record counts differ (1356 vs 2911): the mod was built on another revision"}]
}"#;
        let (applied, conflicts) = read_report(report).expect("a report");
        assert!(applied.is_empty());
        assert_eq!(conflicts[0].kind, "different-base");
        assert_eq!(conflicts[0].mods, vec!["Firebird's Weave".to_string()]);
        assert!(conflicts[0].detail.contains("1356 vs 2911"));
    }

    /// Hundreds of writes become one line per mod and field, with a bounded
    /// sample of the records they touch.
    #[test]
    fn contributing_changes_are_grouped_by_mod_and_field() {
        let writes: Vec<Applied> = (0..600)
            .map(|i| Applied {
                record: i.to_string(),
                field: if i < 562 { "耐久" } else { "値段" }.into(),
                offset: 0,
                width: 1,
                before: String::new(),
                after: String::new(),
                mod_name: if i < 562 {
                    "Weapon Durability"
                } else {
                    "Firebird's Weave"
                }
                .into(),
            })
            .collect();
        let lines = summary(&writes);
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].starts_with("Weapon Durability · 耐久 · 562 records (0, 1, 2, 3, …)"),
            "{}",
            lines[0]
        );
        assert!(
            lines[1].starts_with("Firebird's Weave · 値段 · 38 records"),
            "{}",
            lines[1]
        );
        assert!(summary(&[]).is_empty());
    }
}
