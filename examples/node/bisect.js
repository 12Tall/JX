const table = [];
for (let i = 0; i < 8192; i++) table.push((i >> 2) * 7);
let hits = 0, sum = 0, digest = 0;
for (let i = 0; i < 16384; i++) {
    const query = (i * 7919 + 23) % 16384 - 1024;
    let lo = 0, hi = table.length;
    while (lo < hi) {
        const mid = (lo + hi) >> 1;
        if (table[mid] < query) lo = mid + 1;
        else hi = mid;
    }
    if (lo < table.length && table[lo] === query) hits++;
    sum += lo;
    digest = (digest * 31 + lo) % 1000003;
}
console.log(hits, sum, digest);
