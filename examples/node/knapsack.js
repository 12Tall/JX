const best = [];
for (let i = 0; i <= 1024; i++) best.push(0);
for (let i = 0; i < 128; i++) {
    const weight = 1 + (i * 37 + 9) % 97;
    const value = 1 + (i * 53 + 11) % 211;
    for (let j = 1024; j >= weight; j--) {
        const take = best[j - weight] + value;
        if (take > best[j]) best[j] = take;
    }
}
let digest = 0;
for (const x of best) digest = (digest * 31 + x) % 1000003;
console.log(best[64], best[512], best[1024], digest);
