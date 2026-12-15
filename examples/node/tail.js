// Node.js cannot reuse a million mutual tail-call frames. Model the
// same transitions between even and odd with a loop, not recursion.
function even(n) {
    let isEven = true;
    while (n > 0) {
        isEven = !isEven;
        n -= 1;
    }
    return isEven;
}

console.log(even(1000000));
