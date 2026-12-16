#include <stdio.h>

static int ship(int *port, int *stock, int requested) {
    int count = *stock < requested ? *stock : requested;
    *stock -= count;
    *port += count;
    return *stock + *port;
}

int main(void) {
    int east = 0, west = 0, checksum = 0;
    int stock[] = {12000, 16000, 20000, 24000};
    for (int i = 0; i < 16384; ++i) {
        int result = ship(i % 5 < 2 ? &east : &west, &stock[i % 4], 1 + i % 9);
        checksum = (31 * checksum + result) % 1000003;
    }
    printf("%d %d %d %d %d %d %d\n", east, west, stock[0], stock[1], stock[2], stock[3], checksum);
}
