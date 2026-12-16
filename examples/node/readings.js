function sample(m, weights, i) {
    const weight = weights[i % 4]
    m.count += 1
    m.total += (i * 17 + 3) % 101 * weight
    return m.count + m.total
}

const a = { count: 0, total: 0 }
const b = { count: 0, total: 0 }
const weights = [1, 3, 5, 7]
let checksum = 0
for (let i = 0; i < 16384; i++) {
    const reading = sample(i % 3 === 0 ? a : b, weights, i)
    checksum = (checksum * 31 + reading) % 1000003
}
console.log(a.count, a.total, b.count, b.total, checksum)
