//! Automatic provisioning of the launcher's Python packages, and the reusable dependency manager behind it.
//!
//! The launcher owns one managed Python environment in `{data}/tools/pyenv`. This module checks it, reuses an existing
//! valid environment, creates or repairs the managed one in a hidden staging folder, verifies every package, swaps it
//! in by rename, and keeps the previous copy if anything fails. Nothing here asks the player to install Python, pip
//! or `zbic` by hand.
//!
//! Three sources can fill the environment:
//! - Wheels a package carries in `{engine}/wheels`, every file checked against `SHA256SUMS` before pip reads one.
//! - The pinned `zbic` wheel, downloaded over HTTPS from `files.pythonhosted.org` and checked against its pinned
//!   SHA-256 and size before installation. A verified copy stays in `{data}/cache/deps` for offline repair.
//! - The package index over HTTPS for the remaining packages (`capstone`, `lz4`, `zstandard`), where pip verifies the
//!   index hashes and the final environment still has to pass the health probe.
//!
//! The base interpreter is the carried Python 3.12.8 on Windows (`portable.rs`) or a system Python 3.10+ on Linux.
//! When Linux has no usable system Python with `venv`, `ensurepip` and `ssl`, the launcher downloads a pinned
//! python-build-standalone CPython 3.12.16 runtime, checks its SHA-256, extracts it into `{data}/tools/python` and
//! never touches the system Python.
//!
//! Diagnostics: every step, download address, hash, command result and failure is appended to
//! `{data}/logs/dependencies.log`, and `{data}/tools/dependencies.json` records the installed versions and source.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Pinned ZBIC release. The wheel table below names one verified artifact per Python tag and platform.
pub const ZBIC_VERSION: &str = "1.0.1.post1";
/// The minimum Python the managed environment accepts.
pub const PYTHON_MIN: (u32, u32) = (3, 10);
const STANDALONE_PYTHON_VERSION: &str = "3.12.16";

/// One pinned package in a managed environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Package {
    pub name: &'static str,
    /// Version installed when packages come from the package index, and the compatibility floor for health checks.
    pub version: &'static str,
}

/// What the ZBIC decode bridge needs.
pub const DECODE_PACKAGES: &[Package] = &[Package {
    name: "zbic",
    version: ZBIC_VERSION,
}];

/// What shader preparation imports (`nso_unpack.py`, `prepare_exefs.py`, `extract_corpus.py`).
pub const SHADER_PACKAGES: &[Package] = &[
    Package {
        name: "lz4",
        version: "4.4.5",
    },
    Package {
        name: "zstandard",
        version: "0.25.0",
    },
    Package {
        name: "zbic",
        version: ZBIC_VERSION,
    },
];

/// What the native Linux lifter and play preparation import.
pub const PLAYER_PACKAGES: &[Package] = &[
    Package {
        name: "capstone",
        version: "5.0.9",
    },
    Package {
        name: "lz4",
        version: "4.4.5",
    },
    Package {
        name: "zbic",
        version: ZBIC_VERSION,
    },
    Package {
        name: "zstandard",
        version: "0.25.0",
    },
];

/// One `zbic` wheel pinned by file name, size and SHA-256 (PyPI `zbic==1.0.1.post1`).
#[derive(Debug, Clone, Copy)]
pub struct WheelPin {
    pub cp: &'static str,
    pub platform: &'static str,
    pub file: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub url: &'static str,
}

/// Every pinned wheel for the platforms EmblemWeave ships on. Python 3.10 to 3.14 are covered; another interpreter
/// falls back to the package index over HTTPS, and the health probe still verifies the result.
pub const ZBIC_WHEELS: &[WheelPin] = &[
    WheelPin { cp: "cp310", platform: "win_amd64", file: "zbic-1.0.1.post1-cp310-cp310-win_amd64.whl", bytes: 157500, sha256: "af535a7d9ce7330f81018d397bf456996fa520690a2f55ec52bcc4622227dc99", url: "https://files.pythonhosted.org/packages/fb/f8/2f485cf9fc8da11300c583ba839a2ff74fe5c6ead41729a24651ce73e158/zbic-1.0.1.post1-cp310-cp310-win_amd64.whl" },
    WheelPin { cp: "cp311", platform: "win_amd64", file: "zbic-1.0.1.post1-cp311-cp311-win_amd64.whl", bytes: 157498, sha256: "20f695e1dd36c8377a353fdd2215217e0b9d749ee8aa733f35955dbb61ff8e15", url: "https://files.pythonhosted.org/packages/52/53/fcf28fca5569a6771c016d3784111bf6b9d2169c69c75ab4a835f20a1f92/zbic-1.0.1.post1-cp311-cp311-win_amd64.whl" },
    WheelPin { cp: "cp312", platform: "win_amd64", file: "zbic-1.0.1.post1-cp312-cp312-win_amd64.whl", bytes: 157499, sha256: "bc0e13554407ac977157026cdd7bdb7c2bf1411f76087f9d2cc0a6edbd4b191f", url: "https://files.pythonhosted.org/packages/4d/9f/8f92642e923acc52ef64b03dfdc69f21e4fda6b5a7915db4d17ffa094c45/zbic-1.0.1.post1-cp312-cp312-win_amd64.whl" },
    WheelPin { cp: "cp313", platform: "win_amd64", file: "zbic-1.0.1.post1-cp313-cp313-win_amd64.whl", bytes: 157501, sha256: "7fb94bb72f6f37d291d1fa6adae4b0d65efb9a5ad97bb6b4a0ef6e5aa802ef3d", url: "https://files.pythonhosted.org/packages/4f/7d/89aa26bee1646543d4aacc5c6078cabd8950839679310869ca0132e6d402/zbic-1.0.1.post1-cp313-cp313-win_amd64.whl" },
    WheelPin { cp: "cp314", platform: "win_amd64", file: "zbic-1.0.1.post1-cp314-cp314-win_amd64.whl", bytes: 160860, sha256: "fc6fa9df986371a8a37b03af2eea0a16046a3757115db38a79d34d9d1a134c7a", url: "https://files.pythonhosted.org/packages/0c/59/32e71feb8eff0f44d3d0751f26a719aab85a568e6e2ce8cbec93cd428581/zbic-1.0.1.post1-cp314-cp314-win_amd64.whl" },
    WheelPin { cp: "cp310", platform: "manylinux2014_x86_64", file: "zbic-1.0.1.post1-cp310-cp310-manylinux2014_x86_64.manylinux_2_17_x86_64.manylinux_2_28_x86_64.whl", bytes: 2559448, sha256: "aa6e3d0b8ba66b8cdb5fe09380565c94e8c1017f2388b456a63a112257b29890", url: "https://files.pythonhosted.org/packages/52/0f/79bcbfd8e1f018272ef84f92694b7341245666a57a9c1659fce49d9abc44/zbic-1.0.1.post1-cp310-cp310-manylinux2014_x86_64.manylinux_2_17_x86_64.manylinux_2_28_x86_64.whl" },
    WheelPin { cp: "cp311", platform: "manylinux2014_x86_64", file: "zbic-1.0.1.post1-cp311-cp311-manylinux2014_x86_64.manylinux_2_17_x86_64.manylinux_2_28_x86_64.whl", bytes: 2559501, sha256: "03d0b3629d46bf9bc86c089ee85599c7c05debd99d84e633ccdc326345a3b88b", url: "https://files.pythonhosted.org/packages/32/d3/3f8a6b38c2ca24377c8225cce9cd8c326513fee9087a9a1c789cf4737370/zbic-1.0.1.post1-cp311-cp311-manylinux2014_x86_64.manylinux_2_17_x86_64.manylinux_2_28_x86_64.whl" },
    WheelPin { cp: "cp312", platform: "manylinux2014_x86_64", file: "zbic-1.0.1.post1-cp312-cp312-manylinux2014_x86_64.manylinux_2_17_x86_64.manylinux_2_28_x86_64.whl", bytes: 2558905, sha256: "14e84cd23fc113e1cb9bdf688c00b863f7e16d6975ee4724b327386ead6e92a9", url: "https://files.pythonhosted.org/packages/6a/15/ad44619668dffbeacf5aae3da9fef1e92f73aa2b6bb0cfea0f436f041346/zbic-1.0.1.post1-cp312-cp312-manylinux2014_x86_64.manylinux_2_17_x86_64.manylinux_2_28_x86_64.whl" },
    WheelPin { cp: "cp313", platform: "manylinux2014_x86_64", file: "zbic-1.0.1.post1-cp313-cp313-manylinux2014_x86_64.manylinux_2_17_x86_64.manylinux_2_28_x86_64.whl", bytes: 2558924, sha256: "24dd63d52523701c630c836402d24f153ae0be1d7f2d03feef54ad9a38a7678e", url: "https://files.pythonhosted.org/packages/db/51/6268daa52dd50e50c44d26b69bf6888bba7304c8b01d766f45cb039b9bb8/zbic-1.0.1.post1-cp313-cp313-manylinux2014_x86_64.manylinux_2_17_x86_64.manylinux_2_28_x86_64.whl" },
    WheelPin { cp: "cp314", platform: "manylinux2014_x86_64", file: "zbic-1.0.1.post1-cp314-cp314-manylinux2014_x86_64.manylinux_2_17_x86_64.manylinux_2_28_x86_64.whl", bytes: 2559031, sha256: "a7d1110fef7efb9bc8ab370ff32161f33bc54c4a75e5c7b66d003731d667da75", url: "https://files.pythonhosted.org/packages/5c/1a/40a1a6e2d385e7f9c8ca04ff4d6941d5804393fb1349ba9cfc23dfa64e61/zbic-1.0.1.post1-cp314-cp314-manylinux2014_x86_64.manylinux_2_17_x86_64.manylinux_2_28_x86_64.whl" },
    WheelPin { cp: "cp310", platform: "manylinux2014_aarch64", file: "zbic-1.0.1.post1-cp310-cp310-manylinux2014_aarch64.manylinux_2_17_aarch64.manylinux_2_28_aarch64.whl", bytes: 2337824, sha256: "8d48a17386c4a32969ee52a4aa67e61b849634dac5f634a9a8cf5249cb3c37c5", url: "https://files.pythonhosted.org/packages/14/9e/39e689c24de0ef2d1667faea627203b65d5e866d1b8e11d0e0a6e2699934/zbic-1.0.1.post1-cp310-cp310-manylinux2014_aarch64.manylinux_2_17_aarch64.manylinux_2_28_aarch64.whl" },
    WheelPin { cp: "cp311", platform: "manylinux2014_aarch64", file: "zbic-1.0.1.post1-cp311-cp311-manylinux2014_aarch64.manylinux_2_17_aarch64.manylinux_2_28_aarch64.whl", bytes: 2337830, sha256: "432e86a57c5686b77ed4749437565b8b1106a4a84ac6c8a387ede527e869b8ae", url: "https://files.pythonhosted.org/packages/cc/dc/ff7bd6dd464ee144144635e277d6398d50c7e582e4a74c4339b6163f2701/zbic-1.0.1.post1-cp311-cp311-manylinux2014_aarch64.manylinux_2_17_aarch64.manylinux_2_28_aarch64.whl" },
    WheelPin { cp: "cp312", platform: "manylinux2014_aarch64", file: "zbic-1.0.1.post1-cp312-cp312-manylinux2014_aarch64.manylinux_2_17_aarch64.manylinux_2_28_aarch64.whl", bytes: 2336362, sha256: "84446ac1e7a69d4cc87e1b1ac670440c594a5e78185ad0adfe6a430d12f7031d", url: "https://files.pythonhosted.org/packages/8f/c9/7092df488cff010714315424d5a103e18a61cabf6046e5faa2e07c5b5d71/zbic-1.0.1.post1-cp312-cp312-manylinux2014_aarch64.manylinux_2_17_aarch64.manylinux_2_28_aarch64.whl" },
    WheelPin { cp: "cp313", platform: "manylinux2014_aarch64", file: "zbic-1.0.1.post1-cp313-cp313-manylinux2014_aarch64.manylinux_2_17_aarch64.manylinux_2_28_aarch64.whl", bytes: 2336348, sha256: "ea61f5d3e1cb22e3e4701a05605c4c6e2d26eb250c3aabf84e7ebf48012a56cb", url: "https://files.pythonhosted.org/packages/44/5e/bbe8d2a4e2f23d00530774b028083e899a40c63a8b65bd7866cbffefe4f5/zbic-1.0.1.post1-cp313-cp313-manylinux2014_aarch64.manylinux_2_17_aarch64.manylinux_2_28_aarch64.whl" },
    WheelPin { cp: "cp314", platform: "manylinux2014_aarch64", file: "zbic-1.0.1.post1-cp314-cp314-manylinux2014_aarch64.manylinux_2_17_aarch64.manylinux_2_28_aarch64.whl", bytes: 2336411, sha256: "7265b40c1594ec1f75778e0ef76fec6c851d1a6ebc0ca951670dd9d88e4e24a5", url: "https://files.pythonhosted.org/packages/e4/1f/54cc216f7d72f94a96209198b858d2d4c0182aee38a79c321ac12344334b/zbic-1.0.1.post1-cp314-cp314-manylinux2014_aarch64.manylinux_2_17_aarch64.manylinux_2_28_aarch64.whl" },
];

/// The pinned standalone CPython runtime for Linux when no system Python can create a virtual environment.
#[derive(Debug, Clone, Copy)]
pub struct RuntimePin {
    pub file: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
}

/// The Linux standalone runtime for this CPU architecture, from python-build-standalone release 20261215.
pub fn standalone_python_pin() -> Option<RuntimePin> {
    match std::env::consts::ARCH {
        "x86_64" => Some(RuntimePin {
            file: "cpython-3.12.16+20261215-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz",
            url: "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.12.16%2B20261215-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz",
            sha256: "482ab7e324d42b0701f9ae88a8a86e9591b84a9a89d69e91d760796474609aad",
            bytes: 31_010_528,
        }),
        "aarch64" => Some(RuntimePin {
            file: "cpython-3.12.16+20261215-aarch64-unknown-linux-gnu-install_only_stripped.tar.gz",
            url: "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.12.16%2B20261215-aarch64-unknown-linux-gnu-install_only_stripped.tar.gz",
            sha256: "377068f63325422b75679c9c1b3f9a73d5630ea545b289cfe4bc6b969dfd1c20",
            bytes: 27_197_460,
        }),
        _ => None,
    }
}

/// The wheel platform tag for this host, when pinned wheels exist for it.
pub fn host_wheel_platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some("win_amd64"),
        ("linux", "x86_64") => Some("manylinux2014_x86_64"),
        ("linux", "aarch64") => Some("manylinux2014_aarch64"),
        _ => None,
    }
}

/// The pinned `zbic` wheel for a Python version (`3.12.8`, ...) and wheel platform tag.
pub fn wheel_pin(python_version: &str, platform: &str) -> Option<&'static WheelPin> {
    let mut parts = python_version.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    if major != 3 {
        return None;
    }
    let cp = format!("cp{major}{minor}");
    ZBIC_WHEELS
        .iter()
        .find(|pin| pin.cp == cp && pin.platform == platform)
}

/// State of one Python environment or of the managed environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvState {
    Missing,
    Ready,
    Outdated,
    Incomplete,
}

impl EnvState {
    pub fn label(self) -> &'static str {
        match self {
            EnvState::Missing => "missing",
            EnvState::Ready => "ready",
            EnvState::Outdated => "outdated",
            EnvState::Incomplete => "incomplete",
        }
    }
}

/// Result of the environment health probe.
#[derive(Debug, Clone)]
pub struct EnvReport {
    pub state: EnvState,
    pub python: PathBuf,
    pub version: Option<String>,
    pub is_venv: bool,
    pub missing: Vec<String>,
    pub outdated: Vec<String>,
    pub versions: BTreeMap<String, String>,
    pub detail: String,
}

impl EnvReport {
    fn missing(python: &Path) -> Self {
        Self {
            state: EnvState::Missing,
            python: python.to_path_buf(),
            version: None,
            is_venv: false,
            missing: Vec::new(),
            outdated: Vec::new(),
            versions: BTreeMap::new(),
            detail: format!("{} does not exist", python.display()),
        }
    }
    fn incomplete(python: &Path, detail: String) -> Self {
        Self {
            state: EnvState::Incomplete,
            python: python.to_path_buf(),
            version: None,
            is_venv: false,
            missing: Vec::new(),
            outdated: Vec::new(),
            versions: BTreeMap::new(),
            detail,
        }
    }
}

/// Background job state for the Requirements page.
#[derive(Debug, Clone, Default)]
pub struct JobStatus {
    pub running: bool,
    pub fraction: f32,
    pub line: String,
    pub done: bool,
    pub ok: bool,
    pub summary: String,
}

type Fetcher<'a> = dyn FnMut(
        &Path,
        &str,
        u64,
        &mut dyn FnMut(u64, Option<u64>),
        &dyn Fn() -> bool,
    ) -> Result<(), String>
    + 'a;

/// The dependency manager for one data folder and one engine folder. Tests inject the base Python and the download
/// function; production code uses [`Manager::for_app`].
#[derive(Debug, Clone)]
pub struct Manager {
    data_dir: PathBuf,
    engine_root: Option<PathBuf>,
    forced_base: Option<Option<PathBuf>>,
    allow_runtime_download: bool,
}

impl Manager {
    pub fn new(data_dir: impl Into<PathBuf>, engine_root: Option<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            engine_root,
            forced_base: None,
            allow_runtime_download: true,
        }
    }

    /// The manager for this running launcher: its data folder (`Config::dir`) and engine folder (`engine::root`).
    pub fn for_app() -> Result<Self, String> {
        let data = crate::config::Config::dir().ok_or(crate::platform::NO_DATA_DIR)?;
        Ok(Self::new(data, crate::engine::root()))
    }

    /// Tests only: force the base interpreter, or `None` to simulate a machine with no Python at all.
    pub fn with_forced_base(mut self, base: Option<PathBuf>) -> Self {
        self.forced_base = Some(base);
        self
    }

    /// Tests only: allow or refuse the fallback Python runtime download.
    pub fn with_runtime_download(mut self, allow: bool) -> Self {
        self.allow_runtime_download = allow;
        self
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }
    pub fn tools_dir(&self) -> PathBuf {
        self.data_dir.join("tools")
    }
    pub fn env_dir(&self) -> PathBuf {
        self.tools_dir().join("pyenv")
    }
    pub fn env_python(&self) -> PathBuf {
        venv_python(&self.env_dir())
    }
    pub fn runtime_dir(&self) -> PathBuf {
        self.tools_dir().join("python")
    }
    pub fn cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache").join("deps")
    }
    pub fn log_file(&self) -> PathBuf {
        self.data_dir.join("logs").join("dependencies.log")
    }
    pub fn record_path(&self) -> PathBuf {
        self.tools_dir().join("dependencies.json")
    }

    /// Append one line to `{data}/logs/dependencies.log`.
    pub fn log_line(&self, line: &str) {
        append_log(&self.log_file(), line);
    }

    /// Health check of the launcher-managed environment only.
    pub fn managed_report(&self, packages: &[Package]) -> EnvReport {
        check_env(&self.env_python(), packages)
    }

    /// An existing environment that already passes the health check, without changing anything: the engine's
    /// `tools/.venv` (or `recomp/.venv`), the launcher-managed environment, then a system Python that already has
    /// every required package.
    pub fn locate(&self, packages: &[Package]) -> Option<(PathBuf, EnvReport)> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(root) = &self.engine_root {
            if cfg!(windows) {
                candidates.push(
                    root.join("tools")
                        .join(".venv")
                        .join("Scripts")
                        .join("python.exe"),
                );
            } else {
                candidates.push(root.join("tools").join(".venv").join("bin").join("python"));
                candidates.push(root.join("recomp").join(".venv").join("bin").join("python"));
                candidates.push(runtime_python_path(&self.runtime_dir()));
            }
        }
        candidates.push(self.env_python());
        for python in candidates {
            if !fs::metadata(&python).map(|m| m.is_file()).unwrap_or(false) {
                continue;
            }
            let report = check_env(&python, packages);
            if report.state == EnvState::Ready {
                return Some((python, report));
            }
        }
        // A forced base keeps tests hermetic: never reuse a system interpreter that happens to have the packages.
        if self.forced_base.is_none() {
            for cmd in system_candidates() {
                if !fs::metadata(&cmd.program)
                    .map(|m| m.is_file())
                    .unwrap_or(false)
                {
                    continue;
                }
                let report = check_env(&cmd.program, packages);
                if report.state == EnvState::Ready {
                    return Some((cmd.program, report));
                }
            }
        }
        None
    }

    /// Ensure the managed environment has every requested package, repairing or updating it when needed.
    pub fn ensure(
        &self,
        packages: &[Package],
        progress: &mut dyn FnMut(f32, String),
        log: &mut dyn FnMut(&str),
    ) -> Result<PathBuf, String> {
        self.ensure_cancellable(packages, progress, log, &|| false)
    }

    /// [`Manager::ensure`] with a cancellation check. A canceled operation stops its child process, removes its
    /// staging folder and leaves the previous environment untouched.
    pub fn ensure_cancellable(
        &self,
        packages: &[Package],
        progress: &mut dyn FnMut(f32, String),
        log: &mut dyn FnMut(&str),
        canceled: &dyn Fn() -> bool,
    ) -> Result<PathBuf, String> {
        let mut fetch = |part: &Path,
                         url: &str,
                         bytes: u64,
                         on_progress: &mut dyn FnMut(u64, Option<u64>),
                         cancel: &dyn Fn() -> bool| {
            curl_fetch(part, url, bytes, on_progress, cancel)
        };
        self.ensure_impl(packages, progress, log, canceled, &mut fetch)
    }

    fn ensure_impl(
        &self,
        packages: &[Package],
        progress: &mut dyn FnMut(f32, String),
        log: &mut dyn FnMut(&str),
        canceled: &dyn Fn() -> bool,
        fetch: &mut Fetcher,
    ) -> Result<PathBuf, String> {
        if packages.is_empty() {
            return Err("no dependencies were requested".into());
        }
        let log_file = self.log_file();
        let mut emit = |line: &str| {
            append_log(&log_file, line);
            log(line);
        };
        let wanted = packages_line(packages);
        progress(0.01, format!("Checking {}…", wanted));
        if let Some((python, report)) = self.locate(packages) {
            emit(&format!(
                "reusing verified environment at {} for {} ({})",
                python.display(),
                wanted,
                versions_line(&report.versions)
            ));
            progress(1.0, "Ready.".into());
            return Ok(python);
        }
        if canceled() {
            return Err("Canceled.".into());
        }
        let _lock = match ProvisionLock::acquire_wait(&self.tools_dir(), canceled, &mut emit) {
            Ok(lock) => lock,
            Err(e) => {
                emit(&format!("provisioning failed: {e}"));
                return Err(e);
            }
        };
        if let Some((python, report)) = self.locate(packages) {
            emit(&format!(
                "reusing verified environment at {} for {} (finished by another operation; {})",
                python.display(),
                wanted,
                versions_line(&report.versions)
            ));
            progress(1.0, "Ready.".into());
            return Ok(python);
        }
        emit(&format!(
            "=== provisioning {} into {} ===",
            wanted,
            self.env_dir().display()
        ));
        let result = self.install_managed(packages, progress, &mut emit, canceled, fetch);
        match &result {
            Ok(python) => {
                emit(&format!(
                    "provisioning finished: {} is ready at {}",
                    wanted,
                    python.display()
                ));
                progress(1.0, "Ready.".into());
            }
            Err(e) => emit(&format!("provisioning failed: {e}")),
        }
        result
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn append_log(path: &Path, line: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = writeln!(file, "[{:>10}] {line}", now_secs());
    }
}

fn packages_line(packages: &[Package]) -> String {
    packages
        .iter()
        .map(|p| format!("{} {}", p.name, p.version))
        .collect::<Vec<_>>()
        .join(", ")
}

fn versions_line(versions: &BTreeMap<String, String>) -> String {
    versions
        .iter()
        .map(|(name, version)| format!("{name} {version}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("reading {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(ew_format::hex(hasher.finalize()))
}

/// Leading numeric release components: `1.0.1.post1` and `1.0.1` both give `[1, 0, 1]`, so a post release counts
/// as the release it follows and `1.0.0` is still older than `1.0.1`.
fn release_tuple(version: &str) -> Option<Vec<u64>> {
    let mut out = Vec::new();
    for part in version.trim().split('.') {
        if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
            break;
        }
        out.push(part.parse().ok()?);
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn cmp_release(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
    let len = a.len().max(b.len());
    for i in 0..len {
        let av = a.get(i).copied().unwrap_or(0);
        let bv = b.get(i).copied().unwrap_or(0);
        match av.cmp(&bv) {
            std::cmp::Ordering::Equal => {}
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

/// Whether `installed` satisfies the minimum `required` release.
fn version_compatible(installed: &str, required: &str) -> bool {
    match (release_tuple(installed), release_tuple(required)) {
        (Some(have), Some(need)) => cmp_release(&have, &need) != std::cmp::Ordering::Less,
        _ => false,
    }
}

fn venv_python(env: &Path) -> PathBuf {
    if cfg!(windows) {
        env.join("Scripts").join("python.exe")
    } else {
        env.join("bin").join("python")
    }
}

fn runtime_python_path(runtime: &Path) -> PathBuf {
    let py3 = runtime.join("bin").join("python3");
    if py3.is_file() {
        py3
    } else {
        runtime.join("bin").join("python")
    }
}

fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn remove_path(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() || meta.is_file() {
        let _ = fs::remove_file(path);
    } else {
        let _ = fs::remove_dir_all(path);
    }
}

struct CleanupDir {
    path: PathBuf,
    active: bool,
}

impl CleanupDir {
    fn new(path: PathBuf) -> Self {
        Self { path, active: true }
    }
    fn keep(&mut self) {
        self.active = false;
    }
}

impl Drop for CleanupDir {
    fn drop(&mut self) {
        if self.active {
            remove_path(&self.path);
        }
    }
}

struct ProvisionLock {
    file: fs::File,
}

impl ProvisionLock {
    fn acquire_wait(
        tools: &Path,
        canceled: &dyn Fn() -> bool,
        log: &mut dyn FnMut(&str),
    ) -> Result<Self, String> {
        fs::create_dir_all(tools).map_err(|e| format!("creating {}: {e}", tools.display()))?;
        let path = tools.join(".provision.lock");
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| format!("opening lock {}: {e}", path.display()))?;
        let start = Instant::now();
        let mut told = false;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { file }),
                Err(fs::TryLockError::WouldBlock) => {
                    if canceled() {
                        return Err("Canceled.".into());
                    }
                    if !told {
                        log("another dependency operation is running; waiting for it to finish…");
                        told = true;
                    }
                    if start.elapsed() > Duration::from_secs(30 * 60) {
                        return Err(format!(
                            "timed out waiting for another dependency operation (lock file {})",
                            path.display()
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
                Err(fs::TryLockError::Error(e)) => {
                    return Err(format!("locking {}: {e}", path.display()))
                }
            }
        }
    }
}

impl Drop for ProvisionLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[derive(Debug, Default)]
struct CmdOut {
    success: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
    timed_out: bool,
    canceled: bool,
    spawn_error: Option<String>,
}

impl CmdOut {
    fn tail(&self, n: usize) -> String {
        if let Some(err) = &self.spawn_error {
            return err.clone();
        }
        if self.timed_out {
            return "the process timed out and was stopped".into();
        }
        if self.canceled {
            return "canceled".into();
        }
        let lines: Vec<&str> = self
            .stderr
            .lines()
            .chain(self.stdout.lines())
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let start = lines.len().saturating_sub(n);
        if lines.is_empty() {
            format!("exit {}", self.code.unwrap_or(-1))
        } else {
            lines[start..].join(" | ")
        }
    }
}

fn prepare_python_env(cmd: &mut Command, pip: bool) {
    cmd.env_remove("PYTHONPATH")
        .env_remove("PYTHONHOME")
        .env("PYTHONNOUSERSITE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if pip {
        cmd.env("PIP_NO_INPUT", "1")
            .env("PIP_DISABLE_PIP_VERSION_CHECK", "1");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
}

fn run_cmd(cmd: &mut Command, timeout: Duration, canceled: &dyn Fn() -> bool) -> CmdOut {
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            return CmdOut {
                spawn_error: Some(e.to_string()),
                ..Default::default()
            }
        }
    };
    // Drain both pipes on reader threads before polling, so a verbose child can never block on a full pipe while
    // this loop waits for it to exit (and can still be canceled or timed out).
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_reader = stdout_pipe.map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_reader = stderr_pipe.map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let mut status = None;
    let mut spawn_error = None;
    let start = Instant::now();
    let mut timed_out = false;
    let mut was_canceled = false;
    loop {
        match child.try_wait() {
            Ok(Some(done)) => {
                status = Some(done);
                break;
            }
            Ok(None) => {
                if canceled() {
                    was_canceled = true;
                    crate::engine::kill_tree(child.id(), &mut |_| {});
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                if start.elapsed() > timeout {
                    timed_out = true;
                    crate::engine::kill_tree(child.id(), &mut |_| {});
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                spawn_error = Some(format!("waiting for the process: {e}"));
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let stdout = stdout_reader
        .and_then(|t| t.join().ok())
        .unwrap_or_default();
    let stderr = stderr_reader
        .and_then(|t| t.join().ok())
        .unwrap_or_default();
    match spawn_error {
        Some(e) => CmdOut {
            spawn_error: Some(e),
            timed_out,
            canceled: was_canceled,
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            ..Default::default()
        },
        None => CmdOut {
            success: status.map(|s| s.success()).unwrap_or(false),
            code: status.and_then(|s| s.code()),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            timed_out,
            canceled: was_canceled,
            spawn_error: None,
        },
    }
}

fn log_output(log: &mut dyn FnMut(&str), label: &str, out: &CmdOut) {
    log(&format!("{label}: exit {}", out.code.unwrap_or(-1)));
    if let Some(err) = &out.spawn_error {
        log(&format!("{label}: could not start: {err}"));
    }
    for line in out
        .stdout
        .lines()
        .chain(out.stderr.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(400)
    {
        log(line);
    }
}

fn last_line(text: &str) -> String {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("the process printed nothing")
        .to_string()
}

fn probe_failure_detail(stdout: &str, stderr: &str) -> String {
    if stderr.trim().is_empty() {
        last_line(stdout)
    } else {
        last_line(stderr)
    }
}

#[derive(Debug, Clone)]
struct PythonCmd {
    program: PathBuf,
    leading: Vec<&'static str>,
    origin: String,
}

impl PythonCmd {
    fn display(&self) -> String {
        let mut s = self.program.display().to_string();
        for arg in &self.leading {
            s.push(' ');
            s.push_str(arg);
        }
        s
    }
}

#[derive(Debug, Clone)]
struct BaseInfo {
    version: (u32, u32, u32),
    version_text: String,
    executable: String,
    platform: String,
    machine: String,
    problems: Vec<String>,
}

#[derive(Debug, Clone)]
struct PyBase {
    cmd: PythonCmd,
    info: BaseInfo,
}

const BASE_PROBE: &str = r#"import json, sys
caps = {}
for name in ("venv", "ensurepip", "ssl"):
    try:
        __import__(name)
        caps[name] = ""
    except BaseException as exc:
        caps[name] = "{}: {}".format(type(exc).__name__, exc)
try:
    import platform
    machine = platform.machine()
except BaseException:
    machine = ""
print("EW_BASE " + json.dumps({
    "version": "{}.{}.{}".format(*sys.version_info[:3]),
    "major": sys.version_info[0],
    "minor": sys.version_info[1],
    "executable": sys.executable,
    "platform": sys.platform,
    "machine": machine,
    "caps": caps,
}))
"#;

fn parse_base_output(stdout: &str, stderr: &str) -> Result<BaseInfo, String> {
    let Some(line) = stdout
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("EW_BASE "))
    else {
        return Err(format!(
            "did not report its version: {}",
            probe_failure_detail(stdout, stderr)
        ));
    };
    let value: serde_json::Value =
        serde_json::from_str(line).map_err(|_| "reported an unreadable version".to_string())?;
    let major = value
        .get("major")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0) as u32;
    let minor = value
        .get("minor")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0) as u32;
    let patch = value
        .get("version")
        .and_then(serde_json::Value::as_str)
        .and_then(|v| v.split('.').nth(2))
        .and_then(|v| {
            v.trim_matches(|c: char| !c.is_ascii_digit())
                .parse::<u32>()
                .ok()
        })
        .unwrap_or(0);
    let version_text = value
        .get("version")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| format!("{major}.{minor}.{patch}"));
    if major == 0 {
        return Err("reported an unreadable version".into());
    }
    let mut problems = Vec::new();
    if let Some(caps) = value.get("caps").and_then(serde_json::Value::as_object) {
        for (name, problem) in caps {
            if let Some(text) = problem.as_str() {
                if !text.trim().is_empty() {
                    problems.push(format!("{name}: {text}"));
                }
            }
        }
    }
    Ok(BaseInfo {
        version: (major, minor, patch),
        version_text,
        executable: value
            .get("executable")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        platform: value
            .get("platform")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        machine: value
            .get("machine")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        problems,
    })
}

fn validate_base(info: &BaseInfo, cmd: &PythonCmd) -> Result<(), String> {
    if (info.version.0, info.version.1) < PYTHON_MIN {
        return Err(format!(
            "Python {} at {} is older than {}.{}",
            info.version_text,
            cmd.display(),
            PYTHON_MIN.0,
            PYTHON_MIN.1
        ));
    }
    if cfg!(windows) && !info.platform.starts_with("win") {
        return Err(format!(
            "{} at {} is not a Windows Python (it reports {})",
            info.version_text,
            cmd.display(),
            info.platform
        ));
    }
    if cfg!(target_os = "linux") && !info.platform.starts_with("linux") {
        return Err(format!(
            "{} at {} is not a Linux Python (it reports {})",
            info.version_text,
            cmd.display(),
            info.platform
        ));
    }
    if !info.problems.is_empty() {
        return Err(format!(
            "Python {} at {} cannot create a virtual environment: {}",
            info.version_text,
            cmd.display(),
            info.problems.join("; ")
        ));
    }
    Ok(())
}

fn probe_base(cmd: &PythonCmd) -> Result<BaseInfo, String> {
    let mut command = Command::new(&cmd.program);
    command.args(&cmd.leading).args(["-I", "-c", BASE_PROBE]);
    prepare_python_env(&mut command, false);
    let out = run_cmd(&mut command, Duration::from_secs(20), &|| false);
    if let Some(err) = &out.spawn_error {
        return Err(format!("could not start: {err}"));
    }
    if out.timed_out {
        return Err("timed out while asking for its version".into());
    }
    parse_base_output(&out.stdout, &out.stderr)
}

fn try_base_candidates(
    candidates: Vec<PythonCmd>,
    failures: &mut Vec<String>,
    log: &mut dyn FnMut(&str),
) -> Option<PyBase> {
    for cmd in candidates {
        match probe_base(&cmd) {
            Ok(info) => match validate_base(&info, &cmd) {
                Ok(()) => {
                    log(&format!(
                        "using Python {} ({}) from {} [{}]",
                        info.version_text,
                        info.executable,
                        cmd.display(),
                        cmd.origin
                    ));
                    return Some(PyBase { cmd, info });
                }
                Err(why) => {
                    log(&format!(
                        "skipping Python candidate {}: {why}",
                        cmd.display()
                    ));
                    failures.push(why);
                }
            },
            Err(why) => {
                log(&format!(
                    "skipping Python candidate {}: {why}",
                    cmd.display()
                ));
                failures.push(format!("{}: {why}", cmd.display()));
            }
        }
    }
    None
}

const ENV_PROBE_TEMPLATE: &str = r#"import importlib, importlib.metadata, json, sys
checks = [
__CHECKS__]
missing = []
versions = {}
for name, minimum in checks:
    try:
        importlib.import_module(name)
    except BaseException as exc:
        missing.append("{}: {}: {}".format(name, type(exc).__name__, exc))
        continue
    try:
        versions[name] = importlib.metadata.version(name)
    except BaseException as exc:
        versions[name] = None
        missing.append("{}: package metadata: {}".format(name, exc))
if not missing and any(name == "lz4" for name, _ in checks):
    try:
        import lz4.block
    except BaseException as exc:
        missing.append("lz4.block: {}: {}".format(type(exc).__name__, exc))
if not missing and any(name == "zbic" for name, _ in checks):
    try:
        import zbic
        data = b"EmblemWeave ZBIC self-test " * 512
        packed = zbic.compress(data)
        if not isinstance(packed, (bytes, bytearray)) or zbic.decompress(packed) != data:
            missing.append("zbic: compress/decompress roundtrip mismatch")
    except BaseException as exc:
        missing.append("zbic: {}: {}".format(type(exc).__name__, exc))
print("EW_ENV " + json.dumps({"version": "{}.{}.{}".format(*sys.version_info[:3]), "executable": sys.executable, "is_venv": sys.prefix != sys.base_prefix, "missing": missing, "versions": versions}))
"#;

fn env_probe_script(packages: &[Package]) -> String {
    let mut checks = String::new();
    for p in packages {
        checks.push_str(&format!("    ({:?}, {:?}),\n", p.name, p.version));
    }
    ENV_PROBE_TEMPLATE.replace("__CHECKS__", &checks)
}

fn parse_env_output(stdout: &str, stderr: &str, packages: &[Package], python: &Path) -> EnvReport {
    let Some(line) = stdout.lines().rev().find_map(|l| l.strip_prefix("EW_ENV ")) else {
        return EnvReport::incomplete(
            python,
            format!(
                "the interpreter at {} did not report its packages: {}",
                python.display(),
                probe_failure_detail(stdout, stderr)
            ),
        );
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
        return EnvReport::incomplete(
            python,
            format!(
                "the package probe at {} returned unreadable JSON",
                python.display()
            ),
        );
    };
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let is_venv = value
        .get("is_venv")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let missing: Vec<String> = value
        .get("missing")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut versions = BTreeMap::new();
    if let Some(map) = value.get("versions").and_then(serde_json::Value::as_object) {
        for (name, v) in map {
            if let Some(text) = v.as_str() {
                if !text.trim().is_empty() {
                    versions.insert(name.clone(), text.to_string());
                }
            }
        }
    }
    let mut report = EnvReport {
        state: EnvState::Ready,
        python: python.to_path_buf(),
        version: (!version.is_empty()).then(|| version.clone()),
        is_venv,
        missing: missing.clone(),
        outdated: Vec::new(),
        versions,
        detail: String::new(),
    };
    if !missing.is_empty() {
        report.state = EnvState::Incomplete;
        report.detail = format!(
            "Python {version} at {} cannot load every required package: {}",
            python.display(),
            missing.join("; ")
        );
        return report;
    }
    for p in packages {
        let Some(installed) = report.versions.get(p.name) else {
            report
                .missing
                .push(format!("{}: version metadata missing", p.name));
            report.state = EnvState::Incomplete;
            continue;
        };
        if !version_compatible(installed, p.version) {
            report.outdated.push(format!(
                "{} {installed} is older than {}",
                p.name, p.version
            ));
            report.state = EnvState::Outdated;
        }
    }
    if report.state == EnvState::Incomplete {
        report.detail = format!(
            "Python {version} at {} has packages without readable version metadata: {}",
            python.display(),
            report.missing.join("; ")
        );
    } else if report.state == EnvState::Outdated {
        report.detail = format!(
            "outdated package(s) in Python {version} at {}: {}",
            python.display(),
            report.outdated.join("; ")
        );
    } else {
        let names = packages
            .iter()
            .map(|p| p.name)
            .collect::<Vec<_>>()
            .join(", ");
        report.detail = format!(
            "Python {version} at {} imports {names} ({}); the ZBIC roundtrip passed",
            python.display(),
            versions_line(&report.versions)
        );
    }
    report
}

fn check_env(python: &Path, packages: &[Package]) -> EnvReport {
    if !fs::metadata(python).map(|m| m.is_file()).unwrap_or(false) {
        return EnvReport::missing(python);
    }
    let script = env_probe_script(packages);
    let mut cmd = Command::new(python);
    cmd.args(["-I", "-c", &script]);
    prepare_python_env(&mut cmd, false);
    let out = run_cmd(&mut cmd, Duration::from_secs(45), &|| false);
    if let Some(err) = &out.spawn_error {
        return EnvReport::incomplete(
            python,
            format!("could not start {}: {err}", python.display()),
        );
    }
    if out.timed_out {
        return EnvReport::incomplete(
            python,
            format!(
                "the interpreter at {} timed out while checking its packages",
                python.display()
            ),
        );
    }
    parse_env_output(&out.stdout, &out.stderr, packages, python)
}

#[cfg(windows)]
fn candidate_names(name: &str) -> Vec<String> {
    if name.contains('.') {
        vec![name.to_string()]
    } else {
        vec![
            format!("{name}.exe"),
            format!("{name}.cmd"),
            name.to_string(),
        ]
    }
}

#[cfg(not(windows))]
fn candidate_names(name: &str) -> Vec<String> {
    vec![name.to_string()]
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
}

fn find_programs(name: &str) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    #[cfg(target_os = "linux")]
    for dir in [
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/usr/local/sbin",
        "/usr/sbin",
    ] {
        dirs.push(PathBuf::from(dir));
    }
    let mut out = Vec::new();
    for dir in dirs {
        for candidate in candidate_names(name) {
            let path = dir.join(candidate);
            if is_executable_file(&path) && !out.contains(&path) {
                out.push(path);
            }
        }
    }
    out
}

fn system_candidates() -> Vec<PythonCmd> {
    let mut out: Vec<PythonCmd> = Vec::new();
    let mut add = |program: PathBuf, leading: Vec<&'static str>, origin: &str| {
        if !out
            .iter()
            .any(|c| c.program == program && c.leading == leading)
        {
            out.push(PythonCmd {
                program,
                leading,
                origin: origin.to_string(),
            });
        }
    };
    #[cfg(windows)]
    {
        for name in ["python", "python3"] {
            for path in find_programs(name) {
                add(path, Vec::new(), "system Python");
            }
        }
        for path in find_programs("py") {
            add(path, vec!["-3"], "Python launcher (py -3)");
        }
    }
    #[cfg(not(windows))]
    {
        for name in ["python3", "python"] {
            for path in find_programs(name) {
                add(path, Vec::new(), "system Python");
            }
        }
    }
    out
}

/// Refuse absolute paths, drive prefixes and `..` components in archive entry paths and link targets, so extraction
/// can never write or link outside the staging folder.
fn validate_archive_path(path: &Path, archive: &Path) -> Result<(), String> {
    use std::path::Component;
    if path.as_os_str().is_empty() {
        return Err(format!(
            "{} contains an entry with an empty path",
            archive.display()
        ));
    }
    for component in path.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "refusing {}: entry {} escapes the staging folder",
                    archive.display(),
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

/// Unpack a pinned standalone CPython archive into `unpack` and return its `python/` folder. Extraction happens in a
/// fresh staging folder; every entry path and link target is checked before the entry is written.
fn unpack_standalone(archive: &Path, unpack: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(unpack).map_err(|e| format!("creating {}: {e}", unpack.display()))?;
    let file =
        fs::File::open(archive).map_err(|e| format!("opening {}: {e}", archive.display()))?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut tar = tar::Archive::new(decoder);
    tar.set_preserve_permissions(true);
    let mut unpacked_files = 0usize;
    for entry in tar
        .entries()
        .map_err(|e| format!("extracting {}: {e}", archive.display()))?
    {
        let mut entry = entry.map_err(|e| format!("extracting {}: {e}", archive.display()))?;
        let path = entry
            .path()
            .map_err(|e| {
                format!(
                    "extracting {}: unreadable entry path: {e}",
                    archive.display()
                )
            })?
            .into_owned();
        validate_archive_path(&path, archive)?;
        if let Some(link) = entry.link_name().map_err(|e| {
            format!(
                "extracting {}: unreadable link target: {e}",
                archive.display()
            )
        })? {
            validate_archive_path(&link, archive)?;
        }
        let inside = entry
            .unpack_in(unpack)
            .map_err(|e| format!("extracting {}: {e}", archive.display()))?;
        if !inside {
            return Err(format!(
                "refusing {}: entry {} would be written outside {}",
                archive.display(),
                path.display(),
                unpack.display()
            ));
        }
        unpacked_files += 1;
    }
    if unpacked_files == 0 {
        return Err(format!("{} contains no files", archive.display()));
    }
    let src = unpack.join("python");
    let has_python = ["bin/python3", "bin/python"].iter().any(|rel| {
        fs::metadata(src.join(rel))
            .map(|m| m.is_file())
            .unwrap_or(false)
    });
    if !has_python {
        return Err(format!(
            "{} does not contain the expected python/bin/python3 runtime",
            archive.display()
        ));
    }
    Ok(src)
}

impl Manager {
    fn no_base_error(&self, failures: &[String]) -> String {
        let why = if failures.is_empty() {
            "no Python 3.10+ interpreter with venv, ensurepip and ssl was found".to_string()
        } else {
            failures.join("; ")
        };
        format!(
            "no usable Python runtime is available for the launcher's dependencies: {why}. \
             Recovery: check the network connection and that the engine folder is present, then press Decode main \
             module again or run EmblemWeave --provision-zbic. Details: {}",
            self.log_file().display()
        )
    }

    fn carried_python_cmd(&self) -> Option<PythonCmd> {
        let root = self.engine_root.as_ref()?;
        let candidates = [
            crate::portable::bin_dir_for(root).join("python.exe"),
            root.join("tools").join("bin").join("python.exe"),
        ];
        candidates
            .into_iter()
            .find(|path| path.is_file())
            .map(|path| PythonCmd {
                program: path,
                leading: Vec::new(),
                origin: "carried Python 3.12.8".into(),
            })
    }

    fn find_base(
        &self,
        progress: &mut dyn FnMut(f32, String),
        log: &mut dyn FnMut(&str),
        canceled: &dyn Fn() -> bool,
        fetch: &mut Fetcher,
    ) -> Result<PyBase, String> {
        #[cfg(not(target_os = "linux"))]
        let _ = fetch;
        let mut failures: Vec<String> = Vec::new();
        if let Some(forced) = &self.forced_base {
            if let Some(path) = forced {
                let cmd = PythonCmd {
                    program: path.clone(),
                    leading: Vec::new(),
                    origin: "configured Python".into(),
                };
                if let Some(base) = try_base_candidates(vec![cmd], &mut failures, log) {
                    return Ok(base);
                }
            }
            return Err(self.no_base_error(&failures));
        }
        #[cfg(windows)]
        {
            if let Some(cmd) = self.carried_python_cmd() {
                if let Some(base) = try_base_candidates(vec![cmd], &mut failures, log) {
                    return Ok(base);
                }
            }
            if let Some(base) = try_base_candidates(system_candidates(), &mut failures, log) {
                return Ok(base);
            }
            if self.allow_runtime_download && !canceled() {
                if let Some(piece) = crate::portable::piece("python") {
                    progress(
                        0.06,
                        "Downloading the carried Python 3.12.8 runtime…".into(),
                    );
                    log("the carried Python is missing; fetching the pinned Python 3.12.8 package");
                    let progress_cell = std::cell::RefCell::new(&mut *progress);
                    let piece_progress = |f: f32, line: String| {
                        (progress_cell.borrow_mut())(0.06 + f * 0.35, line);
                    };
                    let outcome = crate::portable::ensure_piece(piece, &piece_progress, canceled);
                    match outcome {
                        Ok(()) => {
                            if let Some(cmd) = self.carried_python_cmd() {
                                if let Some(base) =
                                    try_base_candidates(vec![cmd], &mut failures, log)
                                {
                                    return Ok(base);
                                }
                            } else {
                                failures.push(
                                    "the carried Python was installed but tools/bin/python.exe is missing"
                                        .into(),
                                );
                            }
                        }
                        Err(e) if e == "canceled" => return Err("Canceled.".into()),
                        Err(e) => {
                            log(&format!("could not fetch the carried Python: {e}"));
                            failures.push(format!("carried Python 3.12.8: {e}"));
                        }
                    }
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            if let Some(base) = try_base_candidates(system_candidates(), &mut failures, log) {
                return Ok(base);
            }
            let runtime_python = runtime_python_path(&self.runtime_dir());
            if runtime_python.is_file() {
                let cmd = PythonCmd {
                    program: runtime_python,
                    leading: Vec::new(),
                    origin: "launcher-managed Python runtime".into(),
                };
                if let Some(base) = try_base_candidates(vec![cmd], &mut failures, log) {
                    return Ok(base);
                }
            }
            if self.allow_runtime_download && !canceled() {
                progress(
                    0.06,
                    "Downloading the launcher-managed Python runtime…".into(),
                );
                match self.ensure_standalone_runtime(progress, log, canceled, fetch) {
                    Ok(base) => return Ok(base),
                    Err(e) if e == "Canceled." => return Err(e),
                    Err(e) => {
                        log(&format!(
                            "could not install the launcher-managed Python runtime: {e}"
                        ));
                        failures.push(format!("launcher-managed Python runtime: {e}"));
                    }
                }
            }
        }
        if canceled() {
            return Err("Canceled.".into());
        }
        Err(self.no_base_error(&failures))
    }

    #[cfg(target_os = "linux")]
    fn ensure_standalone_runtime(
        &self,
        progress: &mut dyn FnMut(f32, String),
        log: &mut dyn FnMut(&str),
        canceled: &dyn Fn() -> bool,
        fetch: &mut Fetcher,
    ) -> Result<PyBase, String> {
        let pin = standalone_python_pin().ok_or_else(|| {
            format!(
                "no launcher-managed Python {STANDALONE_PYTHON_VERSION} build is pinned for CPU architecture {}; \
                 install Python 3.10+ with venv and ensurepip",
                std::env::consts::ARCH
            )
        })?;
        let tools = self.tools_dir();
        fs::create_dir_all(&tools).map_err(|e| format!("creating {}: {e}", tools.display()))?;
        let stamp = format!("{}-{}", std::process::id(), now_secs());
        let staging = tools.join(format!(".python-staging-{stamp}"));
        let backup = tools.join(format!(".python-old-{stamp}"));
        let target = self.runtime_dir();
        remove_path(&staging);
        let mut guard = CleanupDir::new(staging.clone());
        let artifact = Artifact {
            file: pin.file.to_string(),
            url: pin.url.to_string(),
            sha256: pin.sha256.to_string(),
            bytes: pin.bytes,
            cache_path: self.cache_dir().join("python").join(pin.file),
        };
        progress(
            0.08,
            format!("Downloading Python {STANDALONE_PYTHON_VERSION}…"),
        );
        let archive = download_verified(
            &artifact,
            &mut |f, m| progress(0.08 + f * 0.22, m),
            &mut *log,
            canceled,
            fetch,
        )?;
        progress(
            0.32,
            "Extracting the launcher-managed Python runtime…".into(),
        );
        log(&format!(
            "extracting {} into {}",
            archive.display(),
            staging.display()
        ));
        let unpack = staging.join("unpack");
        let src = unpack_standalone(&archive, &unpack)?;
        let had_old = install_staged_dir(&src, &target, &backup, log)?;
        let runtime_python = runtime_python_path(&target);
        let cmd = PythonCmd {
            program: runtime_python,
            leading: Vec::new(),
            origin: "launcher-managed Python runtime".into(),
        };
        let probed = probe_base(&cmd).and_then(|info| {
            validate_base(&info, &cmd)?;
            Ok(info)
        });
        let info = match probed {
            Ok(info) => info,
            Err(why) => {
                rollback_staged_dir(&target, &backup, had_old, log);
                return Err(format!(
                    "the extracted Python {STANDALONE_PYTHON_VERSION} runtime failed its health check: {why}"
                ));
            }
        };
        finish_staged_dir(&backup, had_old, log);
        self.record_install(
            "python-runtime",
            serde_json::json!({
                "version": STANDALONE_PYTHON_VERSION,
                "path": info.executable,
                "source": pin.url,
                "sha256": pin.sha256,
                "installed_at": now_secs(),
            }),
        );
        log(&format!(
            "installed launcher-managed Python {STANDALONE_PYTHON_VERSION} at {}",
            target.display()
        ));
        Ok(PyBase { cmd, info })
    }

    fn install_managed(
        &self,
        packages: &[Package],
        progress: &mut dyn FnMut(f32, String),
        log: &mut dyn FnMut(&str),
        canceled: &dyn Fn() -> bool,
        fetch: &mut Fetcher,
    ) -> Result<PathBuf, String> {
        let before = self.managed_report(packages);
        let verb = match before.state {
            EnvState::Missing => "installing",
            EnvState::Outdated => "updating",
            EnvState::Incomplete => "repairing",
            EnvState::Ready => "checking",
        };
        log(&format!(
            "{verb} the launcher-managed environment at {} (current state: {}; {})",
            self.env_dir().display(),
            before.state.label(),
            before.detail
        ));
        progress(0.04, "Finding a Python runtime for the launcher…".into());
        let base = self.find_base(progress, log, canceled, fetch)?;
        if canceled() {
            return Err("Canceled.".into());
        }
        let tools = self.tools_dir();
        fs::create_dir_all(&tools).map_err(|e| format!("creating {}: {e}", tools.display()))?;
        let stamp = format!("{}-{}", std::process::id(), now_secs());
        let staging = tools.join(format!(".pyenv-staging-{stamp}"));
        let backup = tools.join(format!(".pyenv-old-{stamp}"));
        remove_path(&staging);
        let mut guard = CleanupDir::new(staging.clone());
        progress(0.45, "Creating the launcher's Python environment…".into());
        log(&format!(
            "python venv: {} -m venv {}",
            base.cmd.display(),
            staging.display()
        ));
        let mut venv_cmd = Command::new(&base.cmd.program);
        venv_cmd
            .args(&base.cmd.leading)
            .args(["-m", "venv"])
            .arg(&staging);
        prepare_python_env(&mut venv_cmd, false);
        let out = run_cmd(&mut venv_cmd, Duration::from_secs(180), canceled);
        log_output(log, "python venv", &out);
        if out.canceled {
            return Err("Canceled.".into());
        }
        if !out.success {
            return Err(format!(
                "Python {} could not create the launcher's virtual environment: {}",
                base.info.version_text,
                out.tail(4)
            ));
        }
        let staged_python = venv_python(&staging);
        if !staged_python.is_file() {
            return Err(format!(
                "Python's venv command finished without producing {}",
                staged_python.display()
            ));
        }
        let pip_ok = run_pip_args(&staged_python, &["--version".to_string()], canceled);
        if !pip_ok.success {
            log("pip is missing in the new environment; trying ensurepip");
            progress(0.5, "Preparing pip in the new environment…".into());
            let mut cmd = Command::new(&staged_python);
            cmd.args(["-I", "-m", "ensurepip", "--upgrade"]);
            prepare_python_env(&mut cmd, true);
            let out = run_cmd(&mut cmd, Duration::from_secs(120), canceled);
            log_output(log, "ensurepip", &out);
            if out.canceled {
                return Err("Canceled.".into());
            }
            if !out.success {
                return Err(format!(
                    "the new Python environment has no pip and ensurepip failed: {}",
                    out.tail(4)
                ));
            }
        }
        let source = self.install_packages(
            packages,
            &base,
            &staged_python,
            progress,
            log,
            canceled,
            fetch,
        )?;
        if canceled() {
            return Err("Canceled.".into());
        }
        progress(0.9, "Verifying the new Python environment…".into());
        let report = check_env(&staged_python, packages);
        if report.state != EnvState::Ready || !report.is_venv {
            return Err(format!(
                "the new Python environment failed verification: {}{}; the previous environment was kept",
                report.detail,
                if report.state == EnvState::Ready && !report.is_venv {
                    " (it is not a virtual environment)"
                } else {
                    ""
                }
            ));
        }
        log(&format!("staged environment verified: {}", report.detail));
        progress(0.94, "Installing the verified Python environment…".into());
        let target = self.env_dir();
        let had_old = install_staged_dir(&staging, &target, &backup, log)?;
        guard.keep();
        let final_python = self.env_python();
        let final_report = check_env(&final_python, packages);
        if final_report.state != EnvState::Ready || !final_report.is_venv {
            rollback_staged_dir(&target, &backup, had_old, log);
            return Err(format!(
                "the installed Python environment failed its final health check: {}; the previous environment was restored",
                final_report.detail
            ));
        }
        finish_staged_dir(&backup, had_old, log);
        self.record_install(
            "python-env",
            serde_json::json!({
                "packages": final_report.versions,
                "python": final_python,
                "base": format!("Python {} at {} ({})", base.info.version_text, base.cmd.display(), base.cmd.origin),
                "source": source,
                "installed_at": now_secs(),
            }),
        );
        log(&format!(
            "installed verified {} in {} ({source})",
            packages_line(packages),
            self.env_dir().display()
        ));
        Ok(final_python)
    }

    fn install_packages(
        &self,
        packages: &[Package],
        base: &PyBase,
        python: &Path,
        progress: &mut dyn FnMut(f32, String),
        log: &mut dyn FnMut(&str),
        canceled: &dyn Fn() -> bool,
        fetch: &mut Fetcher,
    ) -> Result<String, String> {
        if let Some(wheels) = self
            .engine_root
            .as_ref()
            .map(|r| r.join("wheels"))
            .filter(|d| d.is_dir())
        {
            let has_wheel = fs::read_dir(&wheels)
                .map(|entries| {
                    entries
                        .flatten()
                        .any(|e| e.file_name().to_string_lossy().ends_with(".whl"))
                })
                .unwrap_or(false);
            if has_wheel {
                progress(0.54, "Checking the packaged Python wheels…".into());
                match verify_wheels_dir(&wheels) {
                    Ok(count) => {
                        log(&format!(
                            "bundled wheels: {count} file(s) verified against SHA256SUMS in {}",
                            wheels.display()
                        ));
                        progress(
                            0.58,
                            "Installing Python packages from the packaged wheels…".into(),
                        );
                        let reqs: Vec<String> = packages
                            .iter()
                            .map(|p| format!("{}>={}", p.name, p.version))
                            .collect();
                        let mut args: Vec<String> =
                            ["-m", "pip", "install", "--no-index", "--find-links"]
                                .iter()
                                .map(|s| s.to_string())
                                .collect();
                        args.push(wheels.display().to_string());
                        args.extend(
                            [
                                "--only-binary=:all:",
                                "--no-input",
                                "--disable-pip-version-check",
                            ]
                            .iter()
                            .map(|s| s.to_string()),
                        );
                        args.extend(reqs.iter().cloned());
                        log(&format!(
                            "pip install (bundled wheels): {} -m pip install --no-index --find-links {} --only-binary=:all: {}",
                            python.display(),
                            wheels.display(),
                            reqs.join(" ")
                        ));
                        let out = run_pip_args(python, &args, canceled);
                        log_output(log, "pip install bundled", &out);
                        if out.canceled {
                            return Err("Canceled.".into());
                        }
                        if out.success {
                            return Ok(format!("bundled wheels ({count} files, SHA-256 verified)"));
                        }
                        log(&format!(
                            "the packaged wheels did not install ({}); using verified downloads instead",
                            out.tail(3)
                        ));
                    }
                    Err(why) => {
                        return Err(format!(
                            "the packaged Python wheels failed integrity verification and were not used: {why}"
                        ));
                    }
                }
            }
        }
        let mut sources: Vec<String> = Vec::new();
        let mut pypi: Vec<String> = Vec::new();
        let platform = host_wheel_platform();
        if packages.iter().any(|p| p.name == "zbic") {
            let pin = platform.and_then(|plat| wheel_pin(&base.info.version_text, plat));
            if let Some(pin) = pin {
                let artifact = Artifact {
                    file: pin.file.to_string(),
                    url: pin.url.to_string(),
                    sha256: pin.sha256.to_string(),
                    bytes: pin.bytes,
                    cache_path: self.cache_dir().join("wheels").join(pin.file),
                };
                progress(
                    0.55,
                    format!("Getting the verified ZBIC decoder {}…", pin.file),
                );
                let wheel = download_verified(
                    &artifact,
                    &mut |f, m| progress(0.55 + f * 0.2, m),
                    &mut *log,
                    canceled,
                    fetch,
                )?;
                progress(0.78, "Installing the verified ZBIC decoder…".into());
                let mut args: Vec<String> = [
                    "-m",
                    "pip",
                    "install",
                    "--no-index",
                    "--no-deps",
                    "--no-input",
                    "--disable-pip-version-check",
                ]
                .iter()
                .map(|s| s.to_string())
                .collect();
                args.push(wheel.display().to_string());
                log(&format!(
                    "pip install (verified zbic wheel): {} -m pip install --no-index --no-deps {}",
                    python.display(),
                    wheel.display()
                ));
                let out = run_pip_args(python, &args, canceled);
                log_output(log, "pip install zbic wheel", &out);
                if out.canceled {
                    return Err("Canceled.".into());
                }
                if !out.success {
                    return Err(format!(
                        "pip could not install the verified ZBIC wheel {}: {}",
                        wheel.display(),
                        out.tail(5)
                    ));
                }
                sources.push(format!(
                    "verified zbic wheel {} from files.pythonhosted.org (SHA-256 {})",
                    pin.file, pin.sha256
                ));
            } else {
                log(&format!(
                    "no pinned zbic wheel is listed for Python {} on {}; pip will use the package index over HTTPS",
                    base.info.version_text,
                    platform.unwrap_or("this platform")
                ));
                pypi.push(format!("zbic=={ZBIC_VERSION}"));
            }
        }
        for p in packages {
            if p.name != "zbic" {
                pypi.push(format!("{}=={}", p.name, p.version));
            }
        }
        if !pypi.is_empty() {
            progress(
                0.8,
                "Installing Python packages from PyPI over HTTPS…".into(),
            );
            let mut args: Vec<String> = [
                "-m",
                "pip",
                "install",
                "--only-binary=:all:",
                "--no-input",
                "--disable-pip-version-check",
                "--retries",
                "3",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            args.extend(pypi.iter().cloned());
            log(&format!(
                "pip install (PyPI over HTTPS): {} -m pip install --only-binary=:all: {}",
                python.display(),
                pypi.join(" ")
            ));
            let out = run_pip_args(python, &args, canceled);
            log_output(log, "pip install index", &out);
            if out.canceled {
                return Err("Canceled.".into());
            }
            if !out.success {
                return Err(format!(
                    "pip could not install {} from PyPI over HTTPS: {}. Check the network connection or the package's verified wheels, then try again.",
                    pypi.join(", "),
                    out.tail(5)
                ));
            }
            sources.push("PyPI over HTTPS (TLS; pip verifies package hashes)".into());
        }
        if sources.is_empty() {
            return Err("no Python package source was available".into());
        }
        sources.sort();
        Ok(sources.join("; "))
    }

    fn record_install(&self, id: &str, value: serde_json::Value) {
        let path = self.record_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut doc: serde_json::Map<String, serde_json::Value> = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        doc.insert(id.to_string(), value);
        if let Ok(text) = serde_json::to_string_pretty(&serde_json::Value::Object(doc)) {
            let _ = fs::write(&path, text + "\n");
        }
    }
}

#[derive(Debug, Clone)]
struct Artifact {
    file: String,
    url: String,
    sha256: String,
    bytes: u64,
    cache_path: PathBuf,
}

fn run_pip_args(python: &Path, args: &[String], canceled: &dyn Fn() -> bool) -> CmdOut {
    let mut cmd = Command::new(python);
    cmd.arg("-I").args(args);
    prepare_python_env(&mut cmd, true);
    run_cmd(&mut cmd, Duration::from_secs(900), canceled)
}

fn curl_fetch(
    part: &Path,
    url: &str,
    bytes: u64,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
    canceled: &dyn Fn() -> bool,
) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err(format!("refusing a non-HTTPS download address: {url}"));
    }
    if let Some(parent) = part.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    let resumed = fs::metadata(part).map(|m| m.len() > 0).unwrap_or(false);
    let mut run = |resume: bool| -> Result<(), String> {
        let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
        let mut cmd = Command::new(curl);
        cmd.args([
            "-sSfL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--retry",
            "3",
            "--max-time",
            "900",
            "-A",
            concat!("EmblemWeave/", env!("CARGO_PKG_VERSION")),
        ]);
        if resume {
            cmd.arg("-C").arg("-");
        }
        cmd.arg("-o").arg(part).arg(url);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("could not start curl (install curl or check PATH): {e}"))?;
        let mut last_report = u64::MAX;
        loop {
            if canceled() {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Canceled.".into());
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        return Ok(());
                    }
                    let mut err = String::new();
                    if let Some(mut stderr) = child.stderr.take() {
                        let _ = stderr.read_to_string(&mut err);
                    }
                    return Err(format!(
                        "curl exited with {}: {}",
                        status
                            .code()
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "signal".into()),
                        err.trim()
                    ));
                }
                Ok(None) => {
                    let done = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
                    if done != last_report {
                        last_report = done;
                        on_progress(done, if bytes > 0 { Some(bytes) } else { None });
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
                Err(e) => {
                    let _ = child.kill();
                    return Err(format!("waiting for curl: {e}"));
                }
            }
        }
    };
    match run(resumed) {
        Ok(()) => Ok(()),
        Err(e)
            if resumed
                && [
                    "curl exited with 22",
                    "curl exited with 33",
                    "curl exited with 36",
                    "curl exited with 416",
                ]
                .iter()
                .any(|code| e.contains(code)) =>
        {
            let _ = fs::remove_file(part);
            run(false)
        }
        Err(e) => Err(e),
    }
}

fn download_verified(
    artifact: &Artifact,
    progress: &mut dyn FnMut(f32, String),
    log: &mut dyn FnMut(&str),
    canceled: &dyn Fn() -> bool,
    fetch: &mut Fetcher,
) -> Result<PathBuf, String> {
    let cache = &artifact.cache_path;
    if let Some(parent) = cache.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    if let Ok(meta) = fs::metadata(cache) {
        if meta.is_file() {
            let hash = sha256_file(cache)?;
            if hash.eq_ignore_ascii_case(&artifact.sha256)
                && (artifact.bytes == 0 || meta.len() == artifact.bytes)
            {
                log(&format!(
                    "cache hit: {} matches its pinned SHA-256 ({})",
                    artifact.file, artifact.sha256
                ));
                progress(1.0, format!("Using cached {}", artifact.file));
                return Ok(cache.clone());
            }
            log(&format!(
                "cached {} failed verification (size {}, SHA-256 {hash}); removing it",
                artifact.file,
                meta.len()
            ));
            let _ = fs::remove_file(cache);
        }
    }
    let file_name = cache
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download");
    let part = cache.with_file_name(format!("{file_name}.part"));
    log(&format!(
        "downloading {} from {} ({} bytes, SHA-256 {})",
        artifact.file, artifact.url, artifact.bytes, artifact.sha256
    ));
    let expected = artifact.bytes;
    let mut on_progress = |done: u64, reported_total: Option<u64>| {
        let target = reported_total.filter(|t| *t > 0).unwrap_or(expected).max(1);
        let frac = (done as f32 / target as f32).clamp(0.0, 0.99);
        progress(
            frac,
            format!(
                "Downloading {} — {:.1} of {:.1} MB",
                artifact.file,
                done as f64 / 1e6,
                target as f64 / 1e6
            ),
        );
    };
    if let Err(e) = fetch(
        &part,
        &artifact.url,
        artifact.bytes,
        &mut on_progress,
        canceled,
    ) {
        if e == "Canceled." {
            return Err("Canceled.".into());
        }
        log(&format!(
            "download of {} did not finish: {e}",
            artifact.file
        ));
        return Err(format!("downloading {}: {e}", artifact.file));
    }
    if canceled() {
        let _ = fs::remove_file(&part);
        return Err("Canceled.".into());
    }
    let meta = fs::metadata(&part).map_err(|e| {
        format!(
            "downloading {}: the download produced no file ({e})",
            artifact.file
        )
    })?;
    if artifact.bytes > 0 && meta.len() != artifact.bytes {
        let got = meta.len();
        let _ = fs::remove_file(&part);
        return Err(format!(
            "{} did not match its published size: expected {} bytes, got {got} bytes. The download was incomplete or replaced; it was not installed.",
            artifact.file, artifact.bytes
        ));
    }
    let got = sha256_file(&part)?;
    if !got.eq_ignore_ascii_case(&artifact.sha256) {
        let _ = fs::remove_file(&part);
        return Err(format!(
            "{} failed SHA-256 verification: expected {}, got {got}. The download was damaged or replaced; it was not installed.",
            artifact.file, artifact.sha256
        ));
    }
    let _ = fs::remove_file(cache);
    fs::rename(&part, cache).map_err(|e| {
        format!(
            "storing verified {} at {}: {e}",
            artifact.file,
            cache.display()
        )
    })?;
    log(&format!(
        "verified {} (SHA-256 {}) and cached it at {}",
        artifact.file,
        artifact.sha256,
        cache.display()
    ));
    progress(1.0, format!("Downloaded and verified {}", artifact.file));
    Ok(cache.clone())
}

/// Verify every wheel in a package's wheels folder against its `SHA256SUMS`. A missing or mismatched hash stops the
/// bundled install; an unlisted wheel is refused too, so a partial sums file cannot turn checking off for one file.
fn verify_wheels_dir(wheels: &Path) -> Result<usize, String> {
    let sums_path = wheels.join("SHA256SUMS");
    let text = fs::read_to_string(&sums_path)
        .map_err(|e| format!("{} has no readable SHA256SUMS ({e})", wheels.display()))?;
    let mut listed: Vec<(String, String)> = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(name)) = (parts.next(), parts.next()) else {
            return Err(format!("SHA256SUMS line {} is malformed", index + 1));
        };
        if parts.next().is_some() {
            return Err(format!("SHA256SUMS line {} is malformed", index + 1));
        }
        let name = name.trim_start_matches('*');
        if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!(
                "SHA256SUMS line {} has an invalid SHA-256",
                index + 1
            ));
        }
        if Path::new(name).file_name().and_then(|x| x.to_str()) != Some(name)
            || name == "."
            || name == ".."
        {
            return Err(format!(
                "SHA256SUMS line {} names an unsafe file: {name}",
                index + 1
            ));
        }
        listed.push((name.to_string(), hash.to_ascii_lowercase()));
    }
    let mut wheels_found: Vec<(String, PathBuf)> = Vec::new();
    for entry in fs::read_dir(wheels).map_err(|e| format!("reading {}: {e}", wheels.display()))? {
        let entry = entry.map_err(|e| format!("reading {}: {e}", wheels.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".whl") {
            wheels_found.push((name, entry.path()));
        }
    }
    if wheels_found.is_empty() {
        return Err(format!("{} has no .whl files", wheels.display()));
    }
    for (name, _) in &listed {
        if name.ends_with(".whl") && !wheels_found.iter().any(|(f, _)| f == name) {
            return Err(format!(
                "{name} is listed in SHA256SUMS but missing from {}",
                wheels.display()
            ));
        }
    }
    for (name, path) in &wheels_found {
        let Some((_, expected)) = listed.iter().find(|(f, _)| f == name) else {
            return Err(format!(
                "{name} is not listed in SHA256SUMS; refusing to install unverified bundled packages"
            ));
        };
        let got = sha256_file(path)?;
        if &got != expected {
            return Err(format!(
                "{name} failed SHA-256 verification against SHA256SUMS: expected {expected}, got {got}"
            ));
        }
    }
    Ok(wheels_found.len())
}

fn install_staged_dir(
    staging: &Path,
    target: &Path,
    backup: &Path,
    log: &mut dyn FnMut(&str),
) -> Result<bool, String> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    let had_old = path_exists(target);
    if had_old {
        remove_path(backup);
        fs::rename(target, backup).map_err(|e| {
            format!(
                "could not move the existing copy {} aside: {e}",
                target.display()
            )
        })?;
    }
    if let Err(e) = fs::rename(staging, target) {
        if had_old {
            let _ = fs::rename(backup, target);
        }
        return Err(format!(
            "could not put the new copy at {}: {e}; the previous copy was kept",
            target.display()
        ));
    }
    if had_old {
        log(&format!(
            "swapped the staged copy into {}; the previous copy is kept at {} until verification finishes",
            target.display(),
            backup.display()
        ));
    }
    Ok(had_old)
}

fn rollback_staged_dir(target: &Path, backup: &Path, had_old: bool, log: &mut dyn FnMut(&str)) {
    remove_path(target);
    if had_old && path_exists(backup) {
        match fs::rename(backup, target) {
            Ok(()) => log(&format!(
                "restored the previous copy at {}",
                target.display()
            )),
            Err(e) => log(&format!(
                "could not restore the previous copy from {}: {e}",
                backup.display()
            )),
        }
    }
}

fn finish_staged_dir(backup: &Path, had_old: bool, log: &mut dyn FnMut(&str)) {
    if had_old && path_exists(backup) {
        if let Err(e) = fs::remove_dir_all(backup) {
            log(&format!(
                "the previous copy could not be removed from {}: {e}",
                backup.display()
            ));
        }
    }
}

/// Ensure a package set for a background job, reporting progress and log lines through `Ctx`.
pub fn ensure_packages_for_ctx(
    ctx: &crate::jobs::Ctx,
    engine_root: Option<PathBuf>,
    packages: &[Package],
) -> Result<PathBuf, String> {
    let data = crate::config::Config::dir().ok_or(crate::platform::NO_DATA_DIR)?;
    let manager = Manager::new(data, engine_root);
    let mut last = String::new();
    let mut progress = |f: f32, line: String| {
        if line != last {
            ctx.log(line.clone());
            last = line.clone();
        }
        ctx.progress(f, line);
    };
    let mut log = |line: &str| ctx.log(line.to_string());
    let canceled = || ctx.canceled();
    manager.ensure_cancellable(packages, &mut progress, &mut log, &canceled)
}

/// The interpreter for the ZBIC decode bridge, provisioning the managed environment when needed.
pub fn ensure_decode_python(ctx: &crate::jobs::Ctx) -> Result<PathBuf, String> {
    ensure_packages_for_ctx(ctx, crate::engine::root(), DECODE_PACKAGES)
}

/// Ensure a package set synchronously without a job context (for preflight helpers that run outside a job).
pub fn ensure_packages_now(
    engine_root: Option<PathBuf>,
    packages: &[Package],
) -> Result<PathBuf, String> {
    let data = crate::config::Config::dir().ok_or(crate::platform::NO_DATA_DIR)?;
    let manager = Manager::new(data, engine_root);
    manager.ensure(packages, &mut |_, _| {}, &mut |_| {})
}

/// What the Windows Requirements row reports for `zbic`: `None` when nothing is installed yet, `Ok` when an
/// interpreter already passes the health check, and `Err` when an environment exists but is broken or outdated.
pub fn zbic_detect() -> Option<Result<(String, PathBuf), String>> {
    let manager = Manager::for_app().ok()?;
    if let Some((python, report)) = manager.locate(DECODE_PACKAGES) {
        return Some(Ok((versions_line(&report.versions), python)));
    }
    let report = manager.managed_report(DECODE_PACKAGES);
    if report.state != EnvState::Missing {
        return Some(Err(report.detail));
    }
    None
}

/// The package set the launcher needs ready on this platform: ZBIC on Windows, the full player set on Linux.
pub fn required_packages() -> &'static [Package] {
    if cfg!(target_os = "linux") {
        PLAYER_PACKAGES
    } else {
        DECODE_PACKAGES
    }
}

/// Human-readable diagnostics for `--provision-status` and support reports.
pub fn status_text() -> String {
    let Ok(manager) = Manager::for_app() else {
        return format!("dependency status: {}\n", crate::platform::NO_DATA_DIR);
    };
    let packages = required_packages();
    let report = manager.managed_report(packages);
    let located = manager.locate(packages);
    let mut out = String::new();
    out.push_str(&format!(
        "{}: {}\n",
        if cfg!(target_os = "linux") {
            "Launcher Python environment"
        } else {
            "ZBIC decoder"
        },
        match (&located, report.state) {
            (Some((python, found)), _) => format!(
                "ready at {} ({})",
                python.display(),
                versions_line(&found.versions)
            ),
            (None, EnvState::Missing) => "not provisioned yet".to_string(),
            (None, state) => format!("{}: {}", state.label(), report.detail),
        }
    ));
    out.push_str(&format!(
        "managed environment: {} ({})\n",
        manager.env_dir().display(),
        report.state.label()
    ));
    out.push_str(&format!(
        "managed packages: {}\n",
        if report.versions.is_empty() {
            "none".into()
        } else {
            versions_line(&report.versions)
        }
    ));
    out.push_str(&format!(
        "dependency log: {}\n",
        manager.log_file().display()
    ));
    out.push_str(&format!("record: {}\n", manager.record_path().display()));
    if let Ok(text) = fs::read_to_string(manager.record_path()) {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(record) = value.get("python-env") {
                out.push_str(&format!("last install record: {record}\n"));
            }
        }
    }
    out
}

/// Whether the launcher's required Python environment is ready, for `--provision-status`'s exit code.
pub fn status_ok() -> bool {
    Manager::for_app()
        .ok()
        .and_then(|m| m.locate(required_packages()))
        .is_some()
}

/// Ensure the launcher's required Python environment from a console (`--provision-zbic`).
pub fn cli_ensure_zbic() -> Result<String, String> {
    let manager = Manager::for_app()?;
    let mut last = String::new();
    let mut progress = |f: f32, line: String| {
        if line != last {
            println!("{:>3.0}% {line}", f * 100.0);
            last = line;
        }
    };
    let mut log = |_line: &str| {};
    let packages = required_packages();
    let python = manager.ensure(packages, &mut progress, &mut log)?;
    Ok(format!(
        "{} ready: {} (log: {})",
        if cfg!(target_os = "linux") {
            "Launcher Python environment"
        } else {
            "ZBIC decoder"
        },
        python.display(),
        manager.log_file().display()
    ))
}

static JOB: OnceLock<Mutex<JobStatus>> = OnceLock::new();
static RUNNING: AtomicBool = AtomicBool::new(false);

fn job_cell() -> &'static Mutex<JobStatus> {
    JOB.get_or_init(|| Mutex::new(JobStatus::default()))
}

fn update_job(change: impl FnOnce(&mut JobStatus)) {
    if let Ok(mut job) = job_cell().lock() {
        change(&mut job);
    }
}

/// The current or last background provisioning job, for the Requirements page.
pub fn job() -> JobStatus {
    job_cell().lock().map(|job| job.clone()).unwrap_or_default()
}

/// Start provisioning a package set on a background thread. Only one dependency operation runs at a time.
pub fn start_install(packages: &'static [Package]) -> Result<(), String> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("A dependency operation is already running.".into());
    }
    let manager = match Manager::for_app() {
        Ok(manager) => manager,
        Err(e) => {
            RUNNING.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    update_job(|job| {
        *job = JobStatus {
            running: true,
            line: "Preparing the dependency environment…".into(),
            ..Default::default()
        }
    });
    std::thread::spawn(move || {
        let mut progress = |f: f32, line: String| {
            update_job(|job| {
                job.fraction = f.clamp(0.0, 1.0);
                job.line = line.clone();
            });
        };
        let mut log = |_line: &str| {};
        let result = manager.ensure_cancellable(packages, &mut progress, &mut log, &|| false);
        let (ok, summary) = match &result {
            Ok(python) => (true, format!("Ready at {}", python.display())),
            Err(e) => (false, e.clone()),
        };
        RUNNING.store(false, Ordering::SeqCst);
        update_job(|job| {
            job.running = false;
            job.done = true;
            job.ok = ok;
            job.summary = summary;
            if ok {
                job.fraction = 1.0;
            }
        });
        crate::deps::warm();
    });
    Ok(())
}

#[cfg(windows)]
fn start_python_base() -> Result<(), String> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("A dependency operation is already running.".into());
    }
    let manager = match Manager::for_app() {
        Ok(manager) => manager,
        Err(e) => {
            RUNNING.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    update_job(|job| {
        *job = JobStatus {
            running: true,
            line: "Preparing the carried Python…".into(),
            ..Default::default()
        }
    });
    std::thread::spawn(move || {
        let Some(piece) = crate::portable::piece("python") else {
            RUNNING.store(false, Ordering::SeqCst);
            update_job(|job| {
                job.running = false;
                job.done = true;
                job.ok = false;
                job.summary = "the carried Python piece is not listed".into();
            });
            return;
        };
        let result = crate::portable::ensure_piece(
            piece,
            &|f, line| {
                manager.log_line(&line);
                update_job(|job| {
                    job.fraction = f.clamp(0.0, 1.0);
                    job.line = line.clone();
                });
            },
            &|| false,
        );
        let (ok, summary) = match &result {
            Ok(()) => (
                true,
                format!(
                    "Python {} is carried in {}",
                    piece.version,
                    crate::portable::bin_dir()
                        .map(|d| d.display().to_string())
                        .unwrap_or_default()
                ),
            ),
            Err(e) => (false, e.clone()),
        };
        manager.log_line(&format!(
            "carried Python provisioning {}: {summary}",
            if ok { "finished" } else { "failed" }
        ));
        RUNNING.store(false, Ordering::SeqCst);
        update_job(|job| {
            job.running = false;
            job.done = true;
            job.ok = ok;
            job.summary = summary;
            if ok {
                job.fraction = 1.0;
            }
        });
        crate::deps::warm();
    });
    Ok(())
}

/// Start the background install for a dependency row the launcher provisions itself (`python` or `zbic`).
pub fn start_install_for(key: &str) -> Result<(), String> {
    match key {
        "zbic" => start_install(DECODE_PACKAGES),
        "python" => {
            #[cfg(windows)]
            {
                start_python_base()
            }
            #[cfg(not(windows))]
            {
                start_install(PLAYER_PACKAGES)
            }
        }
        other => Err(format!("unknown dependency {other}")),
    }
}

/// Check and provision the required environment in the background once per process, after the GUI starts. On
/// Windows this is the decoder's `zbic`; on Linux it is the full set the shader tools and lifter need. Nothing is
/// downloaded when an existing environment already passes the health check.
pub fn auto_start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let Ok(manager) = Manager::for_app() else {
        return;
    };
    let packages = required_packages();
    if manager.locate(packages).is_some() {
        manager.log_line(&format!(
            "dependency check: existing verified environment is ready for {}",
            packages_line(packages)
        ));
        return;
    }
    if let Err(e) = start_install(packages) {
        manager.log_line(&format!(
            "automatic dependency provisioning was not started: {e}"
        ));
    }
}

#[cfg(test)]
mod tests;
