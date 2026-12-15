import { lineUnits as unitsFor } from "./order.mjs";

// Prices and discounts are integer cents.
export function priceOrder(order) {
    const { id, lines: lineCount } = order;
    let rebate = 0;
    switch (id % 5) {
        case 0: break;
        case 1: rebate = 7; break;
        case 2: rebate = 13; break;
        default: rebate = 19;
    }

    const quote = order;
    for (let line = 0; line < lineCount; line += 1) {
        const units = unitsFor(id, line);
        const unitPrice = 125 + (id * 17 + line * 73) % 1700;
        quote.gross += units * unitPrice;
        quote.discount += units * rebate;
    }
    return order.gross - order.discount;
}
