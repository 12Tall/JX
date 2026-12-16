#include <ctype.h>
#include <stdio.h>

int main(void) {
    int accepted = 0, rejected = 0, lowest = 1024, highest = -1024;
    int spans[2] = {0}, checksum = 0;
    char last[9] = {0};
    for (int n = 0; n < 8192; ++n) {
        const char *field = n % 3 == 0 ? "X-TeMp:" : "x-fLoW:";
        const char *prefix = n % 17 == 0 ? "X-Témp:" : field;
        int base = n % 5 < 2 ? 'A' : 'a';
        char wire[16];
        int len = snprintf(wire, sizeof wire, "%s%c", prefix, base + (n * 5 + 3) % 8);
        int i = 0;
        while (i < len && (unsigned char)wire[i] < 128) ++i;
        if (i != len) {
            ++rejected;
            continue;
        }
        for (i = 0; i < 7; ++i) last[i] = tolower(wire[i]);
        last[7] = toupper(wire[7]);
        int channel = last[7] - 'A';
        int a = (37 * n + 11) % 1009 - 504, b = (53 * n + 23) % 997 - 498;
        int low = a < b ? a : b, high = a > b ? a : b;
        if (low < lowest) lowest = low;
        if (high > highest) highest = high;
        spans[channel % 2] += high - low;
        ++accepted;
        checksum = (31 * checksum + 17 * last[2] + channel + high - low) % 1000003;
    }
    printf("%s %d %d %d %d %d %d %d\n", last, accepted, rejected, lowest, highest, spans[0], spans[1], checksum);
}
