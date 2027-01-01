// Web/wasm build of the portable bc7e C++ dispatch: always use the scalar variant (no x86 CPUID/AVX2).
#include "bc7e_cpp.h"

namespace bc7e_cpp {

const char* bc7e_cpp_variant() { return "scalar"; }

void bc7e_compress_block_init() { scalar::bc7e_compress_block_init(); }

void bc7e_compress_blocks(uint32_t num_blocks, uint64_t* pBlocks, const uint32_t* pPixelsRGBA, const bc7e_compress_block_params* pComp_params) {
    scalar::bc7e_compress_blocks(num_blocks, pBlocks, pPixelsRGBA, pComp_params);
}

void bc7e_compress_block_params_init(bc7e_compress_block_params* p, bool perceptual) { scalar::bc7e_compress_block_params_init(p, perceptual); }
void bc7e_compress_block_params_init_slowest(bc7e_compress_block_params* p, bool perceptual) { scalar::bc7e_compress_block_params_init_slowest(p, perceptual); }
void bc7e_compress_block_params_init_veryslow(bc7e_compress_block_params* p, bool perceptual) { scalar::bc7e_compress_block_params_init_veryslow(p, perceptual); }
void bc7e_compress_block_params_init_slow(bc7e_compress_block_params* p, bool perceptual) { scalar::bc7e_compress_block_params_init_slow(p, perceptual); }
void bc7e_compress_block_params_init_basic(bc7e_compress_block_params* p, bool perceptual) { scalar::bc7e_compress_block_params_init_basic(p, perceptual); }
void bc7e_compress_block_params_init_fast(bc7e_compress_block_params* p, bool perceptual) { scalar::bc7e_compress_block_params_init_fast(p, perceptual); }
void bc7e_compress_block_params_init_veryfast(bc7e_compress_block_params* p, bool perceptual) { scalar::bc7e_compress_block_params_init_veryfast(p, perceptual); }
void bc7e_compress_block_params_init_ultrafast(bc7e_compress_block_params* p, bool perceptual) { scalar::bc7e_compress_block_params_init_ultrafast(p, perceptual); }

}  // namespace bc7e_cpp
