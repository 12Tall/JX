//! Optional Linux host services. No shell, filenames, user code or user
//! data in arguments. The provider consumes stdin before writing stdout.
use super::Result;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SOURCE: &str = include_str!("provider.py");
const UNAVAILABLE: &str = "requires /usr/bin/python3 and the optional standard library provider";
const FAILED: &str = "host provider failed";

pub(super) fn run(op: &'static str, data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut command = Command::new("/usr/bin/python3");
    command
        .env_clear()
        .current_dir("/")
        .args(["-I", "-S", "-B", "-c", SOURCE, op])
        .arg(limit.to_string());
    invoke(command, data, limit, Duration::from_secs(5))
}

fn invoke(mut command: Command, data: &[u8], limit: usize, timeout: Duration) -> Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| UNAVAILABLE)?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    // A pipe can hold less than one snapshot. Service the pipes on a scoped
    // worker so the deadline also applies if the child stops reading.
    std::thread::scope(|scope| {
        let pump = std::thread::Builder::new().spawn_scoped(scope, move || {
            let write = input.write_all(data);
            drop(input);
            let mut bytes = Vec::new();
            output
                .take(limit as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| FAILED)?;
            write.map_err(|_| FAILED)?;
            Ok(bytes)
        });
        let stop = |child: &mut std::process::Child| {
            let _ = child.kill();
            let _ = child.wait();
        };
        let Ok(pump) = pump else {
            stop(&mut child);
            return Err(FAILED);
        };
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if start.elapsed() < timeout => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                result => {
                    stop(&mut child);
                    return Err(if result.is_err() {
                        FAILED
                    } else {
                        "host provider timeout"
                    });
                }
            }
        };
        let response = pump.join().map_err(|_| FAILED)?;
        match status.code() {
            Some(0) => {
                let bytes = response?;
                if bytes.len() > limit {
                    Err("provider output limit exceeded")
                } else {
                    Ok(bytes)
                }
            }
            Some(20) => Err(UNAVAILABLE),
            Some(21) => Err("expected one complete gzip member"),
            Some(22) => Err("provider output limit exceeded"),
            Some(23) => Err("invalid SQLite register snapshot"),
            _ => Err(FAILED),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_provider_timeout_and_output_cap_are_distinct() {
        let timeout = Duration::from_secs(5);
        let missing = Command::new("/dev/null/missing");
        assert_eq!(invoke(missing, b"", 0, timeout), Err(UNAVAILABLE));
        let mut slow = Command::new("/bin/sleep");
        slow.arg("30");
        assert_eq!(
            invoke(slow, &[0; 131072], 1, Duration::from_millis(20)),
            Err("host provider timeout")
        );
        let mut large = Command::new("/usr/bin/printf");
        large.arg("12345");
        assert_eq!(
            invoke(large, b"", 4, timeout),
            Err("provider output limit exceeded")
        );
    }
}
