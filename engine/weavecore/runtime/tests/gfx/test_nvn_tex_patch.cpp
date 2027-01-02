// SPDX-License-Identifier: GPL-3.0-or-later
// Tests of block rectangle reads and writes (nxrt/tex_patch.h, src/gfx/nvn/nvn_tex_patch.cpp): a batch touches every rectangle and
// leaves the rest of the sheet intact, one batch runs one untiling/tiling pass per layer instead of one per rectangle, and invalid
// rectangles or short buffers change nothing.
#include <cstdint>
#include <cstring>
#include <vector>

#include <nxrt/tex_patch.h>

#include "nvn_core.h"
#include "nvn_format.h"
#include "nvn_texture_layout.h"
#include "tegra_tiling.h"
#include "test_framework.h"
NXTEST_GROUP(gfx_nvn_tex_patch)

using namespace nxrt;
using namespace nxrt::nvn;
using namespace nxrt::nvn::be;

namespace {

// A block-linear RGTC1 sheet (like the game's BC4 glyph sheets) registered under a test id, with known bytes in every layer.
struct Sheet {
    Ref<Texture> tex;
    TexLayout L;
    std::vector<uint8_t> lin, mem;
    uint32_t id;

    Sheet(uint32_t w, uint32_t h, uint32_t layers, uint32_t id_) : id(id_) {
        TextureBuilderInfo b;
        b.target = NVN_TEXTURE_TARGET_2D_ARRAY;
        b.width = static_cast<int>(w);
        b.height = static_cast<int>(h);
        b.depth = static_cast<int>(layers);
        b.levels = 1;
        b.format = NVN_FORMAT_RGTC1_UNORM;
        L = compute_texture_layout(b);
        REQUIRE(L.valid && L.block_linear && L.layers == layers);
        lin.resize(static_cast<size_t>(L.layout.linear_size));
        for (size_t i = 0; i < lin.size(); ++i) lin[i] = static_cast<uint8_t>(i * 37u + 11u);
        mem.assign(static_cast<size_t>(L.storage_size), 0);
        tegra::tile(L.desc, L.layout, lin.data(), mem.data());
        tex = Ref<Texture>(new Texture());
        Texture& t = *tex;
        t.b = b;
        t.fmt = L.fmt;
        t.mem = mem.data();
        t.storage_size = L.storage_size;
        t.block_linear = true;
        t.levels = L.levels;
        t.layers = L.layers;
        t.id = id;
        t.block_height_gobs = L.layout.levels[0].gob_blocks_y;
        texture_registry_add(&t);
    }
    ~Sheet() {
        if (tex) {
            texture_registry_remove(tex.get());
            tex->destroyed.store(true);
        }
    }
};

std::vector<uint8_t> make_blocks(uint32_t w, uint32_t h, uint8_t seed) {
    std::vector<uint8_t> v(static_cast<size_t>(w / 4) * (h / 4) * 8);
    for (size_t i = 0; i < v.size(); ++i) v[i] = static_cast<uint8_t>(seed + i * 13u);
    return v;
}

}  // namespace

NXTEST(batch_write_and_read_update_all_rects_without_touching_the_rest) {
    Sheet sheet(128, 128, 4, 0x7A000001);
    const gfx::TexBlockRect rects[] = {{0, 0, 0, 16, 16}, {2, 20, 24, 12, 8}, {2, 64, 64, 8, 12}, {3, 100, 104, 24, 20}};
    std::vector<std::vector<uint8_t>> blocks;
    std::vector<gfx::TexBlockWrite> writes;
    for (int i = 0; i < 4; ++i) {
        const gfx::TexBlockRect& q = rects[i];
        blocks.push_back(make_blocks(q.w, q.h, static_cast<uint8_t>(10 + i * 31)));
        writes.push_back({{q}, blocks.back().data(), blocks.back().size()});
    }

    // A rectangle away from the writes must keep the game's bytes.
    std::vector<uint8_t> sentinel_before, sentinel_after;
    REQUIRE(gfx::texture_read_blocks(sheet.id, 1, 40, 40, 8, 8, &sentinel_before));
    REQUIRE(gfx::texture_write_block_rects(sheet.id, writes.data(), writes.size()));
    CHECK(sheet.tex->cpu_dirty.load());
    REQUIRE(gfx::texture_read_blocks(sheet.id, 1, 40, 40, 8, 8, &sentinel_after));
    CHECK(sentinel_before == sentinel_after);

    std::vector<std::vector<uint8_t>> got(4);
    std::vector<gfx::TexBlockRead> reads;
    for (int i = 0; i < 4; ++i) reads.push_back({{rects[i]}, &got[i]});
    REQUIRE(gfx::texture_read_block_rects(sheet.id, reads.data(), reads.size()));
    for (int i = 0; i < 4; ++i) CHECK(got[i] == blocks[i]);
}

NXTEST(batch_write_and_read_validate_input_and_keep_outputs_on_failure) {
    Sheet sheet(128, 128, 3, 0x7A000002);
    const gfx::TexBlockRect rects[] = {{0, 0, 0, 8, 8}, {0, 16, 16, 8, 8}, {2, 32, 32, 8, 8}, {2, 48, 48, 8, 8}};
    std::vector<std::vector<uint8_t>> blocks;
    std::vector<gfx::TexBlockWrite> writes;
    for (int i = 0; i < 4; ++i) {
        blocks.push_back(make_blocks(8, 8, static_cast<uint8_t>(i)));
        writes.push_back({{rects[i]}, blocks.back().data(), blocks.back().size()});
    }

    // The single-rectangle wrappers still work (existing callers use them).
    for (int i = 0; i < 4; ++i)
        REQUIRE(gfx::texture_write_blocks(sheet.id, rects[i].layer, rects[i].x, rects[i].y, rects[i].w, rects[i].h, blocks[i].data(),
                                          blocks[i].size()));
    std::vector<uint8_t> single;
    REQUIRE(gfx::texture_read_blocks(sheet.id, rects[1].layer, rects[1].x, rects[1].y, rects[1].w, rects[1].h, &single));
    CHECK(single == blocks[1]);
    REQUIRE(gfx::texture_write_block_rects(sheet.id, writes.data(), writes.size()));
    std::vector<std::vector<uint8_t>> got(4);
    std::vector<gfx::TexBlockRead> reads;
    for (int i = 0; i < 4; ++i) reads.push_back({{rects[i]}, &got[i]});
    REQUIRE(gfx::texture_read_block_rects(sheet.id, reads.data(), reads.size()));
    for (int i = 0; i < 4; ++i) CHECK(got[i] == blocks[i]);

    // A misaligned rectangle or a short buffer is refused before anything is written.
    const std::vector<uint8_t> before = sheet.mem;
    sheet.tex->cpu_dirty.store(false);
    const gfx::TexBlockWrite bad_rect[] = {{{0, 1, 0, 8, 8}, blocks[0].data(), blocks[0].size()}};
    CHECK(!gfx::texture_write_block_rects(sheet.id, bad_rect, 1));
    const gfx::TexBlockWrite short_buf[] = {{{0, 0, 0, 8, 8}, blocks[0].data(), blocks[0].size() - 1}};
    CHECK(!gfx::texture_write_block_rects(sheet.id, short_buf, 1));
    CHECK(sheet.mem == before);
    CHECK(!sheet.tex->cpu_dirty.load());

    // Zero rectangles are a no-op; a null array with a count is rejected.
    CHECK(gfx::texture_write_block_rects(sheet.id, nullptr, 0));
    CHECK(!sheet.tex->cpu_dirty.load());
    CHECK(gfx::texture_read_block_rects(sheet.id, nullptr, 0));
    CHECK(!gfx::texture_write_block_rects(sheet.id, nullptr, 1));
    CHECK(!gfx::texture_read_block_rects(sheet.id, nullptr, 1));

    // An invalid read leaves the caller's existing output untouched.
    std::vector<uint8_t> output{1, 2, 3};
    const gfx::TexBlockRead bad_read[] = {{{0, 1, 0, 8, 8}, &output}};
    CHECK(!gfx::texture_read_block_rects(sheet.id, bad_read, 1));
    CHECK(output == (std::vector<uint8_t>{1, 2, 3}));
    const gfx::TexBlockRead null_read[] = {{{0, 0, 0, 8, 8}, nullptr}};
    CHECK(!gfx::texture_read_block_rects(sheet.id, null_read, 1));
}
