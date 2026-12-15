class PartBin {
    constructor(limit, count) {
        this.limit = limit;
        this.count = count;
    }
    stock(delta) {
        this.count = Math.max(0, Math.min(this.limit, this.count + delta));
        return this.count;
    }
}

class Production {
    constructor() { this.total = 0; }
    record(units) {
        this.total += units;
        return this.total;
    }
}

class AssemblyLine {
    #frames;
    #covers;
    #production;

    constructor(capacity, seed) {
        this.#frames = new PartBin(capacity, seed);
        this.#covers = new PartBin(capacity + 4, seed + 2);
        this.#production = new Production();
    }
    stock(delta) { return this.#frames.stock(delta); }
    coverStock() { return this.#covers.stock(0); }
    record(units) { return this.#production.record(units); }

    assemble(frameDelivery, coverDelivery, demand) {
        const frameCount = this.stock(frameDelivery);
        const coverCount = this.#covers.stock(coverDelivery);
        const built = Math.min(frameCount, coverCount, demand);
        this.#frames.stock(-built);
        this.#covers.stock(-built);
        return built;
    }
}

const lines = [new AssemblyLine(19, 3), new AssemblyLine(19, 3), new AssemblyLine(23, 7), new AssemblyLine(26, 5)];
let unfilled = 0;
let checksum = 0;
for (let n = 0; n < 16384; n++) {
    const line = lines[(n * 3 + 1) % 4];
    const demand = 1 + (n * 11 + 1) % 15;
    const built = line.assemble((n * 13 + 5) % 17, (n * 7 + 3) % 19, demand);
    const total = line.record(built);
    unfilled += demand - built;
    checksum = (checksum * 31 + total + 3 * built) % 1000003;
}
for (const line of lines) console.log(line.record(0), line.stock(0), line.coverStock());
console.log(unfilled, checksum);
