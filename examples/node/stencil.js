// Same periodic 2D smoothing and traversal as bench/stencil.jx.
function grid(size) {
    const rows = [];
    for (let y = 0; y < size; y++) {
        const row = [];
        for (let x = 0; x < size; x++) {
            row.push((x * 31 + y * 47 + x * y) % 256);
        }
        rows.push(row);
    }
    return rows;
}

function wrap(i, size) { return (i + size) % size; }

const size = 24;
const kernel = [[1, 2, 1], [2, 4, 2], [1, 2, 1]];
let current = grid(size);
let next = grid(size);
let passes = [];
let pass = 0;
while (pass < 12) {
    let sum = 0;
    for (let y = 0; y < size; y++) {
        for (let x = 0; x < size; x++) {
            let weighted = 0;
            for (let j = 0; j < 3; j++) {
                const row = current[wrap(y + j - 1, size)];
                for (let i = 0; i < 3; i++) {
                    weighted += row[wrap(x + i - 1, size)] * kernel[j][i];
                }
            }
            next[y][x] = (weighted + 8) >> 4;
            sum += next[y][x];
        }
    }
    passes.push(sum);
    [current, next] = [next, current];
    pass++;
}
let digest = 0;
while (passes.length > 0) {
    digest = (digest * 17 + passes.pop()) % 1_000_003;
}
console.log(digest, current[0][0], current[5][7], current[23][23], passes.length);
