#include <stdio.h>

int main(void) {
    int available[4] = {0}, late = 0, backlog = 0, checksum = 0;
    for (int id = 0; id < 16384; ++id) {
        int ready = 3 * id, urgent = id % 11 == 0 || id % 13 == 0;
        int duration = id % 11 == 0 ? 5 + id % 7 : 2 + id * 17 % 23;
        int best = 0;
        for (int i = 1; i < 4; ++i)
            if (available[i] < available[best]) best = i;
        int wait = available[best] > ready ? available[best] - ready : 0;
        int done = ready + wait + 1 + duration + (urgent ? 0 : id % 3);
        available[best] = done;
        backlog += wait;
        late += urgent && wait > 5;
        checksum = (31 * checksum + 4 * done + best) % 1000003;
    }
    printf("%d %d %d %d %d %d %d\n", late, backlog, checksum,
           available[0], available[1], available[2], available[3]);
}
