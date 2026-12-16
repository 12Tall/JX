#include <stdio.h>

int main(void) {
    enum { N = 16384 };
    int dist[N], queue[N], head = 0, tail = 1;
    for (int i = 0; i < N; ++i) dist[i] = -1;
    dist[0] = queue[0] = 0;
    while (head < tail) {
        int u = queue[head++];
        int edges[] = {(u + 1) % N, (u * 5 + 17) % N, (u * 31 + 7) % N};
        for (int k = 0; k < 3; ++k) {
            int v = edges[k];
            if (dist[v] < 0) {
                dist[v] = dist[u] + 1;
                queue[tail++] = v;
            }
        }
    }
    int sum = 0, digest = 0;
    for (int i = 0; i < N; ++i) {
        sum += dist[i];
        digest = (digest * 31 + dist[i]) % 1000003;
    }
    printf("%d %d %d %d\n", head, dist[queue[head - 1]], sum, digest);
}
