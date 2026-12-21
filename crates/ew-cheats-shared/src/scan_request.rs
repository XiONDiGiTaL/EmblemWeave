//! `cheats/units-scan.txt`: one-shot request asking the engine to walk the unit list.

use std::io;
use std::path::Path;

use crate::file;

pub const NAME: &str = "units-scan.txt";

/// Writes the request atomically under the sidecar lock shared with the engine.
pub fn request(path: &Path) -> io::Result<()> {
    file::write(path, "scan\n")
}
