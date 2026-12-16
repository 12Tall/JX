// Single-threaded reference for the same bounded delivery workload.
function packet(value) {
    const data = new Int32Array(1);
    data[0] = value;
    return {data};
}
function submit(q, source) {
    const t = {status: 'full', slot: null};
    if (q.pending) return t;
    if (!source.data) throw Error('invalid packet');
    t.status = 'queued';
    t.slot = q;
    q.pending = {ticket: t, data: source.data};
    source.data = null;
    return t;
}
function cancel(t) {
    if (!t.slot || t.slot.pending?.ticket !== t) return false;
    t.slot.pending = null;
    t.slot = null;
    t.status = 'cancelled';
    return true;
}
function take(q) {
    if (!q.pending) throw Error('empty');
    const {ticket, data} = q.pending;
    q.pending = null;
    ticket.slot = null;
    ticket.status = 'received';
    return data[0];
}
const q = {pending: null};
let received = 0, cancelled = 0, full = 0, digest = 0;
for (let n = 0; n < 8192; n++) {
    const t = submit(q, packet((n * 17 + 9) % 997));
    const second = packet((n * 29 + 5) % 991);
    const attempt = submit(q, second);
    if (attempt.status === 'full') full++;
    if (n % 3 === 0) {
        if (cancel(t)) cancelled++;
    } else {
        digest = (digest * 37 + take(q)) % 1000003;
        received++;
    }
    const retry = submit(q, second);
    if (cancel(t)) cancelled++;
    digest = (digest * 37 + take(q)) % 1000003;
    if (retry.status === 'received') received++;
}
console.log(received, cancelled, full, digest);
