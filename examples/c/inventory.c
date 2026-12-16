#include <stdio.h>

typedef struct { int stock, sold, missed, cents; } Bin;

int main(void) {
    Bin bins[8] = {0};
    for (int i = 0; i < 8; ++i) bins[i].stock = 3 + i;
    int checksum = 0;
    for (int n = 0; n < 16384; ++n) {
        Bin *b = &bins[(5 * n + 3) % 8];
        b->stock += (17 * n + 1) % 13;
        int request = 1 + (23 * n + 2) % 12;
        int quantity = request < b->stock ? request : b->stock;
        b->stock -= quantity;
        b->sold += quantity;
        b->missed += request - quantity;
        b->cents += quantity * (9 + n % 7);
        int score = b->sold + 5 * b->missed + b->cents + b->stock;
        checksum = (31 * checksum + score) % 1000003;
    }
    int units = 0, missed = 0, cents = 0;
    for (int i = 0; i < 8; ++i) {
        units += bins[i].sold;
        missed += bins[i].missed;
        cents += bins[i].cents;
    }
    printf("%d %d %d %d %d\n", units, missed, cents, bins[0].stock, checksum);
}
