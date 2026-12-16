#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>

typedef enum { FULL, QUEUED, CANCELLED, RECEIVED } Ticket;
typedef struct { int *data; Ticket *pending; } Slot;

static int *packet(int value) {
    int *data = malloc(sizeof *data);
    if (!data) exit(1);
    *data = value;
    return data;
}

static void submit(Slot *q, int **data, Ticket *ticket) {
    if (q->pending) {
        *ticket = FULL;
        return;
    }
    if (!*data) exit(1);
    q->pending = ticket;
    q->data = *data;
    *data = NULL;
    *ticket = QUEUED;
}

static bool cancel(Slot *q, Ticket *t) {
    if (q->pending != t) return false;
    free(q->data);
    *q = (Slot){0};
    *t = CANCELLED;
    return true;
}

static int take(Slot *q) {
    if (!q->pending) exit(1);
    int value = *q->data;
    free(q->data);
    *q->pending = RECEIVED;
    *q = (Slot){0};
    return value;
}

int main(void) {
    Slot q = {0};
    int received = 0, cancelled = 0, full = 0, digest = 0;
    for (int n = 0; n < 8192; ++n) {
        Ticket first, attempt, retry;
        int *a = packet((17 * n + 9) % 997);
        submit(&q, &a, &first);
        int *b = packet((29 * n + 5) % 991);
        submit(&q, &b, &attempt);
        full += attempt == FULL;
        if (n % 3 == 0) cancelled += cancel(&q, &first);
        else {
            digest = (37 * digest + take(&q)) % 1000003;
            ++received;
        }
        submit(&q, &b, &retry);
        cancelled += cancel(&q, &first);
        digest = (37 * digest + take(&q)) % 1000003;
        received += retry == RECEIVED;
    }
    printf("%d %d %d %d\n", received, cancelled, full, digest);
}
