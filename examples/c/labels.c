#include <stdio.h>
#include <string.h>

int main(void) {
    const char *names[] = {"杭州", "München", "東京", "Αθήνα"};
    int counts[4] = {0}, chars = 0, matches = 0;
    char line[64], last[64];
    for (int n = 0; n < 8192; ++n) {
        int slot = (7 * n + 1) % 4;
        snprintf(line, sizeof line, "%s:%d/%d", names[slot], n % 97, n);
        // Count UTF-8 leading bytes, not bytes or grapheme clusters.
        for (const char *p = line; *p; ++p) chars += (*p & 0xc0) != 0x80;
        char *colon = strchr(line, ':'), *slash = strchr(line, '/');
        *colon = *slash = '\0';
        if (!strcmp(line, names[slot])) counts[slot] += strlen(colon + 1);
        matches += slash[1] == '3';
        snprintf(last, sizeof last, "%.24s-%.2s-%c", line, colon + 1, slash[1]);
    }
    printf("🏷 %s %d %d %d %d %d %d\n", last, chars, matches,
           counts[0], counts[1], counts[2], counts[3]);
}
