function advance(x) {
    for (let i = 0; i < 32; ++i) {
        x = 3 * x + 1;
        while (x >= 32749) x -= 32749;
    }
    return x;
}

let state = 1, checksum = 0;
for (let i = 0; i < 32768; ++i) {
    state = advance(state);
    checksum += state;
}
console.log(checksum);
