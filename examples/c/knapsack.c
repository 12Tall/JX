#include <stdio.h>

int main(void) {
    int best[1025] = {0};
    for (int i = 0; i < 128; ++i) {
        int weight = 1 + (i * 37 + 9) % 97;
        int value = 1 + (i * 53 + 11) % 211;
        for (int j = 1024; j >= weight; --j) {
            int take = best[j - weight] + value;
            if (take > best[j]) best[j] = take;
        }
    }
    int digest = 0;
    for (int i = 0; i <= 1024; ++i) digest = (digest * 31 + best[i]) % 1000003;
    printf("%d %d %d %d\n", best[64], best[512], best[1024], digest);
}
