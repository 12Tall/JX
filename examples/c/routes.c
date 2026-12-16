#include <stdio.h>
#include <stdlib.h>
#include <uchar.h>

typedef struct { int x, y, cost; } Stop;

int main(void) {
    const char32_t zones[] = U"北🌏南🌙东☀西⭐";
    int fees[8];
    for (int i = 0; i < 8; ++i) fees[i] = zones[i] == U'🌏' ? 9 : 1 + i % 4;
    int total = 0, longest = 0, express = 0, checksum = 0;
    for (int route = 0; route < 512; ++route) {
        Stop stops[8], last = {0};
        for (int i = 0; i < 8; ++i) {
            int n = 8 * route + i;
            stops[i] = (Stop){(31 * n + i * i) % 97, (47 * n + route) % 89, fees[i]};
        }
        int score = 0;
        for (int i = 0; i < 8; ++i) {
            Stop s = stops[i];
            score += (abs(s.x - last.x) + abs(s.y - last.y)) * s.cost;
            last = s;
        }
        for (int i = 0; i < 8; ++i)
            if (stops[i].cost >= 4) express += (stops[i].x + i) % 13;
        total += score;
        if (score > longest) longest = score;
        checksum = (37 * checksum + score + express) % 1000003;
    }
    printf("%d %d %d %d\n", total, longest, express, checksum);
}
