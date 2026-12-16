#include <stdio.h>

static int advance(int x) {
    for (int i = 0; i < 32; ++i) {
        x = 3 * x + 1;
        while (x >= 32749) x -= 32749;
    }
    return x;
}

int main(void) {
    int state = 1, checksum = 0;
    for (int i = 0; i < 32768; ++i) {
        state = advance(state);
        checksum += state;
    }
    printf("%d\n", checksum);
    return 0;
}
