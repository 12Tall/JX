#include <stdio.h>

typedef struct { int count, total; } Meter;

static int sample(Meter *m, const int *weight, int i) {
    ++m->count;
    m->total += (17 * i + 3) % 101 * *weight;
    return m->count + m->total;
}

int main(void) {
    Meter a = {0}, b = {0};
    const int weights[] = {1, 3, 5, 7};
    int checksum = 0;
    for (int i = 0; i < 16384; ++i) {
        int reading = sample(i % 3 == 0 ? &a : &b, &weights[i % 4], i);
        checksum = (31 * checksum + reading) % 1000003;
    }
    printf("%d %d %d %d %d\n", a.count, a.total, b.count, b.total, checksum);
}
