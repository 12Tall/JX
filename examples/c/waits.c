#include "plan.h"

static int64_t normalize(int x) {
    int distance = x - 128;
    return distance * distance;
}

int main(void) {
    for (int k = 0; k < 4; ++k) {
        allocate(&jobs[k], 4096, normalize);
        for (int i = 0; i < jobs[k].count; ++i)
            jobs[k].cells[i] = (13 * i + 79 * k) % 257;
    }
    run_plan();
    const int order[] = {D, A, B, C};
    int total = 0, digest = 0;
    for (int k = 0; k < 4; ++k) {
        Job *job = &jobs[order[k]];
        join(job);
        for (int i = 0; i < job->count; ++i) {
            total += job->cells[i];
            digest = (17 * digest + job->cells[i]) % 1000003;
        }
        free(job->cells);
    }
    printf("%d %d\n", total, digest);
}
