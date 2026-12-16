#include <stdio.h>

typedef struct { int id, lines, gross, discount, weight, freight; } Order;
static int line_reads;

static int units(int id, int line) {
    ++line_reads;
    return 1 + (31 * id + 17 * line) % 9;
}

static int quote(Order *o) {
    const int rebates[] = {0, 7, 13, 19, 19};
    for (int i = 0; i < o->lines; ++i) {
        int count = units(o->id, i);
        o->gross += count * (125 + (17 * o->id + 73 * i) % 1700);
        o->discount += count * rebates[o->id % 5];
    }
    return o->gross - o->discount;
}

static int ship(Order *o, int net) {
    const int fees[] = {160, 210, 275, 340};
    for (int i = 0; i < o->lines; ++i)
        o->weight += units(o->id, i) * (2 + (13 * o->id + 7 * i) % 19);
    o->freight = net >= 55000 ? 0 : fees[o->id % 4] + (o->weight >> 5) * 12;
    return net + o->freight;
}

int main(void) {
    int shipped = 0, cancelled = 0, quoted = 0, gross = 0, discounts = 0;
    int freight = 0, weight = 0, payable = 0, peak = 0, checksum = 0;
    for (int id = 1; id <= 10000; ++id) {
        Order order = {.id = id, .lines = id % 11 == 0 ? 10 : 3 + id % 8};
        int net = quote(&order);
        quoted += net;
        if (id % 13 == 0) {
            ++cancelled;
            continue;
        }
        int due = ship(&order, net);
        ++shipped;
        gross += order.gross;
        discounts += order.discount;
        freight += order.freight;
        weight += order.weight;
        payable += due;
        if (due > peak) peak = due;
        checksum = (31 * checksum + due + id) % 1000003;
    }
    printf("created %d shipped %d cancelled %d line_reads %d\n", shipped + cancelled, shipped, cancelled, line_reads);
    printf("quoted_net_cents %d\n", quoted);
    printf("shipped_gross_cents %d discount_cents %d freight_cents %d\n", gross, discounts, freight);
    printf("shipped_weight_10g %d payable_cents %d peak_cents %d checksum %d\n", weight, payable, peak, checksum);
}
