//! Pure scalar machine shared by JXB and the standalone worker adapter.
//! The compiler inlines at most 64 nodes. Branches only move forward.
//! No JX heap addresses, dynamic calls or allocations enter this machine.
const OVERFLOW: u32 = 3;
const REMAINDER: u32 = 4;

pub fn eval(input: i32, code: &[i32]) -> Result<i32, u32> {
    let mut stack = [0i32; 65];
    let mut locals = [0i32; 65];
    stack[0] = input;
    let mut size = 1usize;
    let mut pc = 0usize;
    while pc < code.len() {
        let op = code[pc];
        pc += 1;
        match op {
            0 if size == 1 => return Ok(stack[0]),
            1..=3 => {
                let arg = *code.get(pc).ok_or(OVERFLOW)?;
                pc += 1;
                if op == 3 {
                    size = size.checked_sub(1).ok_or(OVERFLOW)?;
                    *locals.get_mut(arg as usize).ok_or(OVERFLOW)? = stack[size];
                } else {
                    *stack.get_mut(size).ok_or(OVERFLOW)? = if op == 1 {
                        arg
                    } else {
                        *locals.get(arg as usize).ok_or(OVERFLOW)?
                    };
                    size += 1;
                }
            }
            4 if size > 0 => stack[size - 1] = stack[size - 1].checked_neg().ok_or(OVERFLOW)?,
            5 | 6 => {
                let target = *code.get(pc).ok_or(OVERFLOW)? as usize;
                pc += 1;
                if target < pc || target >= code.len() {
                    return Err(OVERFLOW);
                }
                if op == 6 {
                    size = size.checked_sub(1).ok_or(OVERFLOW)?;
                    if stack[size] != 0 {
                        continue;
                    }
                }
                pc = target;
            }
            7..=19 if size >= 2 => {
                size -= 1;
                let (a, b) = (stack[size - 1], stack[size]);
                stack[size - 1] = match op {
                    7 => a.checked_add(b).ok_or(OVERFLOW)?,
                    8 => a.checked_sub(b).ok_or(OVERFLOW)?,
                    9 => a.checked_mul(b).ok_or(OVERFLOW)?,
                    10 if b == 0 => return Err(REMAINDER),
                    10 => a.checked_rem(b).ok_or(OVERFLOW)?,
                    11 => a & b,
                    12 => a | b,
                    13 => a ^ b,
                    14 => i32::from(a == b),
                    15 => i32::from(a != b),
                    16 => i32::from(a < b),
                    17 => i32::from(a <= b),
                    18 => i32::from(a > b),
                    _ => i32::from(a >= b),
                };
            }
            _ => return Err(OVERFLOW),
        }
    }
    Err(OVERFLOW)
}
