//! Launcher side of the runtime Save State Manager.
//!
//! The runtime owns capture/restore; the launcher only reads the five-slot storage, validates state files, shows metadata and
//! screenshots, and manages slots offline (rename, delete, open folder, copy info, refresh). Loading is never attempted here:
//! a state can only be restored by a compatible running game session, and this runtime build refuses restore, so the Load
//! action is disabled and explains why.
//!
//! Layout shared with `engine/weavecore/runtime/src/save_state/save_state.cpp`:
//!   SaveStates/slotN/state.ewstate, screenshot.png, thumbnail.jpg, metadata.json
//! under `%APPDATA%\EmblemWeave` on Windows and `$XDG_CONFIG_HOME/EmblemWeave` (else `~/.config/EmblemWeave`) on Linux.

use crate::theme::{self, Palette};
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui::{self, Color32, Sense, Stroke, Vec2};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SLOT_COUNT: usize = 5;
pub const SCHEMA_VERSION: u32 = 1;
const MAGIC: &[u8; 8] = b"EWSTATE1";
const MAX_HEADER_SECTIONS: u32 = 64;
const MAX_TAG_LEN: u8 = 32;
const MAX_CONTAINER_BYTES: u64 = 16 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Empty,
    Compatible,
    MissingMetadata,
    MissingScreenshot,
    Corrupted,
    Incompatible,
    Incomplete,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Empty => "Empty",
            Status::Compatible => "Valid container",
            Status::MissingMetadata => "Missing metadata",
            Status::MissingScreenshot => "Missing screenshot",
            Status::Corrupted => "Corrupted",
            Status::Incompatible => "Incompatible",
            Status::Incomplete => "Incomplete",
        }
    }

    pub fn tone(self) -> Tone {
        match self {
            Status::Compatible => Tone::Ok,
            Status::Empty => Tone::Neutral,
            Status::MissingMetadata | Status::MissingScreenshot | Status::Incomplete => Tone::Warn,
            Status::Corrupted | Status::Incompatible => Tone::Bad,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SlotInfo {
    pub slot: usize,
    pub status: Status,
    pub name: String,
    pub saved_at: String,
    pub last_loaded: String,
    pub playtime_seconds: f64,
    pub scene: String,
    pub game_build: String,
    pub runtime_version: String,
    pub mod_fingerprint: String,
    pub captured_frame: u64,
    pub state_bytes: u64,
    pub screenshot_bytes: u64,
    pub screenshot_w: u32,
    pub screenshot_h: u32,
    pub checksum: String,
    pub detail: String,
    pub state_path: PathBuf,
    pub screenshot_path: PathBuf,
    pub thumbnail_path: PathBuf,
    pub metadata_path: PathBuf,
}

fn slot_dir(storage: &Path, slot: usize) -> PathBuf {
    storage.join(format!("slot{slot}"))
}

fn png_dims(path: &Path) -> Option<(u32, u32)> {
    let mut f = File::open(path).ok()?;
    let mut b = [0u8; 24];
    f.read_exact(&mut b).ok()?;
    if &b[..8] != b"\x89PNG\r\n\x1a\n" || &b[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
    let h = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
    if w == 0 || h == 0 || w > 65536 || h > 65536 {
        return None;
    }
    Some((w, h))
}

/// Checks the versioned container header, section table, exact length and FNV-1a 64 payload checksum. This catches corruption
/// and schema mismatches; it is not proof of semantic compatibility, which is why the runtime still validates before restore.
fn verify_state_file(path: &Path) -> Result<(), Status> {
    let mut f = File::open(path).map_err(|_| Status::Corrupted)?;
    let len = f.metadata().map_err(|_| Status::Corrupted)?.len();
    if len < 24 {
        return Err(Status::Corrupted);
    }
    let mut first = [0u8; 16];
    f.read_exact(&mut first).map_err(|_| Status::Corrupted)?;
    if &first[..8] != MAGIC {
        return Err(Status::Corrupted);
    }
    let schema = u32::from_le_bytes([first[8], first[9], first[10], first[11]]);
    if schema != SCHEMA_VERSION {
        return Err(Status::Incompatible);
    }
    let count = u32::from_le_bytes([first[12], first[13], first[14], first[15]]);
    if count > MAX_HEADER_SECTIONS {
        return Err(Status::Corrupted);
    }
    let mut pos: u64 = 16;
    let mut total: u64 = 0;
    for _ in 0..count {
        if pos + 1 > len {
            return Err(Status::Corrupted);
        }
        let mut tl = [0u8; 1];
        f.read_exact(&mut tl).map_err(|_| Status::Corrupted)?;
        pos += 1;
        let tag_len = tl[0];
        if tag_len == 0 || tag_len > MAX_TAG_LEN || pos + tag_len as u64 + 8 > len {
            return Err(Status::Corrupted);
        }
        let mut tag = vec![0u8; tag_len as usize];
        f.read_exact(&mut tag).map_err(|_| Status::Corrupted)?;
        let mut lb = [0u8; 8];
        f.read_exact(&mut lb).map_err(|_| Status::Corrupted)?;
        pos += tag_len as u64 + 8;
        let section_len = u64::from_le_bytes(lb);
        if section_len > MAX_CONTAINER_BYTES || total > MAX_CONTAINER_BYTES - section_len {
            return Err(Status::Corrupted);
        }
        total += section_len;
    }
    if pos + 8 > len {
        return Err(Status::Corrupted);
    }
    let mut cb = [0u8; 8];
    f.read_exact(&mut cb).map_err(|_| Status::Corrupted)?;
    pos += 8;
    let want = u64::from_le_bytes(cb);
    let expected = pos.checked_add(total).ok_or(Status::Corrupted)?;
    if len < expected {
        return Err(Status::Corrupted);
    }
    if len != expected {
        return Err(Status::Corrupted);
    }
    f.seek(SeekFrom::Start(pos))
        .map_err(|_| Status::Corrupted)?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut left = total;
    let mut buf = [0u8; 64 * 1024];
    while left > 0 {
        let take = left.min(buf.len() as u64) as usize;
        f.read_exact(&mut buf[..take])
            .map_err(|_| Status::Corrupted)?;
        for &b in &buf[..take] {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        left -= take as u64;
    }
    if hash != want {
        return Err(Status::Corrupted);
    }
    Ok(())
}

fn json_str(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn json_u64(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// Scans one slot folder. Missing screenshots and metadata, corrupt containers, unsupported schemas and incomplete captures
/// are reported as distinct states; an incomplete or corrupt slot is never reported as compatible.
pub fn scan_slot(storage: &Path, slot: usize) -> SlotInfo {
    let dir = slot_dir(storage, slot);
    let state_path = dir.join("state.ewstate");
    let screenshot_path = dir.join("screenshot.png");
    let thumbnail_file = dir.join("thumbnail.jpg");
    let metadata_path = dir.join("metadata.json");
    let mut info = SlotInfo {
        slot,
        status: Status::Empty,
        name: format!("Slot {slot}"),
        saved_at: String::new(),
        last_loaded: String::new(),
        playtime_seconds: 0.0,
        scene: String::new(),
        game_build: String::new(),
        runtime_version: String::new(),
        mod_fingerprint: String::new(),
        captured_frame: 0,
        state_bytes: 0,
        screenshot_bytes: 0,
        screenshot_w: 0,
        screenshot_h: 0,
        checksum: String::new(),
        detail: String::new(),
        state_path: state_path.clone(),
        screenshot_path: screenshot_path.clone(),
        thumbnail_path: if thumbnail_file.is_file() {
            thumbnail_file
        } else {
            PathBuf::new()
        },
        metadata_path: metadata_path.clone(),
    };
    if !dir.is_dir() {
        return info;
    }
    let has_state = state_path.is_file();
    let has_meta = metadata_path.is_file();
    let has_shot = screenshot_path.is_file();
    let has_thumb = !info.thumbnail_path.as_os_str().is_empty();
    if !has_state && !has_meta && !has_shot && !has_thumb {
        return info;
    }
    info.state_bytes = std::fs::metadata(&state_path).map(|m| m.len()).unwrap_or(0);
    if has_shot {
        info.screenshot_bytes = std::fs::metadata(&screenshot_path)
            .map(|m| m.len())
            .unwrap_or(0);
        if let Some((w, h)) = png_dims(&screenshot_path) {
            info.screenshot_w = w;
            info.screenshot_h = h;
        }
    }
    if !has_meta {
        info.status = Status::MissingMetadata;
        info.detail = "metadata.json is missing".into();
        return info;
    }
    let text = match std::fs::read_to_string(&metadata_path) {
        Ok(t) => t,
        Err(e) => {
            info.status = Status::Corrupted;
            info.detail = format!("metadata.json: {e}");
            return info;
        }
    };
    let v: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            info.status = Status::Corrupted;
            info.detail = format!("metadata.json: {e}");
            return info;
        }
    };
    let schema = json_u64(&v, "schema");
    info.name = json_str(&v, "name");
    if info.name.is_empty() {
        info.name = format!("Slot {slot}");
    }
    info.saved_at = json_str(&v, "saved_at");
    info.last_loaded = json_str(&v, "last_loaded");
    info.playtime_seconds = v
        .get("playtime_seconds")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    info.scene = json_str(&v, "scene");
    info.game_build = json_str(&v, "game_build");
    info.runtime_version = json_str(&v, "runtime_version");
    info.mod_fingerprint = json_str(&v, "mod_fingerprint");
    info.captured_frame = json_u64(&v, "captured_frame");
    info.checksum = json_str(&v, "checksum");
    let capture_complete = v
        .get("capture_complete")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let stored_blocker = json_str(&v, "blocker");
    if schema != SCHEMA_VERSION as u64 {
        info.status = Status::Incompatible;
        info.detail = format!("metadata schema {schema} is not supported");
        return info;
    }
    if !has_state {
        info.status = Status::Incomplete;
        info.detail = "state.ewstate is missing".into();
        return info;
    }
    if let Err(st) = verify_state_file(&state_path) {
        info.status = st;
        info.detail = match st {
            Status::Incompatible => "state schema is not supported".into(),
            _ => "state container is corrupt or truncated".into(),
        };
        return info;
    }
    if !capture_complete {
        info.status = Status::Incomplete;
        info.detail = if stored_blocker.is_empty() {
            "capture was not completed".into()
        } else {
            format!("capture was not completed: {stored_blocker}")
        };
        return info;
    }
    if !has_shot {
        info.status = Status::MissingScreenshot;
        info.detail = "screenshot.png is missing".into();
        return info;
    }
    if info.screenshot_w == 0 || info.screenshot_h == 0 {
        info.status = Status::Corrupted;
        info.detail = "screenshot.png is not a valid PNG".into();
        return info;
    }
    info.status = Status::Compatible;
    info.detail.clear();
    info
}

pub fn scan(storage: &Path) -> Vec<SlotInfo> {
    (1..=SLOT_COUNT)
        .map(|slot| scan_slot(storage, slot))
        .collect()
}

fn sanitize_name(raw: &str, slot: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string();
    if cleaned.is_empty() {
        return format!("Slot {slot}");
    }
    cleaned.chars().take(64).collect()
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = path.with_extension(format!("tmp-{}-{nanos}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("writing {}: {e}", tmp.display()))?;
    if let Err(first) = std::fs::rename(&tmp, path) {
        // Windows refuses to rename over an existing file in older Rust std versions; retry after removing the target.
        let retry = std::fs::remove_file(path).and_then(|_| std::fs::rename(&tmp, path));
        if let Err(e) = retry {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!(
                "replacing {}: {e} (first error: {first})",
                path.display()
            ));
        }
    }
    Ok(())
}

/// Renames a populated or partially populated slot offline by rewriting metadata.json atomically; state and screenshot files
/// are untouched. Returns an error for an empty slot (no metadata).
pub fn rename_slot(storage: &Path, slot: usize, new_name: &str) -> Result<(), String> {
    let meta = slot_dir(storage, slot).join("metadata.json");
    let text = std::fs::read_to_string(&meta)
        .map_err(|e| format!("slot {slot} has no readable metadata: {e}"))?;
    let mut v: Value = serde_json::from_str(&text).map_err(|e| format!("metadata.json: {e}"))?;
    let obj = v
        .as_object_mut()
        .ok_or_else(|| "metadata.json is not an object".to_string())?;
    obj.insert("name".into(), Value::String(sanitize_name(new_name, slot)));
    let mut out = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
    out.push('\n');
    atomic_write(&meta, out.as_bytes())
}

/// Deletes one slot folder (state, screenshot, thumbnail, metadata) after confirmation in the UI. Other slots are untouched.
pub fn delete_slot(storage: &Path, slot: usize) -> Result<(), String> {
    let dir = slot_dir(storage, slot);
    if !dir.is_dir() {
        return Err(format!("slot {slot} is empty"));
    }
    std::fs::remove_dir_all(&dir).map_err(|e| format!("deleting {}: {e}", dir.display()))
}

fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with(';') || l.starts_with('#') {
            continue;
        }
        if l.starts_with('[') && l.ends_with(']') {
            in_section = l[1..l.len() - 1].trim().eq_ignore_ascii_case(section);
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            if k.trim().eq_ignore_ascii_case(key) {
                return Some(v.split(';').next().unwrap_or("").trim().to_string());
            }
        }
    }
    None
}

/// Pure storage resolution shared with tests: NXRT_SAVE_STATE_DIR wins, then `[save_state] storage_dir` from emblemweave.ini, then
/// `<data_root>/SaveStates`.
pub fn resolve_storage_dir(
    env: &dyn Fn(&str) -> Option<String>,
    data_root: Option<PathBuf>,
    configured: Option<String>,
) -> PathBuf {
    if let Some(v) = env("NXRT_SAVE_STATE_DIR").filter(|v| !v.trim().is_empty()) {
        return PathBuf::from(v.trim());
    }
    if let Some(v) = configured.filter(|v| !v.trim().is_empty()) {
        return PathBuf::from(v.trim());
    }
    data_root
        .map(|d| d.join("SaveStates"))
        .unwrap_or_else(|| PathBuf::from("SaveStates"))
}

fn read_ini_storage(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    ini_value(&text, "save_state", "storage_dir")
}

/// The storage folder the runtime uses, resolved the same way as `nxrt::save_state::resolve_storage_dir()`:
/// `NXRT_SAVE_STATE_DIR` > `save_states.ini` `storage_dir` > `emblemweave.ini` `[save_state] storage_dir` > `<data_root>/SaveStates`.
pub fn storage_dir() -> PathBuf {
    let env = |k: &str| std::env::var(k).ok();
    let data_root = crate::platform::data_root();
    let settings_path = env("NXRT_SAVE_STATE_SETTINGS")
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| data_root.as_ref().map(|d| d.join("save_states.ini")));
    let configured = settings_path
        .and_then(|p| read_ini_storage(&p))
        .or_else(|| {
            crate::engine::run_dir().and_then(|d| read_ini_storage(&d.join("emblemweave.ini")))
        });
    resolve_storage_dir(&env, data_root, configured)
}

/// Copyable plain-text summary of a slot for bug reports and support.
pub fn info_text(i: &SlotInfo) -> String {
    format!(
        "Slot {}: {}\nName: {}\nStatus: {}\nSaved: {}\nLast loaded: {}\nPlaytime: {:.1} s\nScene: {}\nState size: {} bytes\n\
         Screenshot: {} bytes ({}x{})\nChecksum: {}\nGame build: {}\nRuntime: {}\nMods: {}\nState file: {}\nStorage: {}\n{}",
        i.slot,
        i.status.label(),
        i.name,
        i.status.label(),
        if i.saved_at.is_empty() { "Never" } else { &i.saved_at },
        if i.last_loaded.is_empty() { "Never" } else { &i.last_loaded },
        i.playtime_seconds,
        if i.scene.is_empty() { "-" } else { &i.scene },
        i.state_bytes,
        i.screenshot_bytes,
        i.screenshot_w,
        i.screenshot_h,
        if i.checksum.is_empty() { "-" } else { &i.checksum },
        if i.game_build.is_empty() { "-" } else { &i.game_build },
        if i.runtime_version.is_empty() { "-" } else { &i.runtime_version },
        if i.mod_fingerprint.is_empty() { "-" } else { &i.mod_fingerprint },
        i.state_path.display(),
        i.state_path.parent().map(|p| p.display().to_string()).unwrap_or_default(),
        i.detail
    )
}

fn human_time(s: &str) -> &str {
    if s.is_empty() {
        "Never"
    } else {
        s
    }
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn human_playtime(seconds: f64) -> String {
    if seconds <= 0.0 {
        return "-".into();
    }
    let t = seconds as u64;
    format!("{}:{:02}:{:02}", t / 3600, (t / 60) % 60, t % 60)
}

// ---- texture cache for slot thumbnails and previews ----

struct CachedTexture {
    stamp: u128,
    texture: egui::TextureHandle,
}

fn texture_cache() -> &'static Mutex<HashMap<String, CachedTexture>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedTexture>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn texture_for(
    ctx: &egui::Context,
    path: &Path,
    max_w: u32,
    max_h: u32,
) -> Option<egui::TextureHandle> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let stamp = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key = format!("{}#{}x{}", path.display(), max_w, max_h);
    if let Some(c) = texture_cache().lock().ok()?.get(&key) {
        if c.stamp == stamp {
            return Some(c.texture.clone());
        }
    }
    let img = image::open(path).ok()?.to_rgba8();
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return None;
    }
    let scale = (max_w as f32 / w as f32)
        .min(max_h as f32 / h as f32)
        .min(1.0);
    let (nw, nh) = (
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
    );
    let resized = if nw != w || nh != h {
        image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let pixels =
        egui::ColorImage::from_rgba_unmultiplied([nw as usize, nh as usize], resized.as_raw());
    let texture = ctx.load_texture(key.clone(), pixels, egui::TextureOptions::LINEAR);
    texture_cache().lock().ok()?.insert(
        key,
        CachedTexture {
            stamp,
            texture: texture.clone(),
        },
    );
    Some(texture)
}

fn draw_image(ui: &mut egui::Ui, p: &Palette, tex: &egui::TextureHandle, size: Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().image(
        tex.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    ui.painter().rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, p.line_strong),
        egui::StrokeKind::Inside,
    );
}

struct UiState {
    storage: String,
    slots: Vec<SlotInfo>,
    scanned: bool,
    selected: usize,
    rename_open: bool,
    rename_buf: String,
    confirm_delete: bool,
    status: Option<(String, bool)>,
}

fn ui_state() -> &'static Mutex<UiState> {
    static UI: OnceLock<Mutex<UiState>> = OnceLock::new();
    UI.get_or_init(|| {
        Mutex::new(UiState {
            storage: String::new(),
            slots: Vec::new(),
            scanned: false,
            selected: 0,
            rename_open: false,
            rename_buf: String::new(),
            confirm_delete: false,
            status: None,
        })
    })
}

/// Drops the cached scan so the next draw re-reads slots from disk (called when the Save states tab opens).
pub fn invalidate() {
    if let Ok(mut g) = ui_state().lock() {
        g.scanned = false;
    }
}

fn ensure_scan(st: &mut UiState) {
    let storage = storage_dir();
    let storage_text = storage.display().to_string();
    if st.scanned && st.storage == storage_text {
        return;
    }
    st.storage = storage_text;
    st.slots = scan(&storage);
    if st.selected >= st.slots.len() {
        st.selected = 0;
    }
    st.scanned = true;
    st.rename_open = false;
    st.confirm_delete = false;
}

fn draw_slot_thumb(ui: &mut egui::Ui, p: &Palette, info: &SlotInfo, w: f32, h: f32) {
    let path = if !info.thumbnail_path.as_os_str().is_empty() {
        info.thumbnail_path.as_path()
    } else {
        info.screenshot_path.as_path()
    };
    if info.status != Status::Empty {
        if let Some(tex) = texture_for(ui.ctx(), path, 320, 180) {
            draw_image(ui, p, &tex, Vec2::new(w, h));
            return;
        }
    }
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    let fill = if p.is_light() { p.bg_deep } else { p.surface };
    ui.painter().rect_filled(rect, 4.0, fill);
    ui.painter().rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, p.line),
        egui::StrokeKind::Inside,
    );
    let text = if info.status == Status::Empty {
        crate::i18n::tr("No capture")
    } else if info.status == Status::MissingScreenshot {
        crate::i18n::tr("Missing screenshot")
    } else {
        crate::i18n::tr("No preview")
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(11.0),
        p.muted,
    );
}

/// Heading for one slot; an unnamed slot keeps its placeholder name out of the heading instead of reading "Slot 3 - Slot 3".
fn slot_title(info: &SlotInfo, dash: bool) -> String {
    let plain = format!("Slot {}", info.slot);
    let name = info.name.trim();
    if name.is_empty() || name == plain {
        plain
    } else if dash {
        format!("Slot {}  -  {name}", info.slot)
    } else {
        format!("Slot {}  {name}", info.slot)
    }
}

/// The launcher's Save states tab (inside the existing F10 in-game menu window). Displays the five runtime slots from disk at
/// any time the menu is visible, with screenshots, metadata, storage path, offline rename/delete, and an explicitly disabled
/// Load action that explains a compatible running session is required.
pub fn tab(app: &mut App, ui: &mut egui::Ui, p: &Palette) {
    let mut guard = match ui_state().lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    let st = &mut *guard;
    ensure_scan(st);
    let slots = st.slots.clone();
    let storage = storage_dir();
    let _ = &app; // notifications use app.notify below without holding a long borrow of the tab state

    widgets::section(ui, p, "Save states", |ui| {
        widgets::status_line(
            ui,
            p,
            Tone::Warn,
            "Capture and restore are not available in this runtime build",
            "The recompiled game runs on native host threads with continuation state on host call stacks; the runtime cannot \
             freeze and resume execution yet, so it refuses to save or load instead of writing a memory dump that pretends to be \
             a save state. Slots already on disk can still be inspected and managed here.",
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(crate::i18n::text("Storage:").color(p.muted));
            ui.add(
                egui::Label::new(
                    egui::RichText::new(storage.display().to_string())
                        .font(theme::mono(11.5))
                        .color(p.body),
                )
                .truncate(),
            );
            if widgets::button(ui, p, "Open storage folder", true).clicked() {
                let dir = storage_dir();
                let result =
                    std::fs::create_dir_all(&dir).and_then(|_| crate::platform::open_folder(&dir));
                match result {
                    Ok(()) => st.status = Some((format!("Opened {}", dir.display()), false)),
                    Err(e) => {
                        st.status = Some((format!("Could not open storage folder: {e}"), true))
                    }
                }
            }
            if widgets::button(ui, p, "Copy path", true).clicked() {
                ui.ctx().copy_text(storage_dir().display().to_string());
                st.status = Some(("Storage path copied".into(), false));
            }
            if widgets::button(ui, p, "Refresh", true).clicked() {
                st.scanned = false;
                ensure_scan(st);
                st.status = Some(("Slot information refreshed".into(), false));
            }
        });
        ui.label(
            crate::i18n::text("Load State runs only inside a compatible running game session (F6 by default opens the in-game Save State Manager; configurable in save_states.ini). The launcher never loads a state by itself.")
                .size(11.5)
                .color(p.muted),
        );
        if let Some((msg, err)) = &st.status {
            ui.label(crate::i18n::text(msg.as_str()).size(11.5).color(if *err {
                p.bad
            } else {
                p.ok
            }));
        }
    });

    let mut select: Option<usize> = None;
    widgets::section(ui, p, "Five slots", |ui| {
        for (i, info) in slots.iter().enumerate() {
            let selected = st.selected == i;
            let frame = egui::Frame::new()
                .fill(if selected {
                    crate::theme::alpha(p.accent, 26)
                } else {
                    p.surface
                })
                .stroke(Stroke::new(
                    1.0_f32,
                    if selected { p.accent } else { p.line },
                ))
                .corner_radius(theme::CARD)
                .inner_margin(egui::Margin::same(9));
            frame.show(ui, |ui| {
                // Keep empty slots the same full width as populated ones instead of shrinking to their short text.
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    draw_slot_thumb(ui, p, info, 112.0, 63.0);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        let title = slot_title(info, true);
                        if ui
                            .selectable_label(
                                selected,
                                crate::i18n::text(title)
                                    .font(theme::semibold(13.0))
                                    .color(p.ink),
                            )
                            .clicked()
                        {
                            select = Some(i);
                        }
                        ui.horizontal(|ui| {
                            let pill_text = crate::i18n::tr(info.status.label());
                            widgets::pill(ui, p, &pill_text, info.status.tone());
                            ui.label(
                                crate::i18n::text(if info.status == Status::Empty {
                                    "No capture yet"
                                } else {
                                    human_time(&info.saved_at)
                                })
                                .size(11.5)
                                .color(p.muted),
                            );
                        });
                        if info.status != Status::Empty {
                            let mut line = String::new();
                            if info.playtime_seconds > 0.0 {
                                line.push_str(&format!(
                                    "Playtime {}  ",
                                    human_playtime(info.playtime_seconds)
                                ));
                            }
                            line.push_str(&format!("State {}  ", human_size(info.state_bytes)));
                            if !info.scene.is_empty() {
                                line.push_str(&format!(
                                    "Scene {}",
                                    info.scene.lines().next().unwrap_or("")
                                ));
                            }
                            ui.label(crate::i18n::text(line).size(11.0).color(p.muted));
                        }
                    });
                });
            });
            ui.add_space(6.0);
        }
        if let Some(i) = select {
            if st.selected != i {
                st.selected = i;
                st.rename_open = false;
                st.confirm_delete = false;
            }
        }
    });

    let sel = st.selected.min(slots.len().saturating_sub(1));
    let Some(info) = slots.get(sel).cloned() else {
        return;
    };
    let mut refresh_scan = false;
    let mut reload_after_action = false;
    widgets::section(ui, p, "Selected slot", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                crate::i18n::text(slot_title(&info, true))
                    .font(theme::semibold(13.5))
                    .color(p.ink),
            );
            widgets::pill(
                ui,
                p,
                &crate::i18n::tr(info.status.label()),
                info.status.tone(),
            );
        });
        if info.status == Status::Empty {
            widgets::empty_note(
                ui,
                p,
                "Empty slot",
                "Nothing has been captured in this slot. Save State and Load State stay unavailable until the runtime can freeze and resume the game.",
            );
        } else {
            if info.screenshot_w > 0 && info.screenshot_h > 0 {
                let avail = ui.available_width().min(480.0);
                let h = (avail * info.screenshot_h as f32 / info.screenshot_w as f32)
                    .clamp(90.0, 240.0);
                let w = (h * info.screenshot_w as f32 / info.screenshot_h as f32).min(avail);
                if let Some(tex) = texture_for(ui.ctx(), &info.screenshot_path, 1280, 720) {
                    draw_image(ui, p, &tex, Vec2::new(w, h));
                } else {
                    widgets::error_note(ui, p, "The stored screenshot could not be read; the slot is not hidden behind a fake preview.");
                }
                ui.label(
                    crate::i18n::text(format!(
                        "Screenshot {} x {}  -  {}  -  {}",
                        info.screenshot_w,
                        info.screenshot_h,
                        human_size(info.screenshot_bytes),
                        info.screenshot_path.display()
                    ))
                    .size(11.0)
                    .color(p.muted),
                );
            } else if info.status == Status::MissingScreenshot {
                widgets::error_note(ui, p, "Screenshot is missing for this slot.");
            }
            egui::Grid::new("save-state-meta")
                .num_columns(2)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    let mut row = |k: &str, v: String| {
                        ui.label(crate::i18n::text(k).size(11.5).color(p.muted));
                        ui.add(
                            egui::Label::new(crate::i18n::text(v).size(11.5).color(p.body)).wrap(),
                        );
                        ui.end_row();
                    };
                    row("Saved", human_time(&info.saved_at).to_string());
                    row("Last loaded", human_time(&info.last_loaded).to_string());
                    row("Playtime", human_playtime(info.playtime_seconds));
                    row(
                        "Chapter / scene",
                        if info.scene.is_empty() {
                            "-".into()
                        } else {
                            info.scene.clone()
                        },
                    );
                    row("State size", human_size(info.state_bytes));
                    row(
                        "Checksum",
                        if info.checksum.is_empty() {
                            "-".into()
                        } else {
                            info.checksum.clone()
                        },
                    );
                    row(
                        "Game build",
                        if info.game_build.is_empty() {
                            "-".into()
                        } else {
                            info.game_build.clone()
                        },
                    );
                    row(
                        "Runtime",
                        if info.runtime_version.is_empty() {
                            "-".into()
                        } else {
                            info.runtime_version.clone()
                        },
                    );
                    row(
                        "Mods",
                        if info.mod_fingerprint.is_empty() {
                            "-".into()
                        } else {
                            info.mod_fingerprint.clone()
                        },
                    );
                    row("State file", info.state_path.display().to_string());
                    if !info.detail.is_empty() {
                        row("Detail", info.detail.clone());
                    }
                });
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let load = ui
                .add_enabled(false, egui::Button::new(crate::i18n::text("Load State")))
                .on_disabled_hover_text(crate::i18n::tr(
                    "Loading requires a compatible running game session with restore support. This runtime build cannot restore execution state yet; the launcher never loads a state by itself.",
                ));
            let _ = load;
            if widgets::button(ui, p, "Rename", info.status != Status::Empty).clicked() {
                st.rename_open = true;
                st.confirm_delete = false;
                st.rename_buf = info.name.clone();
            }
            if widgets::button(ui, p, "Delete", info.status != Status::Empty).clicked() {
                st.confirm_delete = true;
                st.rename_open = false;
            }
            if widgets::button(ui, p, "Copy info", info.status != Status::Empty).clicked() {
                ui.ctx().copy_text(info_text(&info));
                st.status = Some((format!("Slot {} information copied", info.slot), false));
            }
            if info.status != Status::Empty && widgets::button(ui, p, "Open slot folder", true).clicked() {
                let dir = info.state_path.parent().map(Path::to_path_buf);
                match dir.map(|d| crate::platform::open_folder(&d)) {
                    Some(Ok(())) => st.status = Some((format!("Opened slot {} folder", info.slot), false)),
                    Some(Err(e)) => st.status = Some((format!("Could not open slot folder: {e}"), true)),
                    None => {}
                }
            }
        });
        if st.rename_open && info.status != Status::Empty {
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::i18n::text("New name:").color(p.muted));
                ui.add(
                    egui::TextEdit::singleline(&mut st.rename_buf)
                        .desired_width(220.0)
                        .char_limit(64),
                );
                if widgets::button(ui, p, "Apply", true).clicked() {
                    let storage = storage_dir();
                    match rename_slot(&storage, info.slot, &st.rename_buf) {
                        Ok(()) => {
                            st.status = Some((format!("Slot {} renamed", info.slot), false));
                            refresh_scan = true;
                        }
                        Err(e) => {
                            st.status =
                                Some((format!("Could not rename slot {}: {e}", info.slot), true))
                        }
                    }
                    st.rename_open = false;
                }
                if widgets::button(ui, p, "Cancel", true).clicked() {
                    st.rename_open = false;
                }
            });
        }
        if st.confirm_delete && info.status != Status::Empty {
            ui.label(
                crate::i18n::text(format!(
                    "Delete slot {} ({})? This removes its state and screenshot files.",
                    info.slot, info.name
                ))
                .color(p.bad),
            );
            ui.horizontal(|ui| {
                if widgets::button(ui, p, "Delete now", true).clicked() {
                    let storage = storage_dir();
                    match delete_slot(&storage, info.slot) {
                        Ok(()) => st.status = Some((format!("Slot {} deleted", info.slot), false)),
                        Err(e) => {
                            st.status =
                                Some((format!("Could not delete slot {}: {e}", info.slot), true))
                        }
                    }
                    st.confirm_delete = false;
                    reload_after_action = true;
                }
                if widgets::button(ui, p, "Cancel##delete", true).clicked() {
                    st.confirm_delete = false;
                }
            });
        }
    });
    if refresh_scan {
        st.scanned = false;
        ensure_scan(st);
    }
    if reload_after_action {
        st.scanned = false;
        ensure_scan(st);
    }
    let _ = app;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "ew_launcher_save_state_{name}_{}_{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn container(schema: u32, sections: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&schema.to_le_bytes());
        out.extend_from_slice(&(sections.len() as u32).to_le_bytes());
        let mut payload = Vec::new();
        for (tag, bytes) in sections {
            out.push(tag.len() as u8);
            out.extend_from_slice(tag.as_bytes());
            out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            payload.extend_from_slice(bytes);
        }
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in &payload {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        out.extend_from_slice(&hash.to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        b.extend_from_slice(&13u32.to_be_bytes());
        b.extend_from_slice(b"IHDR");
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&[8, 6, 0, 0, 0]);
        b
    }

    fn build_slot(root: &Path, slot: usize, name: &str, capture_complete: bool) {
        let dir = root.join(format!("slot{slot}"));
        std::fs::create_dir_all(&dir).unwrap();
        let state = container(
            SCHEMA_VERSION,
            &[("header", &[1, 2, 3]), ("guest.memory", &vec![0xA5; 4096])],
        );
        std::fs::write(dir.join("state.ewstate"), &state).unwrap();
        std::fs::write(dir.join("screenshot.png"), png_header(32, 18)).unwrap();
        let meta = serde_json::json!({
            "schema": SCHEMA_VERSION,
            "slot": slot,
            "name": name,
            "capture_complete": capture_complete,
            "saved_at": "2026-12-27T12:00:00",
            "last_loaded": "",
            "playtime_seconds": 65.5,
            "scene": "Chapter 1",
            "game_build": "weavecore-test",
            "runtime_version": "0.1.48",
            "mod_fingerprint": "none",
            "captured_frame": 77,
            "screenshot_width": 32,
            "screenshot_height": 18,
            "checksum": "fnv1a64:test",
            "blocker": ""
        });
        std::fs::write(
            dir.join("metadata.json"),
            serde_json::to_string_pretty(&meta).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn scans_five_slots_and_classifies_statuses() {
        let root = temp_dir("status");
        let slots = scan(&root);
        assert_eq!(slots.len(), SLOT_COUNT);
        assert!(slots.iter().all(|s| s.status == Status::Empty));
        build_slot(&root, 1, "Opening", true);
        build_slot(&root, 5, "Late game", true);
        let slots = scan(&root);
        assert_eq!(slots[0].status, Status::Compatible);
        assert_eq!(slots[0].name, "Opening");
        assert_eq!(
            slots[0].state_bytes,
            container(
                SCHEMA_VERSION,
                &[("header", &[1, 2, 3]), ("guest.memory", &vec![0xA5; 4096])]
            )
            .len() as u64
        );
        assert_eq!((slots[0].screenshot_w, slots[0].screenshot_h), (32, 18));
        assert_eq!(slots[4].status, Status::Compatible);
        assert_eq!(slots[4].name, "Late game");
        assert_eq!(slots[1].status, Status::Empty);

        // Incomplete capture is not shown as compatible.
        build_slot(&root, 2, "Partial", false);
        assert_eq!(scan_slot(&root, 2).status, Status::Incomplete);
        // Missing screenshot.
        let dir = root.join("slot3");
        build_slot(&root, 3, "No shot", true);
        std::fs::remove_file(dir.join("screenshot.png")).unwrap();
        assert_eq!(scan_slot(&root, 3).status, Status::MissingScreenshot);
        // Missing metadata.
        build_slot(&root, 4, "No meta", true);
        std::fs::remove_file(root.join("slot4").join("metadata.json")).unwrap();
        assert_eq!(scan_slot(&root, 4).status, Status::MissingMetadata);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn verifies_checksum_schema_truncation_magic_and_trailing_bytes() {
        let root = temp_dir("verify");
        let dir = root.join("slot1");
        std::fs::create_dir_all(&dir).unwrap();
        let good = container(SCHEMA_VERSION, &[("guest.memory", &[9, 8, 7, 6, 5, 4])]);
        let path = dir.join("state.ewstate");
        std::fs::write(&path, &good).unwrap();
        assert_eq!(verify_state_file(&path), Ok(()));

        let mut flipped = good.clone();
        *flipped.last_mut().unwrap() ^= 0xFF;
        std::fs::write(&path, &flipped).unwrap();
        assert_eq!(verify_state_file(&path), Err(Status::Corrupted));

        std::fs::write(&path, &good[..good.len() - 1]).unwrap();
        assert_eq!(verify_state_file(&path), Err(Status::Corrupted));

        let mut trailing = good.clone();
        trailing.push(0);
        std::fs::write(&path, &trailing).unwrap();
        assert_eq!(verify_state_file(&path), Err(Status::Corrupted));

        let mut magic = good.clone();
        magic[0] = b'X';
        std::fs::write(&path, &magic).unwrap();
        assert_eq!(verify_state_file(&path), Err(Status::Corrupted));

        let old = container(SCHEMA_VERSION + 1, &[("guest.memory", &[1, 2, 3])]);
        std::fs::write(&path, &old).unwrap();
        assert_eq!(verify_state_file(&path), Err(Status::Incompatible));

        std::fs::write(&path, b"tiny").unwrap();
        assert_eq!(verify_state_file(&path), Err(Status::Corrupted));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn slot_status_catches_corrupt_metadata_and_unsupported_schema() {
        let root = temp_dir("meta");
        build_slot(&root, 1, "Good", true);
        std::fs::write(root.join("slot1").join("metadata.json"), "{bad json").unwrap();
        assert_eq!(scan_slot(&root, 1).status, Status::Corrupted);
        build_slot(&root, 1, "Good", true);
        let mut v: Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("slot1").join("metadata.json")).unwrap(),
        )
        .unwrap();
        v["schema"] = Value::from(99);
        std::fs::write(
            root.join("slot1").join("metadata.json"),
            serde_json::to_string(&v).unwrap(),
        )
        .unwrap();
        let s = scan_slot(&root, 1);
        assert_eq!(s.status, Status::Incompatible);
        assert!(s.detail.contains("99"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn offline_rename_and_delete_leave_other_slots_alone() {
        let root = temp_dir("manage");
        build_slot(&root, 1, "First", true);
        build_slot(&root, 2, "Second", true);
        rename_slot(&root, 2, "  Renamed \"slot\"  ").unwrap();
        let slots = scan(&root);
        assert_eq!(slots[1].name, "Renamed \"slot\"");
        assert_eq!(slots[1].status, Status::Compatible);
        assert_eq!(slots[0].name, "First");
        rename_slot(&root, 2, "   ").unwrap();
        assert_eq!(scan_slot(&root, 2).name, "Slot 2");
        let long = "y".repeat(200);
        rename_slot(&root, 2, &long).unwrap();
        assert_eq!(scan_slot(&root, 2).name.chars().count(), 64);
        assert!(rename_slot(&root, 4, "Empty").is_err());
        delete_slot(&root, 2).unwrap();
        assert_eq!(scan_slot(&root, 2).status, Status::Empty);
        assert_eq!(scan_slot(&root, 1).status, Status::Compatible);
        assert!(delete_slot(&root, 2).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn storage_resolution_matches_runtime_order() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        let root = PathBuf::from("/data/EmblemWeave");
        let got = resolve_storage_dir(
            &env(&[("NXRT_SAVE_STATE_DIR", "/env/states")]),
            Some(root.clone()),
            Some("/ini/states".into()),
        );
        assert_eq!(got, PathBuf::from("/env/states"));
        let got = resolve_storage_dir(&env(&[]), Some(root.clone()), Some("/ini/states".into()));
        assert_eq!(got, PathBuf::from("/ini/states"));
        let got = resolve_storage_dir(&env(&[]), Some(root), None);
        assert_eq!(got, PathBuf::from("/data/EmblemWeave/SaveStates"));
        let text = "[save_state]\nstorage_dir = D:/EW/States ; comment\n";
        assert_eq!(
            ini_value(text, "save_state", "storage_dir").as_deref(),
            Some("D:/EW/States")
        );
        assert!(resolve_storage_dir(&env(&[]), None, None).ends_with("SaveStates"));
        // The settings file wins over emblemweave.ini, matching the runtime's env > save_states.ini > emblemweave.ini > default order.
        let root = temp_dir("ini_order");
        let ini = root.join("save_states.ini");
        std::fs::write(&ini, "[save_state]\nstorage_dir = /from/settings\n").unwrap();
        let configured = read_ini_storage(&ini).or(Some("/from/emblemweave".into()));
        assert_eq!(configured.as_deref(), Some("/from/settings"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn info_text_lists_status_metadata_and_paths() {
        let root = temp_dir("info");
        build_slot(&root, 1, "Opening", true);
        let info = scan_slot(&root, 1);
        let text = info_text(&info);
        assert!(text.contains("Slot 1: Valid container"));
        assert!(text.contains("Opening"));
        assert!(text.contains("Chapter 1"));
        assert!(text.contains("state.ewstate"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
