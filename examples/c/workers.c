#include "threads.h"

int main(void) {
    Job jobs[4];
    for (int k = 0; k < 4; ++k) {
        allocate(&jobs[k], 8192, NULL);
        for (int i = 0; i < jobs[k].count; ++i)
            jobs[k].cells[i] = (17 * i + 13 * k) % 97 - 46;
        launch(&jobs[k]);
    }
    int total = 0, digest = 0;
    for (int k = 0; k < 4; ++k) {
        Job *job = &jobs[k];
        join(job);
        for (int i = 0; i < job->count; ++i)
            digest = (31 * digest + 1000003 + job->cells[i]) % 1000003;
        total += job->cells[job->count - 1];
        free(job->cells);
    }
    printf("%d %d\n", total, digest);
}
