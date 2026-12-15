import { makeOrder, created as ordersCreated, lineReads as basketReads } from "./order.mjs";
import { priceOrder as quote } from "./pricing.mjs";
import { shipOrder as ship } from "./shipping.mjs";

let shipped = 0;
let cancelled = 0;
let quotedNet = 0;
let gross = 0;
let discounts = 0;
let freight = 0;
let weight = 0;
let payable = 0;
let peak = 0;
let checksum = 0;

for (let id = 1; id <= 10000; id += 1) {
    const order = id % 11 === 0 ? makeOrder(id, 10) : makeOrder(id);
    const net = quote(order);
    quotedNet += net;
    if (id % 13 === 0) {
        cancelled += 1;
        continue;
    }

    const due = ship(order, net);
    shipped += 1;
    gross += order.gross;
    discounts += order.discount;
    freight += order.freight;
    weight += order.weight;
    payable += due;
    if (due > peak) {
        peak = due;
    }
    checksum = (checksum * 31 + due + id) % 1000003;
}

console.log("created", ordersCreated, "shipped", shipped, "cancelled", cancelled, "line_reads", basketReads);
console.log("quoted_net_cents", quotedNet);
console.log("shipped_gross_cents", gross, "discount_cents", discounts, "freight_cents", freight);
console.log("shipped_weight_10g", weight, "payable_cents", payable, "peak_cents", peak, "checksum", checksum);
