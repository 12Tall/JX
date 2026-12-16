#include "threads.h"

static int magnitude(int x) { return x < 0 ? -x : x; }
static int clip(int x) { return x > 1000 ? 1000 : x; }
static int64_t calibrate(int x) {
    if (x < -480) return 0;
    int strength = magnitude(x - 11);
    if (strength < 20) return 0;
    return clip(strength * 3 + 7);
}

int main(void) {
    Job jobs[2];
    for (int k = 0; k < 2; ++k) {
        allocate(&jobs[k], 8192, calibrate);
        for (int i = 0; i < jobs[k].count; ++i)
            jobs[k].cells[i] = (37 * i + 83 * k) % 1009 - 504;
        launch(&jobs[k]);
    }
    int zero = 0, clipped = 0, total = 0, digest = 0;
    for (int k = 0; k < 2; ++k) {
        Job *job = &jobs[k];
        join(job);
        for (int i = 0; i < job->count; ++i) {
            int value = job->cells[i];
            zero += value == 0;
            clipped += value == 1000;
            total += value;
            digest = (31 * digest + value) % 1000003;
        }
        free(job->cells);
    }
    printf("%d %d %d %d\n", zero, clipped, total, digest);
}
