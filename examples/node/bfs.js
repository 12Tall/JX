const n = 16384, dist = [], queue = [0];
for (let i = 0; i < n; i++) dist.push(-1);
dist[0] = 0;
let head = 0;
while (head < queue.length) {
    const u = queue[head++];
    const edges = [(u + 1) % n, (u * 5 + 17) % n, (u * 31 + 7) % n];
    for (let k = 0; k < 3; k++) {
        const v = edges[k];
        if (dist[v] < 0) {
            dist[v] = dist[u] + 1;
            queue.push(v);
        }
    }
}
let sum = 0, digest = 0;
for (let i = 0; i < n; i++) {
    sum += dist[i];
    digest = (digest * 31 + dist[i]) % 1000003;
}
console.log(head, dist[queue[head - 1]], sum, digest);
