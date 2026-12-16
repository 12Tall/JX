#include <stdio.h>

typedef struct Meter Meter;
struct Meter {
    int total;
    int (*sample)(Meter *, int);
};
static int sum(Meter *m, int x) { return m->total += x; }
static int gain(Meter *m, int x) { return m->total += 3 * x; }
static int pulse(Meter *m, int x) { return m->total += (x % 7) * (x % 7); }

int main(void) {
    int probe = sum(&(Meter){3, sum}, 11) + 3 * gain(&(Meter){5, gain}, 13)
                + 7 * pulse(&(Meter){7, pulse}, 17);
    Meter meters[] = {{3, sum}, {5, gain}, {7, pulse}};
    int checksum = 0;
    for (int n = 0; n < 65536; ++n) {
        Meter *m = &meters[(n * 7 + n % 5) % 3];
        int first = m->sample(m, 1 + (17 * n + 11) % 97);
        int second = m->sample(m, 1 + (29 * n + 7) % 89);
        checksum = (31 * checksum + first + 3 * second) % 1000003;
    }
    printf("%d %d %d %d %d\n", probe, meters[0].total, meters[1].total, meters[2].total, checksum);
}
