'use strict';
const { Worker, isMainThread, parentPort, workerData } = require('node:worker_threads');

if (!isMainThread) {
    const a = workerData;
    for (let i = 1; i < a.length; i++) {
        const sum = a[i - 1] + a[i];
        if (sum < -2147483648 || sum > 2147483647) throw new RangeError('i32 overflow');
        a[i] = sum;
    }
    parentPort.postMessage(a, [a.buffer]);
} else {
    function launch(k) {
        const a = new Int32Array(8192);
        for (let i = 0; i < a.length; i++) a[i] = (i * 17 + k * 13) % 97 - 46;
        return new Promise((resolve, reject) => {
            const w = new Worker(__filename, { workerData: a, transferList: [a.buffer] });
            let result;
            w.once('message', a => { result = a; });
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
            for (const x of row) digest = (digest * 31 + 1000003 + x) % 1000003;
            total += row[8191];
        }
        console.log(total, digest);
    });
}
