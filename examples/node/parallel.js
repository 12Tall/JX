'use strict';
const { Worker, isMainThread, parentPort, workerData } = require('node:worker_threads');

if (isMainThread) {
    function launch(k) {
        const a = new Int32Array(8192);
        for (let i = 0; i < a.length; i++) a[i] = (37 * i + 17 * k) % 1009 - 504;
        return new Promise((resolve, reject) => {
            const w = new Worker(__filename, { workerData: { k, a }, transferList: [a.buffer] });
            let result;
            w.once('message', row => { result = row; });
            w.once('error', reject);
            w.once('exit', code => {
                if (code || !result) reject(new Error('worker failed'));
                else resolve(result);
            });
        });
    }
    Promise.all([0, 1, 2, 3].map(launch)).then(rows => {
        let total = 0, digest = 0;
        for (const row of rows) {
            for (const value of row) {
                total += value;
                digest = (digest * 31 + 1000003 + value) % 1000003;
            }
        }
        console.log(total, digest);
    });
} else {
    const { k, a } = workerData;
    const transform = [x => Math.min(250, Math.max(-250, x)), x => x * x,
                       x => x * 7 + 13, Math.abs][k];
    for (let i = 0; i < a.length; i++) {
        const value = transform(a[i]);
        if ((value | 0) !== value) throw new RangeError('i32 overflow');
        a[i] = value;
    }
    parentPort.postMessage(a, [a.buffer]);
}
