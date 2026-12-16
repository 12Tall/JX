#ifndef JX_PARTITIONS_AVX2_H
#define JX_PARTITIONS_AVX2_H

#include <immintrin.h>
#include <stdint.h>

// Fixed benchmark ranges only. src and dst are identical or disjoint, each
// with blocks * 256 cells. Zero delta selects scan; otherwise map x + delta.
// Check every logical addition, reducing the error bits at the same block
// boundary as JX. On failure the caller must discard the entire result.
__attribute__((target("avx2")))
static int transform_avx2(const int32_t *src, int32_t *dst, int blocks, int32_t delta) {
    const __m256i shift = _mm256_setr_epi32(0, 0, 1, 2, 3, 4, 5, 6);
    const __m256i step = _mm256_set1_epi32(delta);
    __m256i carry = _mm256_setzero_si256();
    for (int block = 0; block < blocks; ++block) {
        __m256i errors = _mm256_setzero_si256();
        for (int i = 0; i < 256; i += 8) {
            __m256i x = _mm256_loadu_si256((const __m256i_u *)(src + i));
            __m256i left = step, y;
            if (delta) {
                y = _mm256_add_epi32(x, step);
            } else {
                // Local inclusive prefixes in each 128-bit half. Move the
                // lower half's total into all four upper lanes before carry.
                __m256i p = _mm256_add_epi32(x, _mm256_slli_si256(x, 4));
                p = _mm256_add_epi32(p, _mm256_slli_si256(p, 8));
                __m256i low = _mm256_permute2x128_si256(p, p, 0x08);
                p = _mm256_add_epi32(p, _mm256_shuffle_epi32(low, 0xff));
                y = _mm256_add_epi32(p, carry);
                // Independently reconstruct the previous prefix by shifting
                // across all eight lanes, including the 128-bit boundary.
                left = _mm256_blend_epi32(_mm256_permutevar8x32_epi32(y, shift), carry, 1);
                carry = _mm256_add_epi32(carry, _mm256_permutevar8x32_epi32(p, _mm256_set1_epi32(7)));
            }
            // Same signs in operands and a different result sign => overflow.
            __m256i bad = _mm256_andnot_si256(_mm256_xor_si256(x, left), _mm256_xor_si256(x, y));
            errors = _mm256_or_si256(errors, bad);
            _mm256_storeu_si256((__m256i_u *)(dst + i), y);
        }
        if (_mm256_movemask_ps(_mm256_castsi256_ps(errors))) return 0;
        src += 256;
        dst += 256;
    }
    return 1;
}
#endif
