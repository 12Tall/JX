function sift(a, start, end) {
    let root = start;
    const key = a[root];
    while (root * 2 + 1 < end) {
        let child = root * 2 + 1;
        if (child + 1 < end && a[child] < a[child + 1]) child++;
        if (key >= a[child]) break;
        a[root] = a[child];
        root = child;
    }
    a[root] = key;
}

const n = 8192, keys = [];
let seed = 17;
for (let i = 0; i < n; i++) {
    seed = (seed * 25173 + 13849) & 65535;
    keys.push(seed % 2047);
}
for (let i = (n >> 1) - 1; i >= 0; i--) sift(keys, i, n);
for (let end = n - 1; end > 0; end--) {
    const top = keys[0];
    keys[0] = keys[end];
    keys[end] = top;
    sift(keys, 0, end);
}
let digest = 0;
for (const key of keys) digest = (digest * 31 + key) % 1000003;
console.log(keys[0], keys[n >> 1], keys[n - 1], digest);
