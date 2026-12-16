#include <stdio.h>

typedef struct { int slots[3], size; } Pool;

static int batch(Pool *pool, int n) {
    int first = pool->slots[--pool->size];
    int result;
    if (n % 5 == 0) {
        result = first + n;
    } else {
        int second = pool->slots[--pool->size];
        result = first * n + second;
        pool->slots[pool->size++] = second;
    }
    pool->slots[pool->size++] = first;
    return result;
}

int main(void) {
    Pool pool = {{3, 5, 7}, 3};
    int digest = 0;
    for (int n = 0; n < 16384; ++n)
        digest = (31 * digest + batch(&pool, n)) % 1000003;
    printf("%d %d %d %d %d\n", pool.size, pool.slots[0], pool.slots[1], pool.slots[2], digest);
}
