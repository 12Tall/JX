'use strict';
const { Worker, isMainThread, parentPort, workerData } = require('node:worker_threads');

if (!isMainThread) {
    parentPort.once('message', () => {
        const frame = workerData;
        for (let i = 0; i < frame.length; i++) {
            const distance = frame[i] - 128;
            frame[i] = distance * distance;
        }
        parentPort.postMessage(frame, [frame.buffer]);
    });
} else {
    function prepare(channel) {
        const frame = new Int32Array(4096);
        for (let i = 0; i < frame.length; i++) frame[i] = (13 * i + channel * 79) % 257;
        const worker = new Worker(__filename, { workerData: frame, transferList: [frame.buffer] });
        const done = new Promise((resolve, reject) => {
            worker.once('message', resolve);
            worker.once('error', reject);
        });
        const exit = new Promise((resolve, reject) => {
            worker.once('exit', code => code ? reject(new Error('worker failed')) : resolve());
        });
        return { done, exit, start: () => worker.postMessage(true) };
    }
    const [a, b, c, d] = [0, 1, 2, 3].map(prepare);
    Promise.race([b.done, c.done]).then(a.start);
    a.done.then(b.start);
    Promise.all([a.done, b.done]).then(d.start);
    c.start();
    const jobs = [d, a, b, c];
    Promise.all(jobs.map(job => job.done)).then(async frames => {
        let total = 0, digest = 0;
        for (const frame of frames) {
            for (const v of frame) {
                total += v;
                digest = (digest * 17 + v) % 1000003;
            }
        }
        await Promise.all(jobs.map(job => job.exit));
        console.log(total, digest);
    });
}
