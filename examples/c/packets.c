#include <stdint.h>
#include <stdio.h>

int main(void) {
    uint32_t state = 0x13579bdf, checksum = 0;
    int accepted = 0, balance = 0;
    for (int n = 0; n < 65536; ++n) {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        uint32_t payload = state & 0xffff;
        switch (state >> 30) {
        case 0: continue;
        case 1: payload &= ~0xf0u; /* fall through */
        case 2: payload |= 15; break;
        default: payload >>= 3;
        }
        ++accepted;
        int delta = payload >> 8;
        balance += delta < 128 ? delta : delta - 256;
        checksum = ((checksum << 5) | (checksum >> 27)) ^ payload;
    }
    printf("%d %d %d %d\n", accepted, balance, (int32_t)checksum, (int32_t)state);
}
