#include <stdio.h>
#include <stdlib.h>

static int transfer(int *from, int *to, int units) {
    if (from == to) exit(1);
    *from -= units;
    *to += units;
    return *from + *to;
}

int main(void) {
    int bins[8], digest = 0, total = 0;
    for (int i = 0; i < 8; ++i) bins[i] = 100000;
    for (int i = 0; i < 32768; ++i) {
        int from = (5 * i + 3) % 8, to = (from + 1 + i % 7) % 8;
        int pair = transfer(&bins[from], &bins[to], 1 + i % 13);
        digest = (31 * digest + pair) % 1000003;
    }
    for (int i = 0; i < 8; ++i) total += bins[i];
    printf("%d %d %d %d %d\n", bins[0], bins[3], bins[7], total, digest);
}
