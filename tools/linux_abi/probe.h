#ifndef JX_LINUX_ABI_PROBE_H
#define JX_LINUX_ABI_PROBE_H
#include <stddef.h>
#include <stdint.h>

int64_t jx_probe_mix(int32_t left, int64_t base, int32_t right);

/* The caller owns both regions. No pointers escape. On failure *out is
   unchanged. Negative lengths return -1, oversize -2, invalid pointers -3. */
int32_t jx_probe_sum(const uint8_t *bytes, size_t available, int32_t length,
                     int64_t *out);
#endif
