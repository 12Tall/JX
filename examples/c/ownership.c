#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct { int *data; bool busy; } Owner;

static int *borrow(Owner *b) {
    if (!b->data || b->busy) exit(1);
    b->busy = true;
    return b->data;
}

static bool transfer(Owner *from, Owner *to) {
    if (from->busy || !from->data) return false;
    *to = *from;
    from->data = NULL;
    return true;
}

int main(void) {
    Owner owner = {.data = calloc(4, sizeof(int))};
    int moved = 0, digest = 0;
    for (int n = 0; n < 16384; ++n) {
        Owner next;
        int *writer = borrow(&owner);
        if (transfer(&owner, &next)) return 1;
        writer[n % 4] += (13 * n + 7) % 251;
        owner.busy = false;
        if (!transfer(&owner, &next)) return 1;
        moved += owner.data == NULL;
        free(owner.data); // Stale cleanup cannot free the new owner's storage.
        owner = next;
        const int *reader = borrow(&owner);
        digest = (17 * digest + reader[n % 4]) % 1000003;
        owner.busy = false;
    }
    const int *last = borrow(&owner);
    printf("%d %d %d %d %d %d\n", moved, last[0], last[1], last[2], last[3], digest);
    owner.busy = false;
    free(owner.data);
}
