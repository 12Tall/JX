fn main() {
    const N: usize = 65_536;
    let mut bits = [0_u32; N / 32];
    let mut p = 2;
    while p * p < N {
        if bits[p >> 5] & (1 << (p & 31)) == 0 {
            for j in (p * p..N).step_by(p) {
                bits[j >> 5] |= 1 << (j & 31);
            }
        }
        p += 1;
    }
    let mut count = 0;
    let mut sum = 0;
    let mut digest = 0;
    for p in 2..N {
        if bits[p >> 5] & (1 << (p & 31)) == 0 {
            count += 1;
            sum += p as i32;
            digest = (digest * 31 + p as i32) % 1_000_003;
        }
    }
    println!("{count} {sum} {digest}");
}
