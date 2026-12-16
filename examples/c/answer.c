#include <stdio.h>

static int larger(int a, int b) { return a > b ? a : b; }

int main(void) {
    printf("JX %d\n", larger(6 * 7, 21));
}
