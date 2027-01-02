//! Downloading and installing official vendor upscaler files.
//!
//! Vendor DLLs are not bundled with EmblemWeave: the launcher fetches the
//! official Windows x64 files from their public distribution URLs at the
//! player's request, verifies pinned SHA-256 digests, and installs them into
//! the run folder's `upscalers` directory. Existing files are replaced only
//! after every file of the update is staged and verified; a failed install
//! restores the previous files.

use sha2::{Digest, Sha256};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vendor {
    Fsr,
    Dlss,
    DlssFg,
    Xess,
}

#[derive(Clone, Copy, Debug)]
pub struct PinnedFile {
    pub name: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct DirectFile {
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug)]
pub enum SourceSpec {
    Direct(&'static [DirectFile]),
    Zip {
        url: &'static str,
        sha256: &'static str,
        bytes: u64,
        archive_name: &'static str,
    },
}

/// One published release of a vendor package: the official files it installs,
/// where they come from, and when the vendor published them. The first release
/// of each vendor is the recommended one; later entries stay selectable for
/// rollback.
#[derive(Clone, Copy, Debug)]
pub struct Release {
    /// Short release identifier used on the command line, e.g. `2.14.1`.
    pub id: &'static str,
    /// Name shown in the version list and in status lines.
    pub name: &'static str,
    /// One line about what this release installs or why an older one is kept.
    pub detail: &'static str,
    /// Date of the vendor package (ISO 8601).
    pub date: &'static str,
    pub files: &'static [PinnedFile],
    pub source: SourceSpec,
    /// True when this vendor's releases replace each other in one folder:
    /// installing this release deletes the other release's verified files.
    pub exclusive: bool,
}

const FSR_DIRECT: [DirectFile; 3] = [
    DirectFile {
        name: "amd_fidelityfx_upscaler_vk.dll",
        url: "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v2.4.0/Kits/FidelityFX/signedbin/amd_fidelityfx_upscaler_vk.dll",
        sha256: "4a7e895af6e0b615d40a84d59eb8c2b1054ad91cdd0c739567940270d51bdab7",
        bytes: 36_135_696,
    },
    DirectFile {
        name: "amd_fidelityfx_loader_vk.dll",
        url: "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v2.4.0/Kits/FidelityFX/signedbin/amd_fidelityfx_loader_vk.dll",
        sha256: "38a56a01fb3565c0757d9f5c1e4e69de4b65e5f2e5769b323b200dc1f142bab9",
        bytes: 39_184,
    },
    DirectFile {
        name: "amd_fidelityfx_vk.dll",
        url: "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v1.1.4/PrebuiltSignedDLL/amd_fidelityfx_vk.dll",
        sha256: "a1624cc4238fef046f30c4d80ce3f47be63fc5f5373f49e3ee9edb9960f54c78",
        bytes: 9_332_432,
    },
];

const XESS_DIRECT: [DirectFile; 1] = [DirectFile {
    name: "libxess.dll",
    url: "https://raw.githubusercontent.com/intel/xess/v3.0.2/bin/libxess.dll",
    sha256: "251659dd84a3e84de67c886a4186e01f3eca49b00641906fe38bb6b807e5d5b7",
    bytes: 77_795_704,
}];

const FSR_FILES: [PinnedFile; 3] = [
    PinnedFile {
        name: "amd_fidelityfx_upscaler_vk.dll",
        sha256: "4a7e895af6e0b615d40a84d59eb8c2b1054ad91cdd0c739567940270d51bdab7",
        bytes: 36_135_696,
    },
    PinnedFile {
        name: "amd_fidelityfx_loader_vk.dll",
        sha256: "38a56a01fb3565c0757d9f5c1e4e69de4b65e5f2e5769b323b200dc1f142bab9",
        bytes: 39_184,
    },
    PinnedFile {
        name: "amd_fidelityfx_vk.dll",
        sha256: "a1624cc4238fef046f30c4d80ce3f47be63fc5f5373f49e3ee9edb9960f54c78",
        bytes: 9_332_432,
    },
];

const DLSS_FILES: [PinnedFile; 4] = [
    PinnedFile {
        name: "sl.interposer.dll",
        sha256: "b1d7395aebd7b9722841d64dcf7433680020b6a8e421f851c16d5ba0c2182edf",
        bytes: 652_928,
    },
    PinnedFile {
        name: "sl.common.dll",
        sha256: "38eea3b4209afc455636ea372b5933d65fcc13becec6c84d101dcfc4d8648f75",
        bytes: 843_904,
    },
    PinnedFile {
        name: "sl.dlss.dll",
        sha256: "18871eea87c90345da97d8109faa81ea7d5840e8d99b51b55b0e46cfa177f84e",
        bytes: 422_016,
    },
    PinnedFile {
        name: "nvngx_dlss.dll",
        sha256: "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e",
        bytes: 58_956_912,
    },
];

const DLSS_FG_FILES: [PinnedFile; 9] = [
    PinnedFile {
        name: "sl.interposer.dll",
        sha256: "b1d7395aebd7b9722841d64dcf7433680020b6a8e421f851c16d5ba0c2182edf",
        bytes: 652_928,
    },
    PinnedFile {
        name: "sl.common.dll",
        sha256: "38eea3b4209afc455636ea372b5933d65fcc13becec6c84d101dcfc4d8648f75",
        bytes: 843_904,
    },
    PinnedFile {
        name: "sl.dlss.dll",
        sha256: "18871eea87c90345da97d8109faa81ea7d5840e8d99b51b55b0e46cfa177f84e",
        bytes: 422_016,
    },
    PinnedFile {
        name: "nvngx_dlss.dll",
        sha256: "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e",
        bytes: 58_956_912,
    },
    PinnedFile {
        name: "sl.dlss_g.dll",
        sha256: "3ed9538df724993bea8a050195a6a78b9c8c8a566d5b05ade477aab3c390e90f",
        bytes: 637_056,
    },
    PinnedFile {
        name: "sl.reflex.dll",
        sha256: "443577e869352436ff7ec8f4d9c90418d3e95368436ce219261e0f4f07a38122",
        bytes: 388_736,
    },
    PinnedFile {
        name: "sl.pcl.dll",
        sha256: "5698c38e722318681f215c9fe68e45b9bedd51378acc699d8eee26e961e57770",
        bytes: 360_064,
    },
    PinnedFile {
        name: "nvngx_dlssg.dll",
        sha256: "8d59d49b36410dd6b62fef2503a5871d347415bd85d943fa0848563a95dd50c7",
        bytes: 7_506_544,
    },
    PinnedFile {
        name: "NvLowLatencyVk.dll",
        sha256: "2a77dc3e1c724b7eea5755be0ae7423752e79a2459fae72181a9f00e3507e5d6",
        bytes: 57_840,
    },
];

const XESS_FILES: [PinnedFile; 1] = [PinnedFile {
    name: "libxess.dll",
    sha256: "251659dd84a3e84de67c886a4186e01f3eca49b00641906fe38bb6b807e5d5b7",
    bytes: 77_795_704,
}];

const FSR_SOURCE: SourceSpec = SourceSpec::Direct(&FSR_DIRECT);
const XESS_SOURCE: SourceSpec = SourceSpec::Direct(&XESS_DIRECT);
const STREAMLINE_SOURCE: SourceSpec = SourceSpec::Zip {
    url: "https://github.com/NVIDIA-RTX/Streamline/releases/download/v2.14.16/streamline-sdk-v2.14.16.zip",
    sha256: "32041e51db0cab709a271b72a352281b690c2abbd669a827809401a5dd23956b",
    bytes: 276_016_170,
    archive_name: "streamline-sdk-v2.14.16.zip",
};

/// FSR 3.1.6 only: the v1.1.4 library the runtime also uses for frame generation.
const FSR_FILES_316: [PinnedFile; 1] = [PinnedFile {
    name: "amd_fidelityfx_vk.dll",
    sha256: "a1624cc4238fef046f30c4d80ce3f47be63fc5f5373f49e3ee9edb9960f54c78",
    bytes: 9_332_432,
}];

const FSR_DIRECT_316: [DirectFile; 1] = [DirectFile {
    name: "amd_fidelityfx_vk.dll",
    url: "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v1.1.4/PrebuiltSignedDLL/amd_fidelityfx_vk.dll",
    sha256: "a1624cc4238fef046f30c4d80ce3f47be63fc5f5373f49e3ee9edb9960f54c78",
    bytes: 9_332_432,
}];

/// Streamline 2.14.1: the previous release of the same nine DLLs.
const STREAMLINE_2141_FILES: [PinnedFile; 9] = [
    PinnedFile {
        name: "sl.interposer.dll",
        sha256: "8c87c9499461da561edd529aa9bf7831d67d7b94ebb1c1a5ed54ef4934e1ea4c",
        bytes: 652_928,
    },
    PinnedFile {
        name: "sl.common.dll",
        sha256: "82924a8954dd671e09351c5de0eb87ad0eb25b944cc9f9ab955ca1d9950de15d",
        bytes: 843_392,
    },
    PinnedFile {
        name: "sl.dlss.dll",
        sha256: "73bf52c0cfaa5900a8f3f4a91306e4625e7cca696dfb305aae44c9f97b582e1f",
        bytes: 422_016,
    },
    PinnedFile {
        name: "nvngx_dlss.dll",
        sha256: "3975567b8943c53acce397f2b72380092f84f162d00b0d2c7d08a1025c563983",
        bytes: 58_956_912,
    },
    PinnedFile {
        name: "sl.dlss_g.dll",
        sha256: "f4a6b2b14dcc0b1485989e430d3b4e3a44ac1800b92ba1ad74f476e64fb2b09c",
        bytes: 636_032,
    },
    PinnedFile {
        name: "sl.reflex.dll",
        sha256: "0ce9725e3e03ea9e7f81d008b57f33ee365973d2e349131c8b1c3e3378fe2db0",
        bytes: 388_736,
    },
    PinnedFile {
        name: "sl.pcl.dll",
        sha256: "f13d51cfa05f4cd514df2026049e2db8adf359221713170ad386fd499915b582",
        bytes: 360_064,
    },
    PinnedFile {
        name: "nvngx_dlssg.dll",
        sha256: "ff6e90eb78b827927dff5b4ecc6b1c870c2e9bca29ed9f48c7d348cc9e170b82",
        bytes: 7_460_976,
    },
    PinnedFile {
        name: "NvLowLatencyVk.dll",
        sha256: "2a77dc3e1c724b7eea5755be0ae7423752e79a2459fae72181a9f00e3507e5d6",
        bytes: 57_840,
    },
];

const STREAMLINE_2141_SOURCE: SourceSpec = SourceSpec::Zip {
    url: "https://github.com/NVIDIA-RTX/Streamline/releases/download/v2.14.1/streamline-sdk-v2.14.1.zip",
    sha256: "92c4d954631a1710da86ca3fa8d5034f2b9503838c95fc4ae977ae149319781b",
    bytes: 275_994_000,
    archive_name: "streamline-sdk-v2.14.1.zip",
};

const FSR_RELEASES: [Release; 2] = [
    Release {
        id: "2.4.0",
        name: "FSR 4.1.2 package",
        detail: "FSR Upscaling 4.1.2 on supported Radeon GPUs with automatic FSR 3.1.6 fallback, plus the FSR 3.1.6 frame-generation library.",
        date: "2026-10-28",
        files: &FSR_FILES,
        source: FSR_SOURCE,
        exclusive: true,
    },
    Release {
        id: "3.1.6",
        name: "FSR 3.1.6 only",
        detail: "One DLL (SDK 1.1.4) for FSR 3.1.6 upscaling and frame generation. Removes the 4.1.2 upscaler files, so the runtime uses FSR 3.1.6 on every GPU.",
        date: "2025-05-08",
        files: &FSR_FILES_316,
        source: SourceSpec::Direct(&FSR_DIRECT_316),
        exclusive: true,
    },
];

/// Streamline 2.14.1 Super Resolution subset (first four of the nine DLLs).
const DLSS_2141_FILES: [PinnedFile; 4] = [
    PinnedFile {
        name: "sl.interposer.dll",
        sha256: "8c87c9499461da561edd529aa9bf7831d67d7b94ebb1c1a5ed54ef4934e1ea4c",
        bytes: 652_928,
    },
    PinnedFile {
        name: "sl.common.dll",
        sha256: "82924a8954dd671e09351c5de0eb87ad0eb25b944cc9f9ab955ca1d9950de15d",
        bytes: 843_392,
    },
    PinnedFile {
        name: "sl.dlss.dll",
        sha256: "73bf52c0cfaa5900a8f3f4a91306e4625e7cca696dfb305aae44c9f97b582e1f",
        bytes: 422_016,
    },
    PinnedFile {
        name: "nvngx_dlss.dll",
        sha256: "3975567b8943c53acce397f2b72380092f84f162d00b0d2c7d08a1025c563983",
        bytes: 58_956_912,
    },
];

const DLSS_RELEASES: [Release; 2] = [
    Release {
        id: "2.14.16",
        name: "Streamline 2.14.16",
        detail: "Latest Streamline release: the four DLSS Super Resolution files.",
        date: "2026-10-16",
        files: &DLSS_FILES,
        source: STREAMLINE_SOURCE,
        exclusive: false,
    },
    Release {
        id: "2.14.1",
        name: "Streamline 2.14.1",
        detail: "Previous Streamline release, kept for rollback or comparison.",
        date: "2026-09-08",
        files: &DLSS_2141_FILES,
        source: STREAMLINE_2141_SOURCE,
        exclusive: false,
    },
];

const DLSS_FG_RELEASES: [Release; 2] = [
    Release {
        id: "2.14.16",
        name: "Streamline 2.14.16 (with Frame Generation)",
        detail: "Latest Streamline release: all nine DLLs for DLSS Super Resolution and DLSS Frame Generation.",
        date: "2026-10-16",
        files: &DLSS_FG_FILES,
        source: STREAMLINE_SOURCE,
        exclusive: false,
    },
    Release {
        id: "2.14.1",
        name: "Streamline 2.14.1 (with Frame Generation)",
        detail: "Previous Streamline release with all nine DLLs, kept for rollback or comparison.",
        date: "2026-09-08",
        files: &STREAMLINE_2141_FILES,
        source: STREAMLINE_2141_SOURCE,
        exclusive: false,
    },
];

const XESS_RELEASES: [Release; 1] = [Release {
    id: "3.0.2",
    name: "XeSS SDK 3.0.2",
    detail: "Current libxess.dll from Intel's XeSS SDK 3.0.2 release. Intel's 2.1.1 to 3.0.2 SDK archives carry the same libxess.dll.",
    date: "2026-07-24",
    files: &XESS_FILES,
    source: XESS_SOURCE,
    exclusive: false,
}];

/// The vendor name accepted by `--install-upscalers`.
pub fn vendor_from_cli(text: &str) -> Option<Vendor> {
    match text.trim().to_ascii_lowercase().as_str() {
        "fsr" => Some(Vendor::Fsr),
        "dlss" => Some(Vendor::Dlss),
        "dlss-fg" => Some(Vendor::DlssFg),
        "xess" => Some(Vendor::Xess),
        _ => None,
    }
}

impl Vendor {
    pub fn label(self) -> &'static str {
        match self {
            Vendor::Fsr => "FSR",
            Vendor::Dlss => "DLSS",
            Vendor::DlssFg => "DLSS Frame Generation",
            Vendor::Xess => "XeSS",
        }
    }

    pub fn dir(self) -> &'static str {
        match self {
            Vendor::Fsr => "fsr",
            Vendor::Dlss | Vendor::DlssFg => "streamline",
            Vendor::Xess => "xess",
        }
    }

    /// Every pinned release of this vendor, newest first. Index 0 is the
    /// recommended package; the others are kept for rollback.
    pub fn releases(self) -> &'static [Release] {
        match self {
            Vendor::Fsr => &FSR_RELEASES,
            Vendor::Dlss => &DLSS_RELEASES,
            Vendor::DlssFg => &DLSS_FG_RELEASES,
            Vendor::Xess => &XESS_RELEASES,
        }
    }

    /// The recommended release's files.
    pub fn files(self) -> &'static [PinnedFile] {
        self.releases()[0].files
    }

    /// The recommended release's download source.
    pub fn source(self) -> &'static SourceSpec {
        &self.releases()[0].source
    }

    /// The release index with this identifier, for the command line.
    pub fn release_index(self, id: &str) -> Option<usize> {
        let id = id.trim();
        self.releases()
            .iter()
            .position(|r| r.id.eq_ignore_ascii_case(id))
    }

    /// DLSS and DLSS Frame Generation share one Streamline folder.
    pub fn sibling(self) -> Option<Vendor> {
        match self {
            Vendor::Dlss => Some(Vendor::DlssFg),
            Vendor::DlssFg => Some(Vendor::Dlss),
            Vendor::Fsr | Vendor::Xess => None,
        }
    }
}

/// State of one pinned file in the launcher's install folder. A file with the
/// expected name but different contents is reported as mismatched so the UI
/// can offer a repair instead of treating the vendor folder as complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    Verified,
    Mismatch,
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileCheck {
    pub name: &'static str,
    pub state: FileState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VendorStatus {
    pub dir: Option<PathBuf>,
    pub files: Vec<FileCheck>,
    /// Index into `vendor.releases()` when the folder holds one complete
    /// verified release. `None` when the files are missing, partial or mixed.
    pub release: Option<usize>,
}

impl VendorStatus {
    pub fn ready(&self) -> bool {
        !self.files.is_empty() && self.files.iter().all(|f| f.state == FileState::Verified)
    }

    pub fn verified(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.state == FileState::Verified)
            .count()
    }

    pub fn any_present(&self) -> bool {
        self.files.iter().any(|f| f.state != FileState::Missing)
    }

    pub fn pending(&self) -> Vec<&'static str> {
        self.files
            .iter()
            .filter(|f| f.state != FileState::Verified)
            .map(|f| f.name)
            .collect()
    }

    pub fn missing(&self) -> Vec<&'static str> {
        self.files
            .iter()
            .filter(|f| f.state == FileState::Missing)
            .map(|f| f.name)
            .collect()
    }

    pub fn mismatched(&self) -> Vec<&'static str> {
        self.files
            .iter()
            .filter(|f| f.state == FileState::Mismatch)
            .map(|f| f.name)
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct Statuses {
    pub fsr: VendorStatus,
    pub dlss: VendorStatus,
    pub dlss_fg: VendorStatus,
    pub xess: VendorStatus,
}

impl Statuses {
    pub fn vendor(&self, vendor: Vendor) -> &VendorStatus {
        match vendor {
            Vendor::Fsr => &self.fsr,
            Vendor::Dlss => &self.dlss,
            Vendor::DlssFg => &self.dlss_fg,
            Vendor::Xess => &self.xess,
        }
    }
}

fn file_state(path: &Path, pinned: &PinnedFile) -> FileState {
    if !path.is_file() {
        FileState::Missing
    } else if matches(path, pinned.sha256) {
        FileState::Verified
    } else {
        FileState::Mismatch
    }
}

/// True when the folder holds one complete, verified release of `vendor`.
/// An exclusive release (FSR) also needs the other releases' own files to be
/// absent, because the runtime loads whichever FSR DLLs it finds first.
fn release_ready(dir: &Path, vendor: Vendor, idx: usize) -> bool {
    let releases = vendor.releases();
    let Some(rel) = releases.get(idx) else {
        return false;
    };
    if !rel
        .files
        .iter()
        .all(|f| file_state(&dir.join(f.name), f) == FileState::Verified)
    {
        return false;
    }
    if rel.exclusive {
        for other in releases {
            for f in other.files {
                let shared = rel
                    .files
                    .iter()
                    .any(|rf| rf.name == f.name && rf.sha256 == f.sha256);
                if !shared && dir.join(f.name).exists() {
                    return false;
                }
            }
        }
    }
    true
}

/// Pin-checked status for one vendor inside `dir`. The first release (newest
/// first) whose files are all verified is reported with its index and file
/// checks; otherwise the recommended release's checks describe what is missing
/// or mismatched.
pub fn vendor_status_in(dir: &Path, vendor: Vendor) -> VendorStatus {
    for (idx, rel) in vendor.releases().iter().enumerate() {
        if release_ready(dir, vendor, idx) {
            let files = rel
                .files
                .iter()
                .map(|pinned| FileCheck {
                    name: pinned.name,
                    state: file_state(&dir.join(pinned.name), pinned),
                })
                .collect();
            return VendorStatus {
                dir: Some(dir.to_path_buf()),
                files,
                release: Some(idx),
            };
        }
    }
    let files = vendor
        .files()
        .iter()
        .map(|pinned| FileCheck {
            name: pinned.name,
            state: file_state(&dir.join(pinned.name), pinned),
        })
        .collect();
    VendorStatus {
        dir: Some(dir.to_path_buf()),
        files,
        release: None,
    }
}

fn statuses_in(root: &Path) -> Statuses {
    Statuses {
        fsr: vendor_status_in(&root.join(Vendor::Fsr.dir()), Vendor::Fsr),
        dlss: vendor_status_in(&root.join(Vendor::Dlss.dir()), Vendor::Dlss),
        dlss_fg: vendor_status_in(&root.join(Vendor::DlssFg.dir()), Vendor::DlssFg),
        xess: vendor_status_in(&root.join(Vendor::Xess.dir()), Vendor::Xess),
    }
}

fn unavailable_status(vendor: Vendor) -> VendorStatus {
    VendorStatus {
        dir: None,
        files: vendor
            .files()
            .iter()
            .map(|pinned| FileCheck {
                name: pinned.name,
                state: FileState::Missing,
            })
            .collect(),
        release: None,
    }
}

fn unavailable_statuses() -> Statuses {
    Statuses {
        fsr: unavailable_status(Vendor::Fsr),
        dlss: unavailable_status(Vendor::Dlss),
        dlss_fg: unavailable_status(Vendor::DlssFg),
        xess: unavailable_status(Vendor::Xess),
    }
}

static STATUS_CACHE: Mutex<Option<(Instant, PathBuf, Statuses)>> = Mutex::new(None);
const STATUS_TTL: Duration = Duration::from_secs(30);

/// Cached pin-checked status of the launcher's install folders. Hashing the
/// vendor DLLs on every UI frame would be wasteful, so the result is shared
/// for 30 seconds and cleared by `forget_statuses` after an install or adopt.
pub fn statuses() -> Statuses {
    let Some(root) = crate::engine::upscalers_dir() else {
        return unavailable_statuses();
    };
    let mut cache = STATUS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, cached_root, cached)) = cache.as_ref() {
        if *cached_root == root && at.elapsed() < STATUS_TTL {
            return cached.clone();
        }
    }
    let fresh = statuses_in(&root);
    *cache = Some((Instant::now(), root, fresh.clone()));
    fresh
}

pub fn forget_statuses() {
    let mut cache = STATUS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *cache = None;
}

#[derive(Debug)]
pub struct Prepared {
    pub vendor: Vendor,
    /// Release index into `vendor.releases()`.
    pub release: usize,
    pub dir: PathBuf,
    pub already: bool,
    /// Target file name and the verified file in the download cache.
    pub files: Vec<(String, PathBuf)>,
}

#[derive(Debug)]
pub struct Outcome {
    pub dir: PathBuf,
    pub installed: usize,
    /// Verified files of another release that were removed (FSR package switch).
    pub pruned: usize,
}

fn curl_program() -> std::path::PathBuf {
    if cfg!(windows) {
        crate::process::system_tool("curl.exe")
    } else {
        std::path::PathBuf::from("curl")
    }
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    // Heap buffer: the Graphics page calls statuses() deep in the UI stack,
    // where a 1 MiB local array would overflow the Windows main-thread stack.
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let n = file
            .read(&mut buffer)
            .map_err(|e| format!("reading {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn matches(path: &Path, sha256: &str) -> bool {
    path.is_file() && sha256_file(path).is_ok_and(|got| got.eq_ignore_ascii_case(sha256))
}

fn cache_dir() -> Result<PathBuf, String> {
    let config = crate::config::Config::dir().ok_or("the settings folder is unavailable")?;
    let dir = config.join("downloads").join("upscalers");
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    Ok(dir)
}

fn curl_download(
    url: &str,
    dest: &Path,
    sha256: &str,
    bytes: u64,
    label: &str,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &dyn Fn() -> bool,
) -> Result<(), String> {
    let _ = std::fs::remove_file(dest);
    let part = dest.with_extension(format!(
        "{}.part",
        dest.extension().and_then(|e| e.to_str()).unwrap_or("bin")
    ));
    let _ = std::fs::remove_file(&part);
    let mut child = crate::process::hidden(&mut Command::new(curl_program()))
        .args([
            "-sSfL",
            "--proto-redir",
            "=https",
            "--retry",
            "2",
            "--max-time",
            "1800",
            "-A",
            concat!("EmblemWeave/", env!("CARGO_PKG_VERSION")),
            "-o",
        ])
        .arg(&part)
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("running curl: {e}"))?;
    let mut seen = 0u64;
    loop {
        if cancel() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&part);
            return Err("the download was canceled".into());
        }
        let now = std::fs::metadata(&part)
            .map(|m| m.len())
            .unwrap_or(0)
            .min(bytes);
        if now != seen {
            seen = now;
            progress(now, bytes);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let mut err = String::new();
                    if let Some(mut e) = child.stderr.take() {
                        let _ = e.read_to_string(&mut err);
                    }
                    let _ = std::fs::remove_file(&part);
                    return Err(format!("downloading {label} failed: {}", err.trim()));
                }
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(format!("waiting for curl: {e}"));
            }
        }
    }
    if !matches(&part, sha256) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{label} did not match its pinned SHA-256"));
    }
    if let Ok(meta) = std::fs::metadata(&part) {
        if meta.len() != bytes {
            let _ = std::fs::remove_file(&part);
            return Err(format!("{label} had an unexpected size"));
        }
    }
    let _ = std::fs::remove_file(dest);
    std::fs::rename(&part, dest).map_err(|e| format!("keeping {}: {e}", dest.display()))
}

fn zip_member(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    let wanted = name.to_ascii_lowercase();
    let preferred = format!("bin/x64/{wanted}");
    let mut fallback = None;
    for i in 0..archive.len() {
        let Ok(mut entry) = archive.by_index(i) else {
            continue;
        };
        let path = entry.name().ok()?.replace('\\', "/").to_ascii_lowercase();
        let path = path.trim_start_matches("./");
        if path == preferred {
            let mut out = Vec::new();
            entry.read_to_end(&mut out).ok()?;
            return Some(out);
        }
        if path == wanted || path.ends_with(&format!("/{wanted}")) {
            if path.contains("/development/") {
                continue;
            }
            if fallback.is_none() {
                let mut out = Vec::new();
                entry.read_to_end(&mut out).ok()?;
                fallback = Some(out);
            }
        }
    }
    fallback
}

fn ensure_cached_zip(
    cache: &Path,
    url: &str,
    sha256: &str,
    bytes: u64,
    archive_name: &str,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &dyn Fn() -> bool,
) -> Result<PathBuf, String> {
    let path = cache.join(archive_name);
    if !matches(&path, sha256) {
        curl_download(url, &path, sha256, bytes, archive_name, progress, cancel)?;
    }
    Ok(path)
}

/// Files pinned by another release (of `vendor` or of the vendor that shares
/// its folder) that sit in `dir` and match their pin, while the release being
/// installed does not include them. Installing removes them, so the folder
/// never mixes files of two releases. Unverified files are never listed.
fn prunable_files(dir: &Path, vendor: Vendor, release: usize) -> Vec<&'static PinnedFile> {
    let Some(target) = vendor.releases().get(release) else {
        return Vec::new();
    };
    let mut others: Vec<&'static Release> = vendor.releases().iter().collect();
    if let Some(sibling) = vendor.sibling() {
        others.extend(sibling.releases());
    }
    let mut out: Vec<&'static PinnedFile> = Vec::new();
    for other in others {
        for f in other.files {
            if target.files.iter().any(|t| t.name == f.name) {
                continue;
            }
            let path = dir.join(f.name);
            if matches(&path, f.sha256) && !out.iter().any(|o| o.name == f.name) {
                out.push(f);
            }
        }
    }
    out
}

/// File names that only the sibling's package installs (the five DLSS Frame
/// Generation DLLs inside the shared Streamline folder).
fn sibling_only_files(vendor: Vendor) -> Vec<&'static PinnedFile> {
    let Some(sibling) = vendor.sibling() else {
        return Vec::new();
    };
    let own: Vec<&'static str> = vendor
        .releases()
        .iter()
        .flat_map(|r| r.files.iter().map(|f| f.name))
        .collect();
    let mut out: Vec<&'static PinnedFile> = Vec::new();
    for rel in sibling.releases() {
        for f in rel.files {
            if !own.contains(&f.name) && !out.iter().any(|o| o.name == f.name) {
                out.push(f);
            }
        }
    }
    out
}

/// True when the folder holds any file that only the sibling's package
/// installs, so the folder is shared with the sibling.
fn sibling_files_present(dir: &Path, vendor: Vendor) -> bool {
    sibling_only_files(vendor)
        .iter()
        .any(|f| dir.join(f.name).exists())
}

/// Download (or reuse cached) files of one release and verify every digest
/// before any file under the game run folder is touched.
pub fn prepare_release(
    vendor: Vendor,
    release: usize,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &dyn Fn() -> bool,
) -> Result<Prepared, String> {
    let rel = vendor
        .releases()
        .get(release)
        .ok_or_else(|| format!("{} has no release index {release}", vendor.label()))?;
    let dest_root = crate::engine::upscalers_dir().ok_or("the game run folder is unavailable")?;
    let dir = dest_root.join(vendor.dir());
    let pending: Vec<PinnedFile> = rel
        .files
        .iter()
        .copied()
        .filter(|file| !matches(&dir.join(file.name), file.sha256))
        .collect();
    if pending.is_empty() && prunable_files(&dir, vendor, release).is_empty() {
        return Ok(Prepared {
            vendor,
            release,
            dir,
            already: true,
            files: Vec::new(),
        });
    }
    let cache = cache_dir()?;
    let mut files = Vec::new();
    match &rel.source {
        SourceSpec::Direct(list) => {
            let total: u64 = list
                .iter()
                .filter(|f| pending.iter().any(|p| p.name == f.name))
                .map(|f| f.bytes)
                .sum();
            let mut done = 0u64;
            for source in *list {
                if !pending.iter().any(|p| p.name == source.name) {
                    continue;
                }
                let cached = cache.join(source.name);
                if !matches(&cached, source.sha256) {
                    curl_download(
                        source.url,
                        &cached,
                        source.sha256,
                        source.bytes,
                        source.name,
                        &mut |now, _| progress(done + now, total),
                        cancel,
                    )?;
                }
                done += source.bytes;
                progress(done, total);
                files.push((source.name.to_string(), cached));
            }
        }
        SourceSpec::Zip {
            url,
            sha256,
            bytes,
            archive_name,
        } => {
            let member_cache = cache.join(format!("{}-{}", vendor.dir(), rel.id));
            std::fs::create_dir_all(&member_cache)
                .map_err(|e| format!("creating {}: {e}", member_cache.display()))?;
            let mut archive_path: Option<PathBuf> = None;
            for pinned in &pending {
                let cached = member_cache.join(pinned.name);
                if matches(&cached, pinned.sha256) {
                    files.push((pinned.name.to_string(), cached));
                    continue;
                }
                if archive_path.is_none() {
                    let archive = ensure_cached_zip(
                        &cache,
                        url,
                        sha256,
                        *bytes,
                        archive_name,
                        progress,
                        cancel,
                    )?;
                    archive_path = Some(archive);
                }
                let archive = archive_path.as_ref().unwrap();
                let data = std::fs::read(archive)
                    .map_err(|e| format!("reading {}: {e}", archive.display()))?;
                let Some(member) = zip_member(&data, pinned.name) else {
                    return Err(format!("{archive_name} does not contain {}", pinned.name));
                };
                if member.len() as u64 != pinned.bytes {
                    return Err(format!("{} had an unexpected size", pinned.name));
                }
                let mut hasher = Sha256::new();
                hasher.update(&member);
                let got: String = hasher
                    .finalize()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                if !got.eq_ignore_ascii_case(pinned.sha256) {
                    return Err(format!("{} did not match its pinned SHA-256", pinned.name));
                }
                let part = cached.with_extension("part");
                std::fs::write(&part, &member)
                    .map_err(|e| format!("writing {}: {e}", part.display()))?;
                let _ = std::fs::remove_file(&cached);
                std::fs::rename(&part, &cached)
                    .map_err(|e| format!("keeping {}: {e}", cached.display()))?;
                files.push((pinned.name.to_string(), cached));
            }
        }
    }
    Ok(Prepared {
        vendor,
        release,
        dir,
        already: false,
        files,
    })
}

struct StagedFile {
    name: String,
    source: PathBuf,
    sha256: String,
}

fn stage_and_swap(dir: &Path, files: &[StagedFile]) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
    let cleanup_staged = |staged: &[(PathBuf, PathBuf)]| {
        for (tmp, _) in staged {
            let _ = std::fs::remove_file(tmp);
        }
    };
    for file in files {
        let target = dir.join(&file.name);
        let tmp = dir.join(format!("{}.new", file.name));
        let _ = std::fs::remove_file(&tmp);
        std::fs::copy(&file.source, &tmp).map_err(|e| {
            cleanup_staged(&staged);
            format!("staging {}: {e}", file.name)
        })?;
        if !matches(&tmp, &file.sha256) {
            let _ = std::fs::remove_file(&tmp);
            cleanup_staged(&staged);
            return Err(format!("staged {} changed while it was copied", file.name));
        }
        staged.push((tmp, target));
    }

    let mut committed: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    for (tmp, target) in &staged {
        let old = target.with_file_name(format!(
            "{}.old",
            target
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
        ));
        let had_old = target.exists();
        if had_old {
            let _ = std::fs::remove_file(&old);
            if let Err(e) = std::fs::rename(target, &old) {
                rollback(&committed);
                cleanup_staged(&staged);
                return Err(format!("replacing {}: {e}", target.display()));
            }
        }
        if let Err(e) = std::fs::rename(tmp, target) {
            if had_old {
                let _ = std::fs::rename(&old, target);
            }
            rollback(&committed);
            cleanup_staged(&staged);
            return Err(format!("installing {}: {e}", target.display()));
        }
        committed.push((target.clone(), had_old.then_some(old)));
    }
    for (_, backup) in &committed {
        if let Some(old) = backup {
            let _ = std::fs::remove_file(old);
        }
    }
    Ok(staged.len())
}

fn rollback(committed: &[(PathBuf, Option<PathBuf>)]) {
    for (target, backup) in committed.iter().rev() {
        let _ = std::fs::remove_file(target);
        if let Some(old) = backup {
            let _ = std::fs::rename(old, target);
        }
    }
}

/// Stage every file beside its target, verify the staged copies, then swap
/// them in. Any failure restores the previous files and removes staging files.
/// Verified files of other releases that are not part of the target release
/// are removed after the swap, so the folder holds one coherent release.
pub fn install(prepared: &Prepared) -> Result<Outcome, String> {
    if prepared.already {
        return Ok(Outcome {
            dir: prepared.dir.clone(),
            installed: 0,
            pruned: 0,
        });
    }
    let rel = prepared
        .vendor
        .releases()
        .get(prepared.release)
        .ok_or_else(|| {
            format!(
                "{} has no release index {}",
                prepared.vendor.label(),
                prepared.release
            )
        })?;
    let mut files = Vec::new();
    for (name, cached) in &prepared.files {
        let Some(pinned) = rel.files.iter().find(|f| f.name == name) else {
            return Err(format!(
                "{name} is not part of the {} {} file list",
                prepared.vendor.label(),
                rel.name
            ));
        };
        files.push(StagedFile {
            name: name.clone(),
            source: cached.clone(),
            sha256: pinned.sha256.to_string(),
        });
    }
    let installed = stage_and_swap(&prepared.dir, &files)?;
    let mut pruned = 0;
    for old in prunable_files(&prepared.dir, prepared.vendor, prepared.release) {
        if std::fs::remove_file(prepared.dir.join(old.name)).is_ok() {
            pruned += 1;
        }
    }
    Ok(Outcome {
        dir: prepared.dir.clone(),
        installed,
        pruned,
    })
}

/// Result of one launcher-managed vendor install.
#[derive(Debug)]
pub struct Installed {
    pub dir: PathBuf,
    pub installed: usize,
    pub already: bool,
    /// Verified files of another release removed by this install.
    pub pruned: usize,
    /// Name of the release that was installed.
    pub version: &'static str,
}

/// Download (or reuse cached) files, verify and install one release of a
/// vendor, then clear the launcher's cached SDK and pin statuses. Both the job
/// and the CLI call this one sequence so every caller refreshes the same state.
///
/// DLSS and DLSS Frame Generation share the `streamline` folder. Whenever any
/// Frame Generation DLL sits in that folder, a release change from the DLSS or
/// Frame Generation card installs the complete nine-file set at the same
/// release, so the folder never holds two Streamline versions.
pub fn fetch_and_install_release(
    vendor: Vendor,
    release: usize,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &dyn Fn() -> bool,
) -> Result<Installed, String> {
    let requested = vendor
        .releases()
        .get(release)
        .ok_or_else(|| format!("{} has no release index {release}", vendor.label()))?;
    let dest_root = crate::engine::upscalers_dir().ok_or("the game run folder is unavailable")?;
    let dir = dest_root.join(vendor.dir());
    let effective = match vendor.sibling() {
        Some(sibling)
            if vendor == Vendor::Dlss
                && sibling.releases().get(release).is_some()
                && sibling_files_present(&dir, vendor) =>
        {
            sibling
        }
        _ => vendor,
    };
    let prepared = prepare_release(effective, release, progress, cancel)?;
    let result = if prepared.already {
        Installed {
            dir: prepared.dir,
            installed: 0,
            already: true,
            pruned: 0,
            version: requested.name,
        }
    } else {
        let outcome = install(&prepared)?;
        Installed {
            dir: outcome.dir,
            installed: outcome.installed,
            already: false,
            pruned: outcome.pruned,
            version: requested.name,
        }
    };
    forget_statuses();
    crate::engine::forget_sdk();
    Ok(result)
}

/// Download and install the recommended release of `vendor`.
pub fn fetch_and_install(
    vendor: Vendor,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &dyn Fn() -> bool,
) -> Result<Installed, String> {
    fetch_and_install_release(vendor, 0, progress, cancel)
}

/// What `remove_pinned_in` did to one vendor's package folder.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Removed {
    pub removed: usize,
    pub absent: usize,
    /// Files that carry a pinned name but other contents. They belong to the
    /// player and are left in place.
    pub kept: usize,
}

/// Remove the pinned files of one vendor from `dir`, across all of its
/// releases. Only a file whose name is in a package and whose SHA-256 matches
/// that package's pin is deleted.
pub fn remove_pinned_in(dir: &Path, vendor: Vendor) -> Removed {
    let mut out = Removed::default();
    let mut seen: Vec<&'static str> = Vec::new();
    for rel in vendor.releases() {
        for pinned in rel.files {
            if seen.contains(&pinned.name) {
                continue;
            }
            seen.push(pinned.name);
            let path = dir.join(pinned.name);
            if !path.exists() {
                out.absent += 1;
                continue;
            }
            let matches_any = vendor
                .releases()
                .iter()
                .flat_map(|r| r.files.iter())
                .any(|f| f.name == pinned.name && matches(&path, f.sha256));
            if matches_any && std::fs::remove_file(&path).is_ok() {
                out.removed += 1;
            } else {
                out.kept += 1;
            }
        }
    }
    out
}

/// Remove one vendor's pinned files from the launcher's upscaler folder and
/// forget the cached status, so the next page frame sees them gone.
pub fn remove_pinned(vendor: Vendor) -> Result<Removed, String> {
    let root = crate::engine::upscalers_dir()
        .ok_or("the play folder is not set, so the upscaler folder is not known")?;
    let out = remove_pinned_in(&root.join(vendor.dir()), vendor);
    forget_statuses();
    crate::engine::forget_sdk();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_sha256(value: &str) -> bool {
        value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
    }

    #[test]
    fn every_download_uses_https_and_a_pinned_digest() {
        for vendor in [Vendor::Fsr, Vendor::Dlss, Vendor::DlssFg, Vendor::Xess] {
            for rel in vendor.releases() {
                let mut names = std::collections::HashSet::new();
                for file in rel.files {
                    assert!(file.name.ends_with(".dll"), "{}", file.name);
                    assert!(
                        names.insert(file.name),
                        "duplicate file {} in {}",
                        file.name,
                        rel.name
                    );
                    assert!(is_sha256(file.sha256), "{} has no SHA-256 pin", file.name);
                    assert!(file.bytes > 0, "{} has no size pin", file.name);
                }
                match &rel.source {
                    SourceSpec::Direct(list) => {
                        assert!(!list.is_empty());
                        for file in *list {
                            assert!(file.url.starts_with("https://"), "{}", file.url);
                            assert!(is_sha256(file.sha256), "{} has no SHA-256 pin", file.name);
                            assert!(file.bytes > 0, "{} has no size pin", file.name);
                            assert!(
                                rel.files
                                    .iter()
                                    .any(|p| p.name == file.name && p.sha256 == file.sha256),
                                "{} source does not match its target list in {}",
                                file.name,
                                rel.name
                            );
                        }
                    }
                    SourceSpec::Zip {
                        url,
                        sha256,
                        bytes,
                        archive_name,
                    } => {
                        assert!(url.starts_with("https://"), "{url}");
                        assert!(url.ends_with(archive_name), "{url}");
                        assert!(is_sha256(sha256));
                        assert!(*bytes > 0);
                    }
                }
            }
        }
    }

    #[test]
    fn release_tables_are_pinned_and_ordered_newest_first() {
        for vendor in [Vendor::Fsr, Vendor::Dlss, Vendor::DlssFg, Vendor::Xess] {
            let releases = vendor.releases();
            assert!(!releases.is_empty(), "{} has no release", vendor.label());
            assert_eq!(vendor.files().as_ptr(), releases[0].files.as_ptr());
            assert!(std::ptr::eq(vendor.source(), &releases[0].source));
            let mut ids = std::collections::HashSet::new();
            for (idx, rel) in releases.iter().enumerate() {
                assert!(!rel.id.is_empty() && !rel.name.is_empty() && !rel.detail.is_empty());
                assert_eq!(
                    rel.date.len(),
                    10,
                    "{} {} has no ISO date",
                    vendor.label(),
                    rel.id
                );
                assert!(
                    ids.insert(rel.id),
                    "{} duplicate release {}",
                    vendor.label(),
                    rel.id
                );
                assert!(!rel.files.is_empty());
                for f in rel.files {
                    assert!(
                        is_sha256(f.sha256) && f.bytes > 0,
                        "{} {} {}",
                        vendor.label(),
                        rel.id,
                        f.name
                    );
                }
                if idx > 0 {
                    assert!(
                        rel.date <= releases[idx - 1].date,
                        "{} releases are not newest first",
                        vendor.label()
                    );
                }
            }
            assert_eq!(
                vendor.release_index(&releases[0].id.to_uppercase()),
                Some(0)
            );
            assert_eq!(vendor.release_index("no-such-release"), None);
        }
        // DLSS and DLSS Frame Generation releases line up by index, so a
        // shared Streamline folder can always move both to the same release.
        let dlss = Vendor::Dlss.releases();
        let fg = Vendor::DlssFg.releases();
        assert_eq!(dlss.len(), fg.len());
        for (a, b) in dlss.iter().zip(fg.iter()) {
            assert_eq!(a.id, b.id);
            assert!(a.files.iter().all(|f| b
                .files
                .iter()
                .any(|g| g.name == f.name && g.sha256 == f.sha256)));
        }
        assert_eq!(Vendor::Dlss.sibling(), Some(Vendor::DlssFg));
        assert_eq!(Vendor::DlssFg.sibling(), Some(Vendor::Dlss));
        assert_eq!(Vendor::Fsr.sibling(), None);
    }

    #[test]
    fn fsr_releases_are_exclusive_and_share_only_the_frame_generation_library() {
        let fsr = Vendor::Fsr.releases();
        assert_eq!(fsr.len(), 2);
        assert!(fsr.iter().all(|r| r.exclusive));
        assert_eq!(fsr[0].files.len(), 3);
        assert_eq!(fsr[1].files.len(), 1);
        assert_eq!(fsr[1].files[0].name, "amd_fidelityfx_vk.dll");
        let shared = fsr[0]
            .files
            .iter()
            .find(|f| f.name == "amd_fidelityfx_vk.dll")
            .unwrap();
        assert_eq!(shared.sha256, fsr[1].files[0].sha256);
        assert!(!Vendor::Dlss.releases()[0].exclusive);
    }

    #[test]
    fn status_reports_no_release_when_files_are_missing_or_unverified() {
        let root =
            std::env::temp_dir().join(format!("emblemweave-release-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let xess = root.join(Vendor::Xess.dir());
        std::fs::create_dir_all(&xess).unwrap();
        let empty = vendor_status_in(&xess, Vendor::Xess);
        assert_eq!(empty.release, None);
        assert!(!empty.ready());
        // A file with a pinned name and other contents is not a release.
        std::fs::write(xess.join("libxess.dll"), b"not the pinned dll").unwrap();
        let unverified = vendor_status_in(&xess, Vendor::Xess);
        assert_eq!(unverified.release, None);
        assert!(!unverified.ready());
        assert_eq!(unverified.mismatched(), vec!["libxess.dll"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn removal_covers_every_release_of_a_vendor() {
        let dir =
            std::env::temp_dir().join(format!("emblemweave-remove-release-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // FSR has two releases but three distinct file names in total.
        let out = remove_pinned_in(&dir, Vendor::Fsr);
        assert_eq!(out.absent, 3);
        // DLSS and DLSS Frame Generation together name nine files.
        let out = remove_pinned_in(&dir, Vendor::DlssFg);
        assert_eq!(out.absent, 9);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_names_select_a_vendor() {
        assert_eq!(vendor_from_cli("fsr"), Some(Vendor::Fsr));
        assert_eq!(vendor_from_cli(" DLSS "), Some(Vendor::Dlss));
        assert_eq!(vendor_from_cli("dlss-fg"), Some(Vendor::DlssFg));
        assert_eq!(vendor_from_cli("xess"), Some(Vendor::Xess));
        assert_eq!(vendor_from_cli("fidelityfx"), None);
        assert_eq!(vendor_from_cli("other"), None);
    }

    #[test]
    fn vendor_lists_match_the_engine_expected_file_names() {
        let mut fsr: Vec<&str> = Vendor::Fsr.files().iter().map(|f| f.name).collect();
        let mut expected_fsr = crate::engine::FSR_FILES.to_vec();
        fsr.sort_unstable();
        expected_fsr.sort_unstable();
        assert_eq!(fsr, expected_fsr);
        let dlss: Vec<&str> = Vendor::Dlss.files().iter().map(|f| f.name).collect();
        assert_eq!(dlss, crate::engine::DLSS_FILES.to_vec());
        let mut fg: Vec<&str> = Vendor::DlssFg.files().iter().map(|f| f.name).collect();
        fg.sort_unstable();
        let mut expected: Vec<&str> = crate::engine::DLSS_FILES
            .iter()
            .chain(crate::engine::DLSS_FRAMEGEN_FILES.iter())
            .copied()
            .collect();
        expected.sort_unstable();
        assert_eq!(fg, expected);
        let xess: Vec<&str> = Vendor::Xess.files().iter().map(|f| f.name).collect();
        assert_eq!(xess, crate::engine::XESS_FILES.to_vec());
    }

    #[test]
    fn zip_member_prefers_the_release_bin_x64_copy() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            let options = zip::write::SimpleFileOptions::default();
            writer
                .start_file("bin/x64/development/libxess.dll", options)
                .unwrap();
            std::io::Write::write_all(&mut writer, b"development").unwrap();
            writer.start_file("bin/x64/libxess.dll", options).unwrap();
            std::io::Write::write_all(&mut writer, b"release").unwrap();
            writer.finish().unwrap();
        }
        let bytes = buf.into_inner();
        assert_eq!(
            zip_member(&bytes, "libxess.dll").as_deref(),
            Some(&b"release"[..])
        );
        assert!(zip_member(&bytes, "missing.dll").is_none());
    }

    #[test]
    fn stage_and_swap_replaces_outdated_files_and_preserves_unrelated_ones() {
        let root = std::env::temp_dir().join("emblemweave-upscaler-install-test");
        let _ = std::fs::remove_dir_all(&root);
        let dest = root.join("xess");
        std::fs::create_dir_all(&dest).unwrap();
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let data = b"new verified bytes";
        let cached = cache.join("libxess.dll");
        std::fs::write(&cached, data).unwrap();
        std::fs::write(dest.join("libxess.dll"), b"old copy").unwrap();
        std::fs::write(dest.join("user-note.txt"), b"keep").unwrap();
        let digest = sha256_file(&cached).unwrap();
        let files = [StagedFile {
            name: "libxess.dll".into(),
            source: cached,
            sha256: digest,
        }];
        assert_eq!(stage_and_swap(&dest, &files).unwrap(), 1);
        assert_eq!(std::fs::read(dest.join("libxess.dll")).unwrap(), data);
        assert_eq!(std::fs::read(dest.join("user-note.txt")).unwrap(), b"keep");
        assert!(!dest.join("libxess.dll.new").exists());
        assert!(!dest.join("libxess.dll.old").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stage_and_swap_rolls_back_when_a_staged_digest_is_wrong() {
        let root = std::env::temp_dir().join("emblemweave-upscaler-rollback-test");
        let _ = std::fs::remove_dir_all(&root);
        let dest = root.join("fsr");
        std::fs::create_dir_all(&dest).unwrap();
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let first = cache.join("first.dll");
        let second = cache.join("second.dll");
        std::fs::write(&first, b"good").unwrap();
        std::fs::write(&second, b"changed").unwrap();
        std::fs::write(dest.join("first.dll"), b"old-one").unwrap();
        std::fs::write(dest.join("second.dll"), b"old-two").unwrap();
        let good = sha256_file(&first).unwrap();
        let files = [
            StagedFile {
                name: "first.dll".into(),
                source: first,
                sha256: good,
            },
            StagedFile {
                name: "second.dll".into(),
                source: second,
                sha256: "0".repeat(64),
            },
        ];
        assert!(stage_and_swap(&dest, &files).is_err());
        assert_eq!(std::fs::read(dest.join("first.dll")).unwrap(), b"old-one");
        assert_eq!(std::fs::read(dest.join("second.dll")).unwrap(), b"old-two");
        assert!(!dest.join("first.dll.new").exists());
        assert!(!dest.join("second.dll.new").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn statuses_report_missing_mismatched_and_partial_fsr_installs() {
        let root = std::env::temp_dir().join("emblemweave-upscaler-status-test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let empty = vendor_status_in(&root.join(Vendor::Fsr.dir()), Vendor::Fsr);
        assert!(!empty.ready());
        assert_eq!(empty.verified(), 0);
        assert!(!empty.any_present());
        assert_eq!(empty.missing().len(), 3);
        assert_eq!(empty.pending().len(), 3);

        // A lone v1.1.4 DLL is the partial FSR 3.1 layout that used to hide the
        // SDK 2.4 loader pair from the download buttons.
        let fsr = root.join(Vendor::Fsr.dir());
        std::fs::create_dir_all(&fsr).unwrap();
        std::fs::write(fsr.join("amd_fidelityfx_vk.dll"), b"old fsr dll").unwrap();
        let partial = vendor_status_in(&fsr, Vendor::Fsr);
        assert!(!partial.ready());
        assert!(partial.any_present());
        assert_eq!(partial.verified(), 0);
        assert_eq!(partial.mismatched(), vec!["amd_fidelityfx_vk.dll"]);
        let missing = partial.missing();
        assert!(missing.contains(&"amd_fidelityfx_loader_vk.dll"));
        assert!(missing.contains(&"amd_fidelityfx_upscaler_vk.dll"));
        assert_eq!(
            partial.pending().len(),
            3,
            "mismatched files need repair too"
        );

        // A small pinned file proves the verified state and the cache-neutral
        // directory check without needing a real vendor DLL.
        let data = b"verified upscaler bytes";
        let tiny = root.join("tiny.dll");
        std::fs::write(&tiny, data).unwrap();
        let digest: &'static str = Box::leak(sha256_file(&tiny).unwrap().into_boxed_str());
        let pin = PinnedFile {
            name: "tiny.dll",
            sha256: digest,
            bytes: data.len() as u64,
        };
        assert_eq!(file_state(&tiny, &pin), FileState::Verified);
        std::fs::write(&tiny, b"tampered").unwrap();
        assert_eq!(file_state(&tiny, &pin), FileState::Mismatch);
        let _ = std::fs::remove_file(&tiny);
        assert_eq!(file_state(&tiny, &pin), FileState::Missing);

        let statuses = statuses_in(&root);
        assert_eq!(statuses.dlss.files.len(), 4);
        assert_eq!(statuses.dlss_fg.files.len(), 9);
        assert_eq!(statuses.xess.files.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn graphics_status_hashing_fits_a_small_stack_and_reads_every_chunk() {
        let root = std::env::temp_dir().join(format!(
            "emblemweave-upscaler-stack-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join(Vendor::Fsr.dir());
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("amd_fidelityfx_vk.dll");
        // Larger than the 64 KiB read buffer, so hashing takes several reads.
        let data: Vec<u8> = (0..(192 * 1024 + 17)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let mut hasher = Sha256::new();
        hasher.update(&data);
        let expected: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();

        // Graphics calls statuses() -> vendor_status_in() -> sha256_file() from
        // its UI frame. A 1 MiB read array on the stack overflows the Windows UI
        // thread there; a 256 KiB stack keeps that regression checked while the
        // heap buffer passes and still hashes the whole file.
        let path_for_thread = path.clone();
        let dir_for_thread = dir.clone();
        let expected_for_thread = expected.clone();
        let outcome = std::thread::Builder::new()
            .name("upscaler-hash-small-stack".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let digest = sha256_file(&path_for_thread).unwrap();
                assert!(matches(&path_for_thread, &expected_for_thread));
                let status = vendor_status_in(&dir_for_thread, Vendor::Fsr);
                (digest, status)
            })
            .unwrap()
            .join();
        let (digest, status) = outcome.expect("upscaler status hashing must fit a small stack");
        assert_eq!(digest, expected);
        assert_eq!(status.mismatched(), vec!["amd_fidelityfx_vk.dll"]);
        assert!(status.missing().contains(&"amd_fidelityfx_loader_vk.dll"));
        assert!(status.missing().contains(&"amd_fidelityfx_upscaler_vk.dll"));
        assert!(!status.ready());
        let _ = std::fs::remove_dir_all(&root);
    }
}
