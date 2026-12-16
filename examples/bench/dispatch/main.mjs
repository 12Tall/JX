import { Dock as Port, take, put as credit } from './slots.mjs';

function ship(port, stock, i, requested) {
    const count = Math.min(stock[i], requested);
    take(stock, i, count);
    credit(port, count);
    return stock[i] + port.shipped;
}

const east = new Port(), west = new Port();
const stock = [12000, 16000, 20000, 24000];
let checksum = 0;
for (let i = 0; i < 16384; ++i) {
    const result = ship(i % 5 < 2 ? east : west, stock, i % 4, 1 + i % 9);
    checksum = (checksum * 31 + result) % 1000003;
}
console.log(east.shipped, west.shipped, ...stock, checksum);
