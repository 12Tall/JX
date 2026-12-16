#include <stdio.h>

typedef struct { int limit, count; } Bin;
typedef struct { Bin frames, covers; int total; } Line;

static Line line(int cap, int seed) {
    return (Line){{cap, seed}, {cap + 4, seed + 2}, 0};
}

static int stock(Bin *bin, int delta) {
    int count = bin->count + delta;
    bin->count = count < 0 ? 0 : count > bin->limit ? bin->limit : count;
    return bin->count;
}

int main(void) {
    Line lines[] = {line(19, 3), line(19, 3), line(23, 7), line(26, 5)};
    int unfilled = 0, checksum = 0;
    for (int n = 0; n < 16384; ++n) {
        Line *l = &lines[(3 * n + 1) % 4];
        int demand = 1 + (11 * n + 1) % 15;
        int frames = stock(&l->frames, (13 * n + 5) % 17);
        int covers = stock(&l->covers, (7 * n + 3) % 19);
        int built = frames < covers ? frames : covers;
        if (built > demand) built = demand;
        stock(&l->frames, -built);
        stock(&l->covers, -built);
        l->total += built;
        unfilled += demand - built;
        checksum = (31 * checksum + l->total + 3 * built) % 1000003;
    }
    for (int i = 0; i < 4; ++i)
        printf("%d %d %d\n", lines[i].total, lines[i].frames.count, lines[i].covers.count);
    printf("%d %d\n", unfilled, checksum);
}
