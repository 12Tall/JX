function put(free, slot) {
    return free.push(slot);
}

function batch(free, n) {
    const first = free.pop();
    try {
        if (n % 5 === 0) {
            return first + n;
        }
        const second = free.pop();
        try {
            return first * n + second;
        } finally {
            put(free, second);
        }
    } finally {
        put(free, first);
    }
}

const free = [3, 5, 7];
let digest = 0;
for (let n = 0; n < 16384; n++) {
    const result = batch(free, n);
    digest = (digest * 31 + result) % 1000003;
}
console.log(free.length, free[0], free[1], free[2], digest);
