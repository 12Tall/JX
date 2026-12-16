//! Managed locks for synchronous, non-blocking critical sections.

use std::cell::Cell as Flag;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static IN_SYNC: Flag<bool> = const { Flag::new(false) };
}

/// A managed resource whose lock identity does not change when it moves.
pub struct Cell<T> {
    id: usize,
    value: Mutex<T>,
}

impl<T> Cell<T> {
    pub fn new(value: T) -> Self {
        // `try_update` is not available on Rust 1.88.
        #[allow(deprecated)]
        let id = NEXT_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("managed lock IDs exhausted");
        Self {
            id,
            value: Mutex::new(value),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockError {
    Duplicate,
    Nested,
    Poisoned,
}

/// Whether the current thread is executing a `sync` callback.
pub fn in_sync() -> bool {
    IN_SYNC.get()
}

struct SyncScope;

impl Drop for SyncScope {
    fn drop(&mut self) {
        IN_SYNC.set(false);
    }
}

fn lock_order<T>(cells: &[&Cell<T>]) -> Result<Vec<usize>, LockError> {
    let mut order: Vec<_> = (0..cells.len()).collect();
    order.sort_unstable_by_key(|&i| cells[i].id);
    if order
        .windows(2)
        .any(|pair| cells[pair[0]].id == cells[pair[1]].id)
    {
        return Err(LockError::Duplicate);
    }
    Ok(order)
}

/// Acquires all locks in stable ID order and passes values in caller order.
///
/// The callback must not block or suspend. Panics propagate and poison the
/// held mutexes under the standard library's mutex poisoning rules.
pub fn sync<T, R>(
    cells: &[&Cell<T>],
    run: impl FnOnce(&mut [&mut T]) -> R,
) -> Result<R, LockError> {
    if in_sync() {
        return Err(LockError::Nested);
    }

    IN_SYNC.set(true);
    let _scope = SyncScope;

    // Keep the common one/two-resource cases on the stack. In particular,
    // don't allocate a permutation, guards and a reference list per transfer.
    match cells {
        [cell] => {
            let mut guard = cell.value.lock().map_err(|_| LockError::Poisoned)?;
            return Ok(run(&mut [&mut *guard]));
        }
        [a, b] => {
            if a.id == b.id {
                return Err(LockError::Duplicate);
            }
            let reverse = a.id > b.id;
            let (first, second) = if reverse { (b, a) } else { (a, b) };
            let mut low = first.value.lock().map_err(|_| LockError::Poisoned)?;
            let mut high = second.value.lock().map_err(|_| LockError::Poisoned)?;
            let mut values = [&mut *low, &mut *high];
            if reverse {
                values.swap(0, 1);
            }
            return Ok(run(&mut values));
        }
        _ => {}
    }
    let order = lock_order(cells)?;
    let mut guards = Vec::with_capacity(order.len());
    for i in order {
        let guard = cells[i].value.lock().map_err(|_| LockError::Poisoned)?;
        guards.push((i, guard));
    }
    guards.sort_unstable_by_key(|(i, _)| *i);
    let mut values: Vec<_> = guards.iter_mut().map(|(_, guard)| &mut **guard).collect();

    Ok(run(&mut values))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::catch_unwind;
    use std::sync::Barrier;
    use std::thread;

    #[test]
    fn inverse_transfers() {
        let a = Cell::new(1000);
        let b = Cell::new(1000);
        let start = Barrier::new(2);
        thread::scope(|scope| {
            for pair in [[&a, &b], [&b, &a]] {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    for _ in 0..1000 {
                        sync(&pair, |values| {
                            *values[0] -= 1;
                            *values[1] += 1;
                        })
                        .unwrap();
                    }
                });
            }
        });
        assert_eq!(sync(&[&a, &b], |v| (*v[0], *v[1])), Ok((1000, 1000)));
    }

    #[test]
    fn stable_order_and_caller_order() {
        let first = Cell::new(1);
        let second = Cell::new(2);
        let [second, first] = [second, first];
        assert_eq!(lock_order(&[&first, &second]), Ok(vec![0, 1]));
        assert_eq!(lock_order(&[&second, &first]), Ok(vec![1, 0]));
        assert_eq!(sync(&[&second, &first], |v| (*v[0], *v[1])), Ok((2, 1)));
    }

    #[test]
    fn stack_and_general_paths_preserve_order_and_reject_duplicates() {
        let a = Cell::new(1);
        let b = Cell::new(2);
        let c = Cell::new(3);
        assert_eq!(sync(&[&a], |v| *v[0]), Ok(1));
        assert_eq!(
            sync(&[&c, &a, &b], |v| (*v[0], *v[1], *v[2])),
            Ok((3, 1, 2))
        );
        assert_eq!(sync(&[&c, &a, &c], |_| ()), Err(LockError::Duplicate));
        assert!(!in_sync());
    }

    #[test]
    fn duplicates_and_indirect_nesting_are_rejected() {
        fn indirect(other: &Cell<()>) -> Result<(), LockError> {
            sync(&[other], |_| panic!("nested callback ran"))
        }

        let a = Cell::new(0);
        let b = Cell::new(());
        assert_eq!(
            sync(&[&a, &a], |_| panic!("duplicate callback ran")),
            Err::<(), _>(LockError::Duplicate)
        );
        assert!(!in_sync());
        sync(&[&a], |_| {
            assert!(in_sync());
            assert_eq!(indirect(&b), Err(LockError::Nested));
            assert!(in_sync());
        })
        .unwrap();
        assert!(!in_sync());
    }

    #[test]
    fn panic_and_poison_release_all_locks() {
        let clean = Cell::new(0);
        let a = Cell::new(1);
        let b = Cell::new(2);
        assert!(catch_unwind(|| sync(&[&b, &a], |_| panic!("callback panic"))).is_err());
        assert!(!in_sync());
        for poisoned in [&a, &b] {
            assert_eq!(
                sync(&[poisoned, &clean], |_| panic!("poisoned callback ran")),
                Err::<(), _>(LockError::Poisoned),
            );
            assert!(!in_sync());
            assert_eq!(sync(&[&clean], |v| *v[0]), Ok(0));
        }
    }
}
