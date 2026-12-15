import { lineUnits as unitsFor } from "./order.mjs";

export function shipOrder(order, net) {
    const { id, lines: lineCount, zone } = order;
    for (let line = 0; line < lineCount; line += 1) {
        const unitWeight = 2 + (id * 13 + line * 7) % 19;
        order.weight += unitsFor(id, line) * unitWeight;
    }

    // Weight is in 10 g units: charge for each full 32-unit block.
    const zoneFees = [160, 210, 275, 340];
    order.freight = net >= 55000 ? 0 : zoneFees[zone] + (order.weight >> 5) * 12;
    return net + order.freight;
}
