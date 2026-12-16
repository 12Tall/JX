function sweep(data, src, dst, round) {
    let sum = 0;
    for (let i = 0; i < 8; i++) {
        const next = (i + 1) % 8;
        const value = (3 * data[src + i] + data[src + next] + round) % 65521;
        data[dst + i] = value;
        sum += value;
    }
    return sum;
}

const data = [2, 3, 5, 7, 11, 13, 17, 19, 0, 0, 0, 0, 0, 0, 0, 0];
let checksum = 0;
for (let round = 0; round < 8192; round++) {
    const src = (round % 2) * 8;
    const sum = sweep(data, src, 8 - src, round);
    checksum = (31 * checksum + sum) % 1000003;
}
console.log(data[0], data[7], data[8], data[15], checksum);
