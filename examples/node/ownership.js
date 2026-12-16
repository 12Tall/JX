// The same four cells move between generations without copying the data.
class Owner {
    constructor(data) {
        this.data = data;
        this.state = 'open';
        this.busy = false;
    }
    borrow(writable) {
        // This workload uses one lease at a time.
        if (this.busy || this.state !== 'open') throw Error('unavailable');
        this.busy = true;
        return new Lease(this, writable);
    }
    transfer(strict) {
        if (this.busy || this.state !== 'open') {
            if (strict) throw Error('cannot transfer');
            return this;
        }
        const next = new Owner(this.data);
        this.data = null;
        this.state = 'transferred';
        return next;
    }
    close() {
        if (this.state === 'transferred') return false;
        if (this.busy) {
            this.state = 'closing';
            return false;
        }
        this.data = null;
        this.state = 'closed';
        return true;
    }
}
class Lease {
    constructor(b, writable) {
        this.b = b;
        this.writable = writable;
    }
    release() {
        if (!this.b) return false;
        this.b.busy = false;
        if (this.b.state === 'closing') this.b.close();
        this.b = null;
        return true;
    }
    read(i) {
        if (!this.b || i < 0 || i >= this.b.data.length) throw Error('invalid read');
        return this.b.data[i];
    }
    write(i, v) {
        if (!this.writable || !this.b || i < 0 || i >= this.b.data.length) throw Error('invalid write');
        this.b.data[i] = v;
    }
}
function relay(b, n) {
    try {
        const w = b.borrow(true);
        try {
            if (b.transfer(false) !== b) return b;
            const i = n % 4;
            w.write(i, w.read(i) + (n * 13 + 7) % 251);
        } finally { w.release(); }
        return b.transfer(n % 2 === 0);
    } finally { b.close(); }
}
let owner = new Owner(new Int32Array(4));
let moved = 0, digest = 0;
for (let n = 0; n < 16384; n++) {
    const sender = owner;
    owner = relay(sender, n);
    if (sender.state === 'transferred') moved++;
    const r = owner.borrow(false);
    try { digest = (digest * 17 + r.read(n % 4)) % 1000003; }
    finally { r.release(); }
}
const last = owner.borrow(false);
console.log(moved, last.read(0), last.read(1), last.read(2), last.read(3), digest);
last.release();
owner.close();
