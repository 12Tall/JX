const n = 48, a = [], b = [];
for (let i = 0; i < n * n; i++) {
    a.push((i * 17 + 3) % 97);
    b.push((i * 29 + 5) % 89);
}
let trace = 0, sum = 0, digest = 0;
for (let i = 0; i < n; i++) {
    for (let j = 0; j < n; j++) {
        let dot = 0;
        for (let k = 0; k < n; k++) dot += a[i * n + k] * b[k * n + j];
        if (i === j) trace += dot;
        sum += dot;
        digest = (digest * 31 + dot) % 1000003;
    }
}
console.log(trace, sum, digest);
