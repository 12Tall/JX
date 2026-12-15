// Run this exact loop in both JX and Node.js. It also serves as the
// Node.js counterpart to the mutual tail calls in ../tail.jx.
function even(n) {
    let isEven = true;
    while (n > 0) {
        isEven = !isEven;
        n -= 1;
    }
    return isEven;
}

console.log(even(1000000));
