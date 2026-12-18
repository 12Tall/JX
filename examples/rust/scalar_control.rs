fn advance(mut x: i32) -> i32 {
    for _ in 0..32 {
        x = 3 * x + 1;
        while x >= 32_749 {
            x -= 32_749;
        }
    }
    x
}

fn main() {
    let mut state = 1;
    let mut checksum = 0;
    for _ in 0..32_768 {
        state = advance(state);
        checksum += state;
    }
    println!("{checksum}");
}
