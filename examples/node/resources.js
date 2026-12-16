// Same synchronous admission and close protocol, with explicit finally blocks.
class BufferPair {
    constructor() {
        this.data = new Int32Array(2);
        this.state = 'open';
        this.users = 0; // -1 for an exclusive writer
    }
    borrow(write) {
        if (this.state !== 'open' || this.users < 0 || (write && this.users)) throw Error('busy');
        this.users += write ? -1 : 1;
        return new Lease(this, write);
    }
    tryClose() {
        return this.users === 0 && this.close();
    }
    close() {
        if (this.users) {
            this.state = 'closing';
            return false;
        }
        this.data = null;
        this.state = 'closed';
        return true;
    }
}
class Lease {
    constructor(owner, writable) {
        this.owner = owner;
        this.writable = writable;
    }
    release() {
        const b = this.owner;
        if (!b) return false;
        this.owner = null;
        b.users += this.writable ? 1 : -1;
        if (!b.users && b.state === 'closing') b.close();
        return true;
    }
    read(i) {
        if (!this.owner || i < 0 || i >= this.owner.data.length) throw Error('invalid read');
        return this.owner.data[i];
    }
    write(i, n) {
        if (!this.writable || !this.owner || i < 0 || i >= this.owner.data.length) throw Error('invalid write');
        return this.owner.data[i] = n;
    }
}
function consume(b, n) {
    const w = b.borrow(true);
    try {
        w.write(0, (n * 17 + 5) % 997);
        w.write(1, (n * 31 + 3) % 991);
    } finally { w.release(); }
    const a = b.borrow(false);
    try {
        if (b.tryClose()) return -1;
        const c = b.borrow(false);
        try {
            if (b.close() || b.state !== 'closing') return -1;
            return a.read(0) * 3 + c.read(1) * 7;
        } finally { c.release(); }
    } finally { a.release(); }
}
let closed = 0, digest = 0;
for (let n = 0; n < 8192; n++) {
    const b = new BufferPair();
    const score = consume(b, n);
    if (b.state === 'closed') closed++;
    digest = (digest * 37 + score) % 1000003;
}
console.log(closed, digest);
