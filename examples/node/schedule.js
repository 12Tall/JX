// Use JS options objects for the equivalent named arguments and defaults.
class Job {
    constructor({id, ready = id * 3, duration = 2 + id * 17 % 23, urgent = false}) {
        this.id = id;
        this.ready = ready;
        this.duration = duration;
        this.urgent = urgent;
    }
}

function finish(job, {available, setup = 1, extra = 0}) {
    const start = job.ready > available ? job.ready : available;
    return start + setup + job.duration + extra;
}

let free = [0, 0, 0, 0];
let late = 0;
let backlog = 0;
let checksum = 0;
for (let id = 0; id < 16384; id++) {
    const job = id % 11 === 0
        ? new Job({id, urgent: true, duration: 5 + id % 7})
        : new Job({urgent: id % 13 === 0, id});
    let best = 0;
    for (let i = 1; i < free.length; i++) {
        if (free[i] < free[best]) { best = i; }
    }
    const wait = free[best] > job.ready ? free[best] - job.ready : 0;
    const done = finish(job, {extra: job.urgent ? 0 : job.id % 3, available: free[best]});
    free[best] = done;
    backlog += wait;
    if (job.urgent) { if (wait > 5) { late++; } }
    checksum = (checksum * 31 + done * 4 + best) % 1000003;
}
console.log(late, backlog, checksum, free[0], free[1], free[2], free[3]);
