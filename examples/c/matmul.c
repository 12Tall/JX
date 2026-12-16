#include <stdio.h>

int main(void) {
    enum { N = 48 };
    int a[N * N], b[N * N];
    for (int i = 0; i < N * N; ++i) {
        a[i] = (i * 17 + 3) % 97;
        b[i] = (i * 29 + 5) % 89;
    }
    int trace = 0, sum = 0, digest = 0;
    for (int i = 0; i < N; ++i) {
        for (int j = 0; j < N; ++j) {
            int dot = 0;
            for (int k = 0; k < N; ++k) dot += a[i * N + k] * b[k * N + j];
            if (i == j) trace += dot;
            sum += dot;
            digest = (digest * 31 + dot) % 1000003;
        }
    }
    printf("%d %d %d\n", trace, sum, digest);
}
