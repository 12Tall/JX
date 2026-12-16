#include <stdio.h>

enum { SIZE = 24, PASSES = 12 };
typedef int Grid[SIZE][SIZE];

int main(void) {
    const int kernel[3][3] = {{1, 2, 1}, {2, 4, 2}, {1, 2, 1}};
    Grid a, b;
    int (*current)[SIZE] = a, (*next)[SIZE] = b;
    for (int y = 0; y < SIZE; ++y)
        for (int x = 0; x < SIZE; ++x)
            a[y][x] = b[y][x] = (31*x + 47*y + x*y) % 256;
    int sums[PASSES] = {0}, count = 0;
    for (; count < PASSES; ++count) {
        for (int y = 0; y < SIZE; ++y) {
            for (int x = 0; x < SIZE; ++x) {
                int weighted = 0;
                for (int j = 0; j < 3; ++j) {
                    const int *row = current[(y + j - 1 + SIZE) % SIZE];
                    for (int i = 0; i < 3; ++i)
                        weighted += row[(x + i - 1 + SIZE) % SIZE] * kernel[j][i];
                }
                next[y][x] = (weighted + 8) >> 4;
                sums[count] += next[y][x];
            }
        }
        int (*tmp)[SIZE] = current;
        current = next;
        next = tmp;
    }
    int digest = 0;
    while (count) digest = (17 * digest + sums[--count]) % 1000003;
    printf("%d %d %d %d %d\n", digest, current[0][0], current[5][7], current[23][23], count);
}
