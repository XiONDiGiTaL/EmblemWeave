// SPDX-License-Identifier: GPL-3.0-or-later
// Reader for .nup game packages (https://github.com/a55uka/nup, SPEC.md format 1): one file holding a title's ExeFS and RomFS trees.
// The game is served straight from it: RomFS reads and ExeFS module loads become positioned reads of the package file, so nothing is
// unpacked. Stored (codec 0, "raw") files are read in place. A zstd file (codec 1, one or more concatenated frames) is decoded on
// demand through Stream: a read decodes only the prefix it needs, and a member too large for the in-memory cache spills to a temporary
// file instead of being held or decoded whole on every read.
#pragma once
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace nxrt::nup {

struct File {
    std::string path;           // inside its subtree, '/'-separated, no leading slash ("data/a.bin")
    uint64_t size = 0;          // the file's size once decompressed
    uint64_t offset = 0;        // absolute offset of the data in the package file
    uint64_t stored = 0;        // bytes the package holds at offset: the size itself, or the zstd frame of a compressed entry
    bool compressed = false;    // a zstd entry: decoded on demand by Stream (read_file still reads the whole file)
};

struct Content {
    uint32_t version = 0;       // of the package used (0 = base game)
    std::vector<File> exefs;    // empty when the package has no ExeFS
    std::vector<File> romfs;    // empty when the package has no RomFS
};

// True when `path` names a regular file whose first bytes are the .nup magic.
bool is_nup(const std::string& path);

// Reads the table of contents, verifies its checksum and the folder tree, and lists the ExeFS and RomFS of the package to run: the
// highest update, else the base game (add-ons are ignored). False with *err set when the file is not a valid package.
bool open(const std::string& path, Content& out, std::string* err = nullptr);

// Reads a whole file of the package (an ExeFS module, or a RomFS file packed with zstd, which is decompressed here).
bool read_file(const std::string& path, const File& f, std::vector<uint8_t>& out, std::string* err = nullptr);

// A positioned reader for one file of a package. A stored file reads the package extent directly. A zstd member decodes only as
// far as each read reaches, so a small read of a large member does not decode the whole frame. Members up to `spill_above` bytes
// are decoded into memory in bounded blocks as needed; larger ones grow a temporary file in `spill_dir` (the system temp directory
// when empty), so reading them does not hold their full decoded size in memory. The package file handle is held only while decoding
// and closed when a read pauses or the member completes. Thread safe; concurrent readers share the decoded prefix. After a decode
// failure every read fails until the stream is destroyed.
class Stream {
public:
    struct Options {
        uint64_t spill_above = 256ull << 20;
        std::string spill_dir;   // UTF-8; empty uses the system temporary directory
    };

    Stream(std::string package_path, File file);
    Stream(std::string package_path, File file, Options options);
    ~Stream();
    Stream(const Stream&) = delete;
    Stream& operator=(const Stream&) = delete;

    // Copies [offset, offset + len) of the decoded file into out. False (with *err set) when the range is outside the file, the
    // package cannot be read, or the compressed data is damaged. A read of the last byte validates the whole extent first.
    bool read(uint64_t offset, void* out, uint64_t len, std::string* err = nullptr);

    uint64_t size() const;
    // True when this member decodes into a temporary file instead of memory.
    bool spills() const;
    // Bytes decoded so far. A stored file reports its size after its first non-empty read; a compressed file reports its size once a
    // read reaches the last byte and validated the whole extent.
    uint64_t decoded() const;
    // Bytes currently allocated for decoded content in memory (0 for a spilled member).
    uint64_t memory() const;
    // Bytes currently written to the temporary file (0 for a member kept in memory).
    uint64_t spilled() const;
    // True after an unrecoverable decode failure.
    bool failed() const;

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

}  // namespace nxrt::nup
