#include <stdio.h>

static int sweep(const int *src, int *dst, int round) {
    int sum = 0;
    for (int i = 0; i < 8; ++i) {
        dst[i] = (3 * src[i] + src[(i + 1) % 8] + round) % 65521;
        sum += dst[i];
    }
    return sum;
}

int main(void) {
    int data[16] = {2, 3, 5, 7, 11, 13, 17, 19};
    int checksum = 0;
    for (int round = 0; round < 8192; ++round) {
        int src = round % 2 * 8;
        int sum = sweep(data + src, data + (8 - src), round);
        checksum = (31 * checksum + sum) % 1000003;
    }
    printf("%d %d %d %d %d\n", data[0], data[7], data[8], data[15], checksum);
}
