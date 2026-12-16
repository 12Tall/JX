#include <stdio.h>

int main(void) {
    enum { N = 8192 };
    int table[N];
    for (int i = 0; i < N; ++i) table[i] = (i >> 2) * 7;
    int hits = 0, sum = 0, digest = 0;
    for (int i = 0; i < 16384; ++i) {
        int query = (i * 7919 + 23) % 16384 - 1024;
        int lo = 0, hi = N;
        while (lo < hi) {
            int mid = (lo + hi) >> 1;
            if (table[mid] < query) lo = mid + 1;
            else hi = mid;
        }
        if (lo < N && table[lo] == query) ++hits;
        sum += lo;
        digest = (digest * 31 + lo) % 1000003;
    }
    printf("%d %d %d\n", hits, sum, digest);
}
