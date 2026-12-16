#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct {
    int *data;
    int users; // -1 for an exclusive writer
    bool closing;
} Buffer;

static int *borrow(Buffer *b, bool write) {
    if (!b->data || b->closing || b->users < 0 || (write && b->users)) exit(1);
    b->users += write ? -1 : 1;
    return b->data;
}

static bool close_buffer(Buffer *b) {
    b->closing = true;
    if (b->users) return false;
    free(b->data);
    b->data = NULL;
    return true;
}

static void release(Buffer *b) {
    if (b->users == 0) exit(1);
    b->users += b->users < 0 ? 1 : -1;
    if (!b->users && b->closing) close_buffer(b);
}

int main(void) {
    int closed = 0, digest = 0;
    for (int n = 0; n < 8192; ++n) {
        Buffer b = {.data = calloc(2, sizeof(int))};
        int *writer = borrow(&b, true);
        writer[0] = (17 * n + 5) % 997;
        writer[1] = (31 * n + 3) % 991;
        release(&b);
        const int *a = borrow(&b, false);
        if (!b.users && close_buffer(&b)) return 1;
        const int *c = borrow(&b, false);
        if (close_buffer(&b) || !b.closing) return 1;
        int score = 3 * a[0] + 7 * c[1];
        release(&b);
        release(&b);
        closed += b.data == NULL;
        digest = (37 * digest + score) % 1000003;
    }
    printf("%d %d\n", closed, digest);
}
