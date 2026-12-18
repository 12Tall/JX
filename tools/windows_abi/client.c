#include <stdint.h>

#ifdef IMPORT_BRIDGE
__declspec(dllimport)
#endif
uint64_t jx_mix(int32_t a, int32_t b, int32_t c, int32_t d,
                uint64_t (*callback)(int32_t, uint32_t));

static unsigned calls;

static uint64_t report(int32_t value, uint32_t error) {
    ++calls;
    return UINT64_C(0x1234567800000000) ^ ((uint64_t)error << 32) ^ (uint32_t)value;
}

int main(void) {
    // (a-b)*c+d. Check a negative result and all three ordered faults.
    if (jx_mix(20, 5, -3, 4, report) != UINT64_C(0x12345678ffffffd7)) return 1;
    if (jx_mix(INT32_MAX, -1, 2, 3, report) != UINT64_C(0x1234567900000000)) return 2;
    if (jx_mix(INT32_MIN, 0, -1, 1, report) != UINT64_C(0x1234567a00000000)) return 3;
    if (jx_mix(1, 0, 1, INT32_MAX, report) != UINT64_C(0x1234567b00000000)) return 4;
    if (jx_mix(8, 3, 7, 7, report) != UINT64_C(0x123456780000002a)) return 5;
    return calls == 5 ? 0 : 6;
}
