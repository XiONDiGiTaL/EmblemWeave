//! `.nup` game containers: a whole title (ExeFS, RomFS, metadata) in one file,
//! nothing encrypted, each file stored as-is or as one zstd frame.
//!
//! Layout, little endian:
//!
//! * Superblock (0x80 bytes): `"NUP\x01"`, u16 header size (0x80), u16 version
//!   (1), u64 TOC offset, u64 TOC size, SHA-256 of the TOC, u64 data offset,
//!   u64 file size, u32 package count, u32 zero, a 16-byte id, 32 zero bytes.
//! * TOC: `"TOC\x01"`, u32 packages, u64 directories, u64 files, u64 name-pool
//!   offset (relative to the TOC), u64 pool length, u64 zero; then
//!   * packages, 0x40 bytes each: u64 title id, u32 root, ExeFS and RomFS
//!     directory indices, u32 version, u8 kind (0 base, 1 update, 2 add-on),
//!     u8 flags, u16, u32, u64 metadata offset, u32 metadata length, 20 bytes;
//!   * directories, 0x18 bytes each: u32 name offset, u32 name length, u32
//!     first child, u32 child count, u64;
//!   * files, 0x50 bytes each: u32 name offset, u32 name length, u64 size,
//!     u64 data offset (from the start of the file), u64 stored size, SHA-256
//!     of the file's bytes, u8 codec (0 stored, 1 one zstd frame), padding;
//!   * children, u32 each: an index below the directory count is a
//!     directory, otherwise the file `index - directories`;
//!   * the name pool.
//!
//! The reader only ever reads the user's file.

use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const SUPER_SIZE: usize = 0x80;
const TOC_HEAD: usize = 0x30;
const PACKAGE_SIZE: usize = 0x40;
const DIR_SIZE: usize = 0x18;
const FILE_SIZE: usize = 0x50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageKind {
    Base,
    Update,
    AddOn,
    Other(u8),
}

#[derive(Debug, Clone)]
pub struct Package {
    pub title_id: u64,
    pub root: u32,
    pub exefs: u32,
    pub romfs: u32,
    pub version: u32,
    pub kind: PackageKind,
    pub meta_offset: u64,
    pub meta_len: u32,
}

/// Title metadata a package carries: tagged records (u32 tag, u32 length,
/// bytes). Tags seen: 1 NPDM, 3 icon (JPEG), 4 display version, 5 title name,
/// 6 publisher.
#[derive(Debug, Clone, Default)]
pub struct Metadata {
    pub records: Vec<(u32, Vec<u8>)>,
}

impl Metadata {
    fn text(&self, tag: u32) -> Option<String> {
        self.records.iter().find(|(t, _)| *t == tag).map(|(_, b)| {
            String::from_utf8_lossy(b)
                .trim_end_matches('\x00')
                .to_string()
        })
    }
    pub fn display_version(&self) -> Option<String> {
        self.text(4)
    }
    pub fn title(&self) -> Option<String> {
        self.text(5)
    }
    pub fn publisher(&self) -> Option<String> {
        self.text(6)
    }
    pub fn icon_jpeg(&self) -> Option<&[u8]> {
        self.records
            .iter()
            .find(|(t, _)| *t == 3)
            .map(|(_, b)| b.as_slice())
    }
}

#[derive(Debug, Clone)]
pub struct Directory {
    pub name: String,
    pub children: Vec<Node>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Node {
    Dir(u32),
    File(u32),
}

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub name: String,
    pub size: u64,
    pub offset: u64,
    pub stored: u64,
    pub sha256: [u8; 32],
    pub compressed: bool,
}

/// An opened `.nup` container.
#[derive(Debug)]
pub struct Nup {
    pub path: PathBuf,
    pub size: u64,
    pub packages: Vec<Package>,
    pub dirs: Vec<Directory>,
    pub files: Vec<FileEntry>,
    /// The verified SHA-256 of the table of contents.
    pub toc_sha256: [u8; 32],
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(b[o..o + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

impl Nup {
    /// Whether `path` starts with the `.nup` magic.
    pub fn is_nup(path: &Path) -> bool {
        let mut m = [0u8; 4];
        File::open(path)
            .and_then(|mut f| f.read_exact(&mut m))
            .is_ok()
            && &m == b"NUP\x01"
    }

    pub fn open(path: &Path) -> Result<Nup> {
        let mut f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let size = f.metadata()?.len();
        let mut head = [0u8; SUPER_SIZE];
        f.read_exact(&mut head)
            .context("reading the .nup superblock")?;
        ensure!(
            &head[0..4] == b"NUP\x01",
            "{} is not a .nup container",
            path.display()
        );
        ensure!(
            u16_at(&head, 4) as usize == SUPER_SIZE && u16_at(&head, 6) == 1,
            "unsupported .nup header"
        );
        let (toc_off, toc_size) = (u64_at(&head, 8), u64_at(&head, 16));
        let declared = u64_at(&head, 0x40);
        ensure!(
            declared == size,
            "the .nup declares {declared} bytes but the file has {size}: it is incomplete"
        );
        // Every offset in a container the launcher did not write is untrusted. Checked arithmetic here keeps a damaged table
        // (or one a fuzzer mutated) an error instead of a panic: the reader only ever reads the user's file.
        ensure!(
            toc_size >= TOC_HEAD as u64 && toc_size < (1 << 31),
            "the .nup table of contents is out of range"
        );
        ensure!(
            toc_off.checked_add(toc_size).is_some_and(|end| end <= size),
            "the .nup table of contents is out of range"
        );

        let mut toc = vec![0u8; toc_size as usize];
        f.seek(SeekFrom::Start(toc_off))?;
        f.read_exact(&mut toc)
            .context("reading the .nup table of contents")?;
        let digest: [u8; 32] = Sha256::digest(&toc).into();
        ensure!(
            digest == head[24..56],
            "the .nup table of contents does not match its SHA-256: the file is damaged"
        );

        ensure!(
            &toc[0..4] == b"TOC\x01",
            "the .nup table of contents has no TOC header"
        );
        let n_pkg = u32_at(&toc, 4) as usize;
        let n_dir = usize::try_from(u64_at(&toc, 8)).unwrap_or(usize::MAX);
        let n_file = usize::try_from(u64_at(&toc, 16)).unwrap_or(usize::MAX);
        let (pool_off, pool_len) = (
            usize::try_from(u64_at(&toc, 24)).unwrap_or(usize::MAX),
            usize::try_from(u64_at(&toc, 32)).unwrap_or(usize::MAX),
        );
        let pkg_at = TOC_HEAD;
        let dir_at = n_pkg
            .checked_mul(PACKAGE_SIZE)
            .and_then(|n| pkg_at.checked_add(n))
            .ok_or_else(|| anyhow::anyhow!("the .nup table of contents is inconsistent"))?;
        let file_at = n_dir
            .checked_mul(DIR_SIZE)
            .and_then(|n| dir_at.checked_add(n))
            .ok_or_else(|| anyhow::anyhow!("the .nup table of contents is inconsistent"))?;
        let child_at = n_file
            .checked_mul(FILE_SIZE)
            .and_then(|n| file_at.checked_add(n))
            .ok_or_else(|| anyhow::anyhow!("the .nup table of contents is inconsistent"))?;
        let pool_end = pool_off
            .checked_add(pool_len)
            .ok_or_else(|| anyhow::anyhow!("the .nup table of contents is inconsistent"))?;
        ensure!(
            pool_end <= toc.len() && child_at <= pool_off,
            "the .nup table of contents is inconsistent"
        );
        let pool = &toc[pool_off..pool_end];
        let name = |off: u32, len: u32| -> Result<String> {
            let (o, l) = (off as usize, len as usize);
            ensure!(
                o.checked_add(l).is_some_and(|end| end <= pool.len()),
                "a .nup name is outside the name pool"
            );
            Ok(String::from_utf8_lossy(&pool[o..o + l]).into_owned())
        };

        let packages = (0..n_pkg)
            .map(|i| {
                let p = &toc[pkg_at + i * PACKAGE_SIZE..];
                Package {
                    title_id: u64_at(p, 0),
                    root: u32_at(p, 8),
                    exefs: u32_at(p, 12),
                    romfs: u32_at(p, 16),
                    version: u32_at(p, 20),
                    kind: match p[24] {
                        0 => PackageKind::Base,
                        1 => PackageKind::Update,
                        2 => PackageKind::AddOn,
                        k => PackageKind::Other(k),
                    },
                    meta_offset: u64_at(p, 32),
                    meta_len: u32_at(p, 40),
                }
            })
            .collect();

        let children_len = (pool_off - child_at) / 4;
        let child = |i: usize| -> Result<Node> {
            ensure!(
                i < children_len,
                "a .nup directory lists a child outside the table"
            );
            let v = u32_at(&toc, child_at + i * 4) as usize;
            Ok(if v < n_dir {
                Node::Dir(v as u32)
            } else {
                Node::File((v - n_dir) as u32)
            })
        };
        let mut dirs = Vec::with_capacity(n_dir);
        for i in 0..n_dir {
            let d = &toc[dir_at + i * DIR_SIZE..];
            let (first, count) = (u32_at(d, 8) as usize, u32_at(d, 12) as usize);
            let end = first
                .checked_add(count)
                .ok_or_else(|| anyhow::anyhow!("a .nup directory's children run past the table"))?;
            let children = (first..end).map(child).collect::<Result<Vec<_>>>()?;
            dirs.push(Directory {
                name: name(u32_at(d, 0), u32_at(d, 4))?,
                children,
            });
        }
        let mut files = Vec::with_capacity(n_file);
        for i in 0..n_file {
            let e = &toc[file_at + i * FILE_SIZE..];
            let entry = FileEntry {
                name: name(u32_at(e, 0), u32_at(e, 4))?,
                size: u64_at(e, 8),
                offset: u64_at(e, 16),
                stored: u64_at(e, 24),
                sha256: e[32..64].try_into().unwrap(),
                compressed: match e[64] {
                    0 => false,
                    1 => true,
                    c => bail!("file {} uses an unknown .nup codec {c}", i),
                },
            };
            ensure!(
                entry
                    .offset
                    .checked_add(entry.stored)
                    .is_some_and(|end| end <= size),
                "a .nup file's data is outside the container"
            );
            files.push(entry);
        }
        for d in &dirs {
            for c in &d.children {
                match *c {
                    Node::Dir(i) => ensure!((i as usize) < dirs.len(), "bad .nup directory index"),
                    Node::File(i) => ensure!((i as usize) < files.len(), "bad .nup file index"),
                }
            }
        }
        // A folder that lists itself or an ancestor would make walk() loop forever, and a folder listed by two parents would make
        // walk() expand exponentially: validate the folder graph as a forest with a bounded depth once here.
        const MAX_DEPTH: usize = 64;
        let mut state = vec![0u8; dirs.len()];
        let mut stack: Vec<(usize, usize)> = Vec::new();
        for start in 0..dirs.len() {
            if state[start] != 0 {
                continue;
            }
            state[start] = 1;
            stack.push((start, 0));
            while !stack.is_empty() {
                let last = stack.len() - 1;
                let (dir, next) = stack[last];
                if next >= dirs[dir].children.len() {
                    state[dir] = 2;
                    stack.pop();
                    continue;
                }
                stack[last].1 = next + 1;
                if let Node::Dir(id) = dirs[dir].children[next] {
                    let id = id as usize;
                    if state[id] == 1 {
                        bail!("the .nup folder tree contains a cycle");
                    }
                    if state[id] == 2 {
                        bail!("the .nup folder tree references a folder more than once");
                    }
                    if stack.len() + 1 > MAX_DEPTH {
                        bail!("the .nup folder tree is nested too deeply");
                    }
                    state[id] = 1;
                    stack.push((id, 0));
                }
            }
        }
        Ok(Nup {
            path: path.to_path_buf(),
            size,
            packages,
            dirs,
            files,
            toc_sha256: digest,
        })
    }

    /// A fingerprint of the package contents. The TOC carries every file's
    /// size and SHA-256 and was verified against the header when the package
    /// was opened, so this changes when a package is replaced without reading
    /// its multi-gigabyte payloads again.
    pub fn fingerprint(&self) -> [u8; 32] {
        self.toc_sha256
    }

    /// The package holding the game program: an update when present (it
    /// carries the newest program and a full RomFS), else the base game.
    pub fn program_package(&self) -> Option<&Package> {
        self.packages
            .iter()
            .find(|p| p.kind == PackageKind::Update)
            .or_else(|| self.packages.iter().find(|p| p.kind == PackageKind::Base))
    }

    /// A package's title metadata.
    pub fn metadata(&self, pkg: &Package) -> Result<Metadata> {
        ensure!(
            pkg.meta_offset
                .checked_add(pkg.meta_len as u64)
                .is_some_and(|end| end <= self.size),
            "the .nup metadata is outside the container"
        );
        let mut f = File::open(&self.path)?;
        f.seek(SeekFrom::Start(pkg.meta_offset))?;
        let mut b = vec![0u8; pkg.meta_len as usize];
        f.read_exact(&mut b)?;
        let mut records = Vec::new();
        let mut at = 0usize;
        while at + 8 <= b.len() {
            let (tag, len) = (u32_at(&b, at), u32_at(&b, at + 4) as usize);
            let end = at
                .checked_add(8)
                .and_then(|n| n.checked_add(len))
                .ok_or_else(|| anyhow::anyhow!("a .nup metadata record runs past its end"))?;
            ensure!(end <= b.len(), "a .nup metadata record runs past its end");
            records.push((tag, b[at + 8..end].to_vec()));
            at = end;
        }
        Ok(Metadata { records })
    }

    /// Every file below directory `dir`, as (path relative to it, file index).
    pub fn walk(&self, dir: u32) -> Vec<(String, u32)> {
        let mut out = Vec::new();
        let mut stack = vec![(dir, String::new())];
        while let Some((d, prefix)) = stack.pop() {
            for c in &self.dirs[d as usize].children {
                match *c {
                    Node::Dir(i) => {
                        stack.push((i, format!("{prefix}{}/", self.dirs[i as usize].name)))
                    }
                    Node::File(i) => {
                        out.push((format!("{prefix}{}", self.files[i as usize].name), i))
                    }
                }
            }
        }
        out.sort();
        out
    }

    /// A map from relative path to file index for everything below `dir`.
    pub fn index(&self, dir: u32) -> HashMap<String, u32> {
        self.walk(dir).into_iter().collect()
    }

    /// The bytes of a file, decompressed and checked against its SHA-256.
    pub fn read(&self, file: u32) -> Result<Vec<u8>> {
        let e = &self.files[file as usize];
        let mut f = File::open(&self.path)?;
        f.seek(SeekFrom::Start(e.offset))?;
        let mut stored = vec![0u8; e.stored as usize];
        f.read_exact(&mut stored)?;
        let data = if e.compressed {
            let mut out = Vec::with_capacity(e.size as usize);
            ruzstd::decoding::StreamingDecoder::new(std::io::Cursor::new(&stored[..]))
                .map_err(|err| anyhow::anyhow!("{}: {err}", e.name))?
                .read_to_end(&mut out)
                .with_context(|| format!("decompressing {}", e.name))?;
            out
        } else {
            stored
        };
        ensure!(
            data.len() as u64 == e.size,
            "{} decoded to {} bytes, the .nup says {}",
            e.name,
            data.len(),
            e.size
        );
        let digest: [u8; 32] = Sha256::digest(&data).into();
        ensure!(
            digest == e.sha256,
            "{} does not match its SHA-256: the .nup is damaged",
            e.name
        );
        Ok(data)
    }
}
