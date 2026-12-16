'use strict';
const { Worker, isMainThread, parentPort, workerData } = require('node:worker_threads');

if (!isMainThread) {
    const { cells, scan, deadline } = workerData;
    for (let i = 0; i < cells.length; i++) {
        if (i % 256 === 0 && performance.now() >= deadline) throw new Error('expired');
        const next = scan ? cells[i] + (i ? cells[i - 1] : 0) : cells[i] * 2 + 1;
        if ((next | 0) !== next) throw new RangeError('i32 overflow');
        cells[i] = next;
    }
    parentPort.postMessage(cells, [cells.buffer]);
} else {
    const deadline = performance.now() + 60000;
    function launch(scan) {
        const cells = Int32Array.from({ length: 8192 }, (_, i) => (i * 19 + 7) % 31);
        const worker = new Worker(__filename, {
            workerData: { cells, scan, deadline }, transferList: [cells.buffer]
        });
        return new Promise(resolve => {
            let row, error;
            worker.once('message', value => { row = value; });
            worker.once('error', failure => { error = failure; });
            worker.once('exit', code => resolve({ code, error, row }));
        });
    }
    async function wait(job) {
        let timer;
        const poll = new Promise(resolve => { timer = setTimeout(resolve, 1000); });
        const outcome = await Promise.race([job, poll]);
        clearTimeout(timer);
        return outcome || job;
    }
    (async () => {
        const jobs = [launch(true), launch(false)];
        let total = 0, digest = 0;
        try {
            for (const job of jobs) {
                const { code, error, row } = await wait(job);
                if (error || code || !row) throw error || new Error('worker failed');
                for (const v of row) {
                    total += v;
                    digest = (digest * 31 + v) % 1000003;
                }
            }
            if (performance.now() >= deadline) throw new Error('expired');
            console.log(total, digest);
        } finally {
            await Promise.all(jobs);
        }
    })();
}
