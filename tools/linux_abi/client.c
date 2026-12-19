#include "probe.h"
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void sum(const uint8_t *data, size_t size, int32_t length) {
    int64_t result = -999;
    int32_t status = jx_probe_sum(data, size, length, &result);
    if (status) assert(result == -999);
    printf("%" PRId64 "\n", status ? (int64_t)status : result);
}

int main(void) {
    printf("%" PRId64 "\n", jx_probe_mix(-7, INT64_C(4294967297), 3));
    printf("%" PRId64 "\n", jx_probe_mix(INT32_MIN, INT64_MAX, INT32_MAX));
    printf("%" PRId64 "\n", jx_probe_mix(INT32_MAX, INT64_MIN, INT32_MIN));

    /* The same bytes as the JX expression "A" + NUL + "梨🎯". */
    const uint8_t data[] = {65, 0, 0xe6, 0xa2, 0xa8, 0xf0, 0x9f, 0x8e, 0xaf};
    sum(NULL, 0, 0);
    sum(data, sizeof data, 0);
    sum(data, sizeof data, 3);
    sum(data, sizeof data, sizeof data);
    sum(data, sizeof data, -1);
    sum(data, sizeof data, sizeof data + 1);
    sum(data, sizeof data, INT32_MAX);
    int64_t untouched = 123;
    assert(jx_probe_sum(NULL, 1, 1, &untouched) == -3 && untouched == 123);
    assert(jx_probe_sum(data, sizeof data, 1, NULL) == -3);

    /* A valid sum larger than INT32_MAX exercises the complete output slot. */
    const size_t size = 3u << 22;
    uint8_t *wide = malloc(size);
    if (!wide) return 1;
    for (size_t i = 0; i < size; i += 3) memcpy(wide + i, data + 2, 3);
    sum(wide, size, (int32_t)size);
    sum(wide, size, (int32_t)size + 1);
    free(wide);
    return 0;
}
