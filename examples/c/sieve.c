#include <stdint.h>
#include <stdio.h>

int main(void) {
    enum { N = 65536 };
    uint32_t bits[N / 32] = {0};
    for (int p = 2; p * p < N; ++p) {
        if (!(bits[p >> 5] & (1u << (p & 31)))) {
            for (int j = p * p; j < N; j += p) bits[j >> 5] |= 1u << (j & 31);
        }
    }
    int count = 0, sum = 0, digest = 0;
    for (int p = 2; p < N; ++p) {
        if (!(bits[p >> 5] & (1u << (p & 31)))) {
            ++count;
            sum += p;
            digest = (digest * 31 + p) % 1000003;
        }
    }
    printf("%d %d %d\n", count, sum, digest);
}
