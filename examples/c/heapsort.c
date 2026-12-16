#include <stdio.h>

enum { N = 8192 };
static void sift(int *a, int root, int end) {
    int key = a[root];
    while (root * 2 + 1 < end) {
        int child = root * 2 + 1;
        if (child + 1 < end && a[child] < a[child + 1]) ++child;
        if (key >= a[child]) break;
        a[root] = a[child];
        root = child;
    }
    a[root] = key;
}

int main(void) {
    int keys[N], seed = 17;
    for (int i = 0; i < N; ++i) {
        seed = (seed * 25173 + 13849) & 65535;
        keys[i] = seed % 2047;
    }
    for (int i = N / 2 - 1; i >= 0; --i) sift(keys, i, N);
    for (int end = N - 1; end > 0; --end) {
        int top = keys[0];
        keys[0] = keys[end];
        keys[end] = top;
        sift(keys, 0, end);
    }
    int digest = 0;
    for (int i = 0; i < N; ++i) digest = (digest * 31 + keys[i]) % 1000003;
    printf("%d %d %d %d\n", keys[0], keys[N / 2], keys[N - 1], digest);
}
