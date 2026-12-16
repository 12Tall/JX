#include <stdio.h>
#include <string.h>

static int triangular(int n) { return n == 0 ? 0 : n + triangular(n - 1); }

int main(void) {
    int total = 0, length = 0, checksum = 0;
    char label[16];
    for (int n = 0; n < 8192; ++n) {
        int marked = n % 5 < 2;
        int weight = triangular(n % 17);
        int units = n % 97 + (marked ? weight : 0);
        strcpy(label, "job");
        if (marked) strcat(label, "-hot");
        int score = units + (marked ? 0 : 2 * weight + 1);
        if (!marked) strcat(label, "-ok");
        int size = strlen(label);
        total += score;
        length += size;
        checksum = (31 * checksum + score + size) % 1000003;
    }
    printf("%d %d %d %s\n", total, length, checksum, label);
}
