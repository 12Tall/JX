class SumMeter {
    constructor(total) { this.total = total; }
    sample(x) {
        this.total += x;
        return this.total;
    }
}

class GainMeter {
    constructor(total, gain) {
        this.total = total;
        this.gain = gain;
    }
    sample(x) {
        this.total += x * this.gain;
        return this.total;
    }
}

class PulseMeter {
    constructor(total) { this.total = total; }
    sample(x) {
        const pulse = x % 7;
        this.total += pulse * pulse;
        return this.total;
    }
}

function sample(m, x) { return m.sample(x); }

const probe = new SumMeter(3).sample(11) + 3 * new GainMeter(5, 3).sample(13) + 7 * new PulseMeter(7).sample(17);
const meters = [new SumMeter(3), new GainMeter(5, 3), new PulseMeter(7)];
let checksum = 0;
for (let n = 0; n < 65536; n++) {
    const slot = (n * 7 + n % 5) % 3;
    const x = 1 + (n * 17 + 11) % 97;
    const y = 1 + (n * 29 + 7) % 89;
    const first = meters[slot].sample(x);
    const second = sample(meters[slot], y);
    checksum = (checksum * 31 + first + 3 * second) % 1000003;
}
console.log(probe, sample(meters[0], 0), sample(meters[1], 0), sample(meters[2], 0), checksum);
