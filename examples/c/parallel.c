#include "threads.h"

static int64_t clamp(int x) { return x < -250 ? -250 : x > 250 ? 250 : x; }
static int64_t square(int x) { return (int64_t)x * x; }
static int64_t scale(int x) { return 7LL * x + 13; }
static int64_t magnitude(int x) { return llabs(x); }

int main(void) {
    Transform transforms[] = {clamp, square, scale, magnitude};
    Job jobs[4];
    for (int k = 0; k < 4; ++k) {
        allocate(&jobs[k], 8192, transforms[k]);
        for (int i = 0; i < jobs[k].count; ++i)
            jobs[k].cells[i] = (37 * i + 17 * k) % 1009 - 504;
        launch(&jobs[k]);
    }
    int total = 0, digest = 0;
    for (int k = 0; k < 4; ++k) {
        Job *job = &jobs[k];
        join(job);
        for (int i = 0; i < job->count; ++i) {
            total += job->cells[i];
            digest = (31 * digest + 1000003 + job->cells[i]) % 1000003;
        }
        free(job->cells);
    }
    printf("%d %d\n", total, digest);
}
