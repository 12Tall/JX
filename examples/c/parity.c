// Like the Node counterpart, use the same loop for all three parity cases.
#include <stdbool.h>
#include <stdio.h>

int main(void) {
    volatile int input = 1000000;
    bool even = true;
    for (int n = input; n > 0; --n) even = !even;
    puts(even ? "true" : "false");
}
