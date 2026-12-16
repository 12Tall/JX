function transfer(a, b, from, to, units) {
    if (a === b && from === to) throw new Error('overlapping entries')
    a[from] -= units
    b[to] += units
    return a[from] + b[to]
}

const bins = [100000, 100000, 100000, 100000, 100000, 100000, 100000, 100000]
const alias = bins
let digest = 0
for (let i = 0; i < 32768; i++) {
    const from = (5 * i + 3) % 8
    const to = (from + 1 + i % 7) % 8
    const pair = transfer(bins, alias, from, to, 1 + i % 13)
    digest = (digest * 31 + pair) % 1000003
}
let total = 0
for (const value of bins) total += value
console.log(bins[0], bins[3], bins[7], total, digest)
