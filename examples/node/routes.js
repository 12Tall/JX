// Same weighted distances and route order, using Unicode code-point iteration.
class Stop {
    constructor(x, y, cost = 1) {
        this.x = x;
        this.y = y;
        this.cost = cost;
    }
}

function distance({x, y, cost}, [a, b], weight = cost) {
    const dx = x > a ? x - a : a - x;
    const dy = y > b ? y - b : b - y;
    return (dx + dy) * weight;
}

const fees = [];
for (const zone of "北🌏南🌙东☀西⭐") {
    fees.push(zone === "🌏" ? 9 : 1 + fees.length % 4);
}
let total = 0;
let longest = 0;
let express = 0;
let checksum = 0;
for (let route = 0; route < 512; route++) {
    const stops = [];
    for (const [i, cost] of fees.entries()) {
        const n = route * 8 + i;
        stops.push(new Stop((n * 31 + i * i) % 97, (n * 47 + route) % 89, cost));
    }
    let last = [0, 0];
    let score = 0;
    for (const stop of stops) {
        score += distance(stop, last);
        last = [stop.x, stop.y];
    }
    for (const [i, {cost, x: east}] of stops.entries()) {
        if (cost < 4) { continue; }
        express += (east + i) % 13;
    }
    total += score;
    if (score > longest) { longest = score; }
    checksum = (checksum * 37 + score + express) % 1000003;
}
console.log(total, longest, express, checksum);
