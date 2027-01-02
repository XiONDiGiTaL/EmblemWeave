//! Whether this machine's Vulkan driver takes a host pointer, read from the engine's own
//! "NVN back end up" line.
//!
//! The engine answers it with one import of a heap page, because the extension alone says
//! nothing: AMD's Linux driver offers `VK_EXT_external_memory_host` and still refuses the
//! game's heap. A refused pointer copies every memory pool, and the game runs at a few
//! frames a second, so the answer belongs on the Graphics page and in a run report, not
//! only in `weavecore.log`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The part of the engine's line that comes before the answer.
const MARKER: &str = ", timeline semaphore, host-memory import ";
/// The engine's line that names the device and the answer.
const LINE: &str = "NVN back end up on ";
/// How much of the end of `weavecore.log` the launcher reads: the line is written at start-up.
const TAIL_BYTES: u64 = 512 * 1024;

/// The answer one run gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// The driver took the heap page, so the pools stay zero-copy.
    Available,
    /// The driver refused the pointer, with the Vulkan result it returned.
    Refused { code: String },
    /// The device offers no `VK_EXT_external_memory_host`.
    NoExtension,
}

/// The device the engine chose and what it does with a host pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostImport {
    /// The Vulkan device, as the engine named it.
    pub device: String,
    pub state: State,
}

impl HostImport {
    /// The run report's one word for the answer.
    pub fn key(&self) -> &'static str {
        match self.state {
            State::Available => "available",
            State::Refused { .. } => "refused",
            State::NoExtension => "extension-missing",
        }
    }

    /// The run report's sentence: what the answer means for the run.
    pub fn note(&self) -> String {
        match &self.state {
            State::Available => format!(
                "{} takes the game's memory directly, so memory pools stay zero-copy",
                self.device
            ),
            State::Refused { code } => format!(
                "{} refused a host pointer{}, so every memory pool is copied and the game runs slowly; turn on Private game heap and start again",
                self.device,
                if code.is_empty() {
                    String::new()
                } else {
                    format!(" ({code})")
                }
            ),
            State::NoExtension => format!(
                "{} offers no VK_EXT_external_memory_host, so every memory pool is copied",
                self.device
            ),
        }
    }
}

/// The answer in `text`, from the last "NVN back end up" line it holds.
pub fn status(text: &str) -> Option<HostImport> {
    let line = text
        .lines()
        .filter(|line| line.contains(LINE))
        .next_back()?;
    let rest = &line[line.find(LINE)? + LINE.len()..];
    // "<device> (36 submission slots, timeline semaphore, host-memory import <answer>)": the
    // device name has parentheses of its own ("(RADV NAVI31)"), so the slot count is the
    // marker to cut at, not the first bracket.
    let head = &rest[..rest.find(MARKER)?];
    let device = head
        .rsplit_once(" (")
        .map(|(device, _)| device)
        .unwrap_or(head)
        .trim()
        .to_string();
    let answer = rest[rest.find(MARKER)? + MARKER.len()..]
        .trim_end_matches(')')
        .trim();
    let state = if answer == "available" {
        State::Available
    } else if answer == "NOT available" {
        // An engine older than the named reasons said this only for a missing extension.
        State::NoExtension
    } else if answer.contains("driver refused") {
        State::Refused {
            code: refused_code(text).unwrap_or_default(),
        }
    } else if answer.contains("is missing") {
        State::NoExtension
    } else {
        return None;
    };
    Some(HostImport { device, state })
}

/// The Vulkan result the probe line names, when the driver refused the pointer.
fn refused_code(text: &str) -> Option<String> {
    const AT: &str = "refused a host pointer (";
    let at = text.rfind(AT)? + AT.len();
    let rest = &text[at..];
    Some(rest[..rest.find(')')?].trim().to_string())
}

/// The game log of the last run, or `None` when no game has started here yet.
pub fn log_path() -> Option<PathBuf> {
    crate::engine::run_dir().map(|dir| dir.join("weavecore.log"))
}

/// The answer the last run gave, read once per write to `weavecore.log`: the Graphics page asks
/// for it every frame it is open.
pub fn last_run() -> Option<HostImport> {
    let path = log_path()?;
    let meta = std::fs::metadata(&path).ok()?;
    let stamp = (meta.len(), meta.modified().ok());
    {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((seen, answer)) = cache.as_ref() {
            if *seen == stamp {
                return answer.clone();
            }
        }
    }
    let answer = read_tail(&path, TAIL_BYTES).and_then(|text| status(&text));
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *cache = Some((stamp, answer.clone()));
    answer
}

/// The last `max` bytes of `path`, as text. The game log can be large, and the line this
/// module reads is written at the start of the run, which the end of the file still holds.
fn read_tail(path: &Path, max: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(max))).ok()?;
    let mut bytes = Vec::new();
    file.take(max).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The file's length and write time, so a new run is read and an unchanged log is not.
type Stamp = (u64, Option<std::time::SystemTime>);

static CACHE: Mutex<Option<(Stamp, Option<HostImport>)>> = Mutex::new(None);

#[cfg(test)]
mod tests {
    use super::*;

    /// The line this machine's RADV run wrote: a driver that took the heap page.
    const AVAILABLE: &str = "[  0.672889 I t52811 -] nvn.gpu: NVN back end up on AMD Radeon RX 7900 XT (RADV NAVI31) \
                             (36 submission slots, timeline semaphore, host-memory import available)\n";

    #[test]
    fn a_driver_that_takes_the_page_is_available() {
        let h = status(AVAILABLE).expect("the line parses");
        assert_eq!(h.device, "AMD Radeon RX 7900 XT (RADV NAVI31)");
        assert_eq!(h.state, State::Available);
        assert_eq!(h.key(), "available");
    }

    /// The device name carries a bracket of its own, so cutting at the first one would lose
    /// the driver name the player needs.
    #[test]
    fn the_device_name_keeps_its_own_brackets() {
        let h = status(AVAILABLE).unwrap();
        assert!(h.device.contains("(RADV NAVI31)"), "{}", h.device);
        assert!(!h.device.contains("submission slots"), "{}", h.device);
    }

    #[test]
    fn a_refusal_names_the_result_the_driver_returned() {
        let text = "[ 12.0 W t7 nvn-render] nvn.pool: host import probe: this driver refused a host pointer \
                    (-1000072003), so every pool is copied instead, which is slow.\n\
                    [ 12.0 I t7 -] nvn.gpu: NVN back end up on AMD Radeon RX 7900 XT (RADV NAVI31) \
                    (36 submission slots, timeline semaphore, host-memory import NOT available (the driver \
                    refused a host pointer, so pools are copied))\n";
        let h = status(text).expect("the line parses");
        assert_eq!(
            h.state,
            State::Refused {
                code: "-1000072003".into()
            }
        );
        assert_eq!(h.key(), "refused");
        assert!(h.note().contains("Private game heap"), "{}", h.note());
    }

    #[test]
    fn a_device_without_the_extension_is_named_as_such() {
        let text = "[ 1.0 I t7 -] nvn.gpu: NVN back end up on llvmpipe (LLVM 18.1.8, 256 bits) \
                    (36 submission slots, timeline semaphore, host-memory import NOT available \
                    (VK_EXT_external_memory_host is missing))\n";
        let h = status(text).unwrap();
        assert_eq!(h.device, "llvmpipe (LLVM 18.1.8, 256 bits)");
        assert_eq!(h.state, State::NoExtension);
        assert_eq!(h.key(), "extension-missing");
    }

    /// An engine that predates the named reasons said only "NOT available", and it said it
    /// for a missing extension.
    #[test]
    fn an_older_engines_plain_not_available_is_a_missing_extension() {
        let text = "[ 1.0 I t7 -] nvn.gpu: NVN back end up on llvmpipe (LLVM 18.1.8, 256 bits) \
                    (36 submission slots, timeline semaphore, host-memory import NOT available)\n";
        let h = status(text).unwrap();
        assert_eq!(h.state, State::NoExtension);
    }

    #[test]
    fn a_log_without_the_line_answers_nothing() {
        assert!(status("").is_none());
        assert!(status("[ 1.0 I t7 -] nvn.gpu: something else entirely\n").is_none());
        // A line whose answer this build does not know is no answer, not a guess.
        assert!(status(
            "[ 1.0 I t7 -] nvn.gpu: NVN back end up on X (36 submission slots, timeline semaphore, \
             host-memory import maybe)\n"
        )
        .is_none());
    }

    /// A later run's answer wins: the page must follow the run the player just made.
    #[test]
    fn the_newest_line_is_the_answer() {
        let text = format!(
            "{AVAILABLE}[ 9.0 I t7 -] nvn.gpu: NVN back end up on llvmpipe (LLVM 18.1.8, 256 bits) \
             (36 submission slots, timeline semaphore, host-memory import NOT available \
             (VK_EXT_external_memory_host is missing))\n"
        );
        let h = status(&text).unwrap();
        assert_eq!(h.state, State::NoExtension);
    }
}
