#include <stdio.h>

typedef struct { int id; double value; } Reading;
typedef struct { int count; double sum; } Stats;

int main(void) {
    Stats station = {0}, *totals = &station;
    Reading last = {0};
    int missing = 0;
    for (int i = 0; i < 20000; ++i) {
        Reading sample = {i, ((i * 37) % 1009 - 504) * (i % 5 ? 0.25 : 0.5)};
        if (i % 7 == 0) {
            ++missing;
            continue;
        }
        totals->sum += sample.value + (i % 9) / 8.0;
        ++totals->count;
        last = sample;
    }
    printf("北站 %s %d %d %.3f %s %d\n", &station == totals ? "true" : "false",
           station.count, missing, station.sum, totals->sum / totals->count > 0 ? "true" : "false", last.id);
}
