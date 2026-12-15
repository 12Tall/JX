export let created = 0;
export let lineReads = 0;

export function makeOrder(id, lines = 3 + id % 8) {
    created += 1;
    const zone = id % 4;
    return { id, lines, zone, gross: 0, discount: 0, weight: 0, freight: 0 };
}

// Both pricing and shipping visit the same deterministic basket.
export function lineUnits(id, line) {
    lineReads += 1;
    return 1 + (id * 31 + line * 17) % 9;
}
