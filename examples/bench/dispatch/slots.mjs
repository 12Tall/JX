export class Dock {
    constructor() { this.shipped = 0; }
}

export function take(stock, i, n) { stock[i] -= n; }
export function put(dock, n) { dock.shipped += n; }
