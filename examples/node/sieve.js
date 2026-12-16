const n = 65536, bits = [];
for (let i = 0; i < 2048; i++) bits.push(0);
for (let p = 2; p * p < n; p++) {
    if ((bits[p >> 5] & (1 << (p & 31))) === 0) {
        for (let j = p * p; j < n; j += p) bits[j >> 5] |= 1 << (j & 31);
    }
}
let count = 0, sum = 0, digest = 0;
for (let p = 2; p < n; p++) {
    if ((bits[p >> 5] & (1 << (p & 31))) === 0) {
        count++;
        sum += p;
        digest = (digest * 31 + p) % 1000003;
    }
}
console.log(count, sum, digest);
