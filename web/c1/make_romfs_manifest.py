#!/usr/bin/env python3
"""Build the web RomFS manifest from the user's local romfs dump folder.

The browser build cannot walk a 252k-file folder in Emscripten's in-memory VFS, so the PC build step
lists the local dump once and writes a compact binary manifest (relative paths + sizes). The runtime
(NX_GUEST_PAGED wasm build) loads the manifest, synthesises the same RomFS metadata tables as
fs_romfs.cpp does natively, and fetches file bytes on demand from the local agent (/__romfs/...).

Manifest format (little endian):
  magic "NXRM", u32 version=1, u32 n_dirs, u32 n_files
  n_dirs  entries sorted by image path (byte order): u32 parent_idx (0xFFFFFFFF for root),
          u32 path_len, path bytes (relative to the RomFS root, "" for root)
  n_files entries sorted by image path (byte order): u32 parent_dir_idx, u64 size,
          u32 path_len, path bytes (relative to the RomFS root)

Usage: make_romfs_manifest.py <romfs-dir> <out.bin>
"""
import os
import pathlib
import struct
import sys
import time

K_NONE = 0xFFFFFFFF
K_MAX_NAME = 255
K_MAX_PATH = 0x300


def main():
    if len(sys.argv) < 3:
        print(__doc__)
        return 2
    root = pathlib.Path(sys.argv[1]).resolve()
    out = pathlib.Path(sys.argv[2])
    if not root.is_dir():
        print(f"romfs folder not found: {root}", file=sys.stderr)
        return 1
    t0 = time.time()
    # dirs: relpath (str, "") -> parent relpath (str or None), children relative names
    dirs = {"": None}
    files = []  # (relpath, size)
    # Iterative scan; names are taken as filesystem strings and encoded as UTF-8 (shortest byte form;
    # surrogateescape round-trips odd host names).
    stack = [""]
    while stack:
        rel = stack.pop()
        full = root if not rel else root / rel
        try:
            with os.scandir(full) as it:
                entries = list(it)
        except OSError as e:
            print(f"cannot list {full}: {e}", file=sys.stderr)
            return 1
        for e in entries:
            name = e.name
            nbytes = name.encode("utf-8", "surrogateescape")
            if not nbytes or len(nbytes) > K_MAX_NAME:
                print(f"name cannot be stored in a RomFS (1..255 UTF-8 bytes): {rel}/{name}", file=sys.stderr)
                return 1
            sub = f"{rel}/{name}" if rel else name
            pbytes = ("/" + sub).encode("utf-8", "surrogateescape")
            if len(pbytes) > K_MAX_PATH:
                print(f"path too long for a RomFS (0x300 bytes): /{sub}", file=sys.stderr)
                return 1
            if e.is_symlink():
                print(f"symbolic link cannot be described: /{sub}", file=sys.stderr)
                return 1
            if e.is_dir(follow_symlinks=False):
                dirs[sub] = rel
                stack.append(sub)
            elif e.is_file(follow_symlinks=False):
                try:
                    st = e.stat(follow_symlinks=False)
                except OSError as ex:
                    print(f"cannot stat /{sub}: {ex}", file=sys.stderr)
                    return 1
                files.append((sub, st.st_size))
            else:
                print(f"not a file or folder: /{sub}", file=sys.stderr)
                return 1
        if len(dirs) % 5000 == 0 and len(dirs) > 0:
            pass
    # Byte-order sort by image path ("/" + relpath; same order as relpath).
    dir_rel = sorted(dirs.keys(), key=lambda s: ("/" + s).encode("utf-8", "surrogateescape"))
    dir_idx = {r: i for i, r in enumerate(dir_rel)}
    files.sort(key=lambda t: ("/" + t[0]).encode("utf-8", "surrogateescape"))
    out.parent.mkdir(parents=True, exist_ok=True)
    tmp = out.with_suffix(out.suffix + ".tmp")
    with open(tmp, "wb") as f:
        f.write(b"NXRM")
        f.write(struct.pack("<III", 1, len(dir_rel), len(files)))
        for r in dir_rel:
            par = dirs[r]
            pi = K_NONE if par is None else dir_idx[par]
            pb = r.encode("utf-8", "surrogateescape")
            f.write(struct.pack("<II", pi, len(pb)))
            f.write(pb)
        for rel, size in files:
            parent_rel = rel.rsplit("/", 1)[0] if "/" in rel else ""
            pi = dir_idx[parent_rel]
            pb = rel.encode("utf-8", "surrogateescape")
            f.write(struct.pack("<IQI", pi, size, len(pb)))
            f.write(pb)
    os.replace(tmp, out)
    total = sum(s for _, s in files)
    print(f"romfs manifest: {len(dir_rel)} dirs, {len(files)} files, {total} data bytes, "
          f"manifest {out.stat().st_size/1048576:.2f} MiB in {time.time()-t0:.1f}s -> {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
