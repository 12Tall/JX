#include <stdio.h>

typedef struct { int connection, rate, peak_rate, credit; } Tariff;

static int bill(Tariff plan, int units, int peak) {
    int low = units < 128 ? units : 128;
    int high = units > 320 ? units - 320 : 0;
    int middle = units - low - high;
    int eligible = units - peak < 96 ? units - peak : 96;
    return plan.connection + low * plan.rate + middle * (plan.rate + 5) + high * (plan.rate + 12)
           + peak * plan.peak_rate - eligible * plan.credit;
}

int main(void) {
    const Tariff basic = {145, 11, 0, 0}, peak_plan = {95, 11, 5, 0}, saver = {125, 9, 8, 4};
    int base_total = 0, peak_total = 0, saver_total = 0, max_saver = 0, checksum = 0;
    for (int n = 0; n < 65536; ++n) {
        int units = (73 * n + 19) % 641, peak = (29 * n + 7) % (units + 1);
        int a = bill(basic, units, peak);
        int b = bill(peak_plan, units, peak);
        int c = bill(saver, units, peak);
        base_total += a;
        peak_total += b;
        saver_total += c;
        if (c > max_saver) max_saver = c;
        checksum = (31 * checksum + a + 3 * b + 7 * c) % 1000003;
    }
    printf("%d %d %d %d %d\n", base_total, peak_total, saver_total, max_saver, checksum);
}
