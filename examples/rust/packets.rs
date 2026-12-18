fn main() {
    let mut state = 0x1357_9bdf_u32;
    let mut checksum = 0_u32;
    let mut accepted = 0;
    let mut balance = 0;
    for _ in 0..65_536 {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let mut payload = state & 0xffff;
        match state >> 30 {
            0 => continue,
            1 => payload = (payload & !0xf0) | 15,
            2 => payload |= 15,
            _ => payload >>= 3,
        }
        accepted += 1;
        // Sign-extend the high byte of the 16-bit payload.
        balance += i32::from((payload >> 8) as i8);
        checksum = checksum.rotate_left(5) ^ payload;
    }
    println!("{accepted} {balance} {} {}", checksum as i32, state as i32);
}
