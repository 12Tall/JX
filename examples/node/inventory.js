// Same input order, one options object for the named fill arguments.
class Bin {
    constructor(stock, sold = 0, missed = 0, cents = 0) {
        this.stock = stock;
        this.sold = sold;
        this.missed = missed;
        this.cents = cents;
    }
    restock(stock) {
        this.stock += stock;
        return this;
    }
    fill({request, price = 11}) {
        const quantity = request < this.stock ? request : this.stock;
        this.stock -= quantity;
        this.sold += quantity;
        this.missed += request - quantity;
        this.cents += quantity * price;
        return this;
    }
    score() { return this.sold + 5 * this.missed + this.cents + this.stock; }
}

const bins = [];
for (let i = 0; i < 8; i++) bins.push(new Bin(3 + i));
let checksum = 0;
for (let n = 0; n < 16384; n++) {
    const bin = bins[(n * 5 + 3) % 8];
    const delivery = (n * 17 + 1) % 13;
    const request = 1 + (n * 23 + 2) % 12;
    const price = 9 + n % 7;
    const score = bin.restock(delivery).fill({price, request}).score();
    checksum = (checksum * 31 + score) % 1000003;
}
let units = 0, missed = 0, cents = 0;
for (const b of bins) {
    units += b.sold;
    missed += b.missed;
    cents += b.cents;
}
console.log(units, missed, cents, bins[0].stock, checksum);
