'use strict';
const { Worker, isMainThread, parentPort, workerData } = require('node:worker_threads');

function magnitude(x) {
    if (x < 0) return -x;
    return x;
}
function clip(x) {
    if (x > 1000) return 1000;
    return x;
}
function calibrate(x) {
    const missing = x < -480;
    if (missing) return 0;
    const strength = magnitude(x - 11);
    if (strength < 20) return 0;
    return clip(strength * 3 + 7);
}

if (!isMainThread) {
    const cells = workerData;
    for (let i = 0; i < cells.length; i++) cells[i] = calibrate(cells[i]);
    parentPort.postMessage(cells, [cells.buffer]);
} else {
    function launch(sensor) {
        const cells = new Int32Array(8192);
        for (let i = 0; i < cells.length; i++) cells[i] = (37 * i + 83 * sensor) % 1009 - 504;
        const worker = new Worker(__filename, { workerData: cells, transferList: [cells.buffer] });
        return new Promise((resolve, reject) => {
            let row;
            worker.once('message', result => { row = result; });
            worker.once('error', reject);
            worker.once('exit', code => {
                if (code || !row) reject(new Error('worker failed'));
                else resolve(row);
            });
        });
    }
    Promise.all([launch(0), launch(1)]).then(rows => {
        let zero = 0, clipped = 0, total = 0, digest = 0;
        for (const row of rows) {
            for (const value of row) {
                if (value === 0) zero++;
                if (value === 1000) clipped++;
                total += value;
                digest = (digest * 31 + value) % 1000003;
            }
        }
        console.log(zero, clipped, total, digest);
    });
}
