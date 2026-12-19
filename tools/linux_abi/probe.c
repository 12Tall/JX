#include "probe.h"

int64_t jx_probe_mix(int32_t left, int64_t base, int32_t right) {
    /* Multiplication fits even at INT32_MIN. No signed left shift. */
    return (int64_t)left ^ base ^ ((int64_t)right * INT64_C(4294967296));
}

int32_t jx_probe_sum(const uint8_t *bytes, size_t available, int32_t length,
                     int64_t *out) {
    if (length < 0) return -1;
    if ((size_t)length > available) return -2;
    if (!out || (!bytes && length != 0)) return -3;
    int64_t total = 0;
    for (int32_t i = 0; i < length; ++i) total += bytes[i];
    *out = total;
    return 0;
}
