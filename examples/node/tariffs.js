// Same usage records, tariff rules, and quote count as bench/tariffs.jx.
class Tariff {
    constructor(connection, lowRate = 11) {
        this.connection = connection;
        this.lowRate = lowRate;
    }
    energy(units, peak) {
        const low = units < 128 ? units : 128;
        const high = units > 320 ? units - 320 : 0;
        const middle = units - low - high;
        return low * this.lowRate + middle * (this.lowRate + 5) + high * (this.lowRate + 12);
    }
    bill(units, peak) {
        return this.connection + this.energy(units, peak);
    }
}

class PeakTariff extends Tariff {
    constructor(connection, peakRate, lowRate = 11) {
        super(connection, lowRate);
        this.peakRate = peakRate;
    }
    energy(units, peak) {
        return super.energy(units, peak) + peak * this.peakRate;
    }
}

class SaverTariff extends PeakTariff {
    constructor(connection, peakRate, lowRate = 9, credit = 4) {
        super(connection, peakRate, lowRate);
        this.credit = credit;
    }
    energy(units, peak) {
        const offPeak = units - peak;
        const eligible = offPeak < 96 ? offPeak : 96;
        return super.energy(units, peak) - eligible * this.credit;
    }
}

const basic = new Tariff(145);
const peakPlan = new PeakTariff(95, 5);
const saver = new SaverTariff(125, 8);
let basicTotal = 0;
let peakTotal = 0;
let saverTotal = 0;
let maxSaver = 0;
let checksum = 0;
for (let n = 0; n < 65536; n++) {
    const units = (n * 73 + 19) % 641;
    const peak = (n * 29 + 7) % (units + 1);
    const a = basic.bill(units, peak);
    const b = peakPlan.bill(units, peak);
    const c = saver.bill(units, peak);
    basicTotal += a;
    peakTotal += b;
    saverTotal += c;
    if (c > maxSaver) { maxSaver = c; }
    checksum = (checksum * 31 + a + 3 * b + 7 * c) % 1000003;
}
console.log(basicTotal, peakTotal, saverTotal, maxSaver, checksum);
