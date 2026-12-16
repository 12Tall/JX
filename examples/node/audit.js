'use strict';
const { Worker, isMainThread, parentPort, workerData } = require('node:worker_threads');

if (!isMainThread) {
    const { cells, scan } = workerData;
    parentPort.once('message', () => {
        let sum = 0;
        for (let i = 0; i < cells.length; i++) {
            const x = cells[i];
            if (scan) {
                sum += x;
                cells[i] = sum;
            } else {
                cells[i] = x < 0 ? 0 : 2 * x + 1;
            }
        }
        parentPort.postMessage(cells, [cells.buffer]);
    });
} else {
    function plan(cells, scan) {
        const thread = new Worker(__filename, {
            workerData: { cells, scan }, transferList: [cells.buffer]
        });
        const result = new Promise((resolve, reject) => {
            thread.once('message', resolve);
            thread.once('error', reject);
        });
        const exit = new Promise((resolve, reject) => {
            thread.once('exit', code => code === 0 ? resolve() : reject(new Error('worker failed')));
        });
        return { start: () => thread.postMessage(true), result, exit };
    }
    function prepare(channel) {
        const cells = new Int32Array(4096);
        for (let i = 0; i < cells.length; i++) cells[i] = (i + channel * 11) % 61 - 9;
        return plan(cells, false);
    }
    async function run() {
        const tasks = [0, 1, 2, 3].map(prepare);
        const [a, b, c, d] = tasks;
        Promise.race([b.result, c.result]).then(a.start);
        a.result.then(b.start);
        Promise.all([a.result, b.result]).then(d.start);
        c.start();
        await d.result;
        const scans = [];
        for (const task of tasks) {
            await task.exit;
            const scan = plan(await task.result, true);
            scan.start();
            scans.push(scan);
        }
        let total = 0, digest = 0;
        for (const scan of scans) {
            const sums = await scan.result;
            await scan.exit;
            total += sums[4095];
            for (const sum of sums) digest = (31 * digest + sum) % 1000003;
        }
        console.log(total, digest);
    }
    run().catch(err => { console.error(err); process.exit(1); });
}
