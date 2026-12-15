// Run this exact file in both JX and Node.js (1,028,457 calls).
function fib(n) {
    return n < 2 ? n : fib(n - 1) + fib(n - 2);
}

console.log(fib(28));
