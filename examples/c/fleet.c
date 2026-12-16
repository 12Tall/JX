#include <stdio.h>

typedef struct { int km, crates, stops; } Trip;
typedef struct {
    int interval;
    int (*cost)(Trip);
    int distance, since, delivered;
} Van;

static int base(Trip t) { return 22 * t.km + 3 * t.crates; }
static int hybrid(Trip t) { return base(t) - 18 * t.stops; }
static int chilled(Trip t) { return hybrid(t) + 5 * t.km + 12 * t.stops; }

static int dispatch(Van *van, Trip t) {
    van->distance += t.km;
    van->since += t.km;
    van->delivered += t.crates;
    int bill = van->cost(t);
    if (van->since >= van->interval) {
        van->since -= van->interval;
        bill += 750;
    }
    return bill;
}

int main(void) {
    Van fleet[] = {
        {.interval = 340, .cost = base}, {.interval = 390, .cost = hybrid},
        {.interval = 340, .cost = chilled}, {.interval = 420, .cost = base},
        {.interval = 450, .cost = chilled}, {.interval = 340, .cost = hybrid},
    };
    int cents = 0, digest = 0;
    for (int n = 0; n < 20480; ++n) {
        Van *van = &fleet[(5 * n + 2 * (n % 11)) % 6];
        Trip trip = {12 + (37 * n + 9) % 72, 5 + (17 * n + 3) % 40, n % 4 ? 2 + n % 3 : 1};
        int bill = dispatch(van, trip);
        cents += bill;
        digest = (31 * digest + bill + van->distance) % 1000003;
    }
    for (int i = 0; i < 6; ++i) printf("%d %d\n", fleet[i].distance, fleet[i].delivered);
    printf("%d %d %d\n", cents, fleet[0].since, digest);
}
