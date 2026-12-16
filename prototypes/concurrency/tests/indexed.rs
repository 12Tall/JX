//! Differential checks against explicit interval intersection, including
//! indexed write sets, removal by swap, and fallback to overlapping reads.
use jx_concurrency_probe::buffer::{
    Access::{Read, Write},
    Buffer, Error, TaskKey,
};

#[test]
fn disjoint_index_matches_all_pairs_when_slots_move() {
    const SIZE: usize = 512;
    let owner = Buffer::new(&[0; SIZE]);
    let view = owner.view();
    let task = TaskKey::new();
    for count in [15, 16, 31, 32, 33, 64, 127] {
        let mut active = vec![];
        for i in 0..count {
            let start = (i * 83 % 128) * 4;
            let range = start..start + 2;
            let lease = view
                .slice(range.clone())
                .unwrap()
                .borrow_for(&task, Write)
                .unwrap();
            active.push((range, lease));
        }
        for step in 0..count {
            let index = (step * 41 + 7) % active.len();
            let (range, lease) = active.swap_remove(index);
            drop(lease);
            let restored = view.slice(range).unwrap().borrow(Write).unwrap();
            drop(restored);
            for j in 0..48 {
                let at = (step * 233 + j * 11) % SIZE;
                let end = (at + 1 + j % 13).min(SIZE);
                let conflict = active.iter().any(|(r, _)| r.start < end && r.end > at);
                let part = view.slice(at..end).unwrap();
                for mode in [Read, Write] {
                    if !conflict && mode == Read {
                        continue;
                    } // Keep the fast path active.
                    match part.borrow(mode) {
                        Ok(_) => assert!(!conflict),
                        Err(Error::Conflict { .. }) => assert!(conflict),
                        Err(e) => panic!("unexpected error {e:?}"),
                    }
                }
            }
        }
    }
    assert!(owner.try_close());
}

#[test]
fn readers_and_empty_ranges_preserve_exclusivity_after_index_fallback() {
    let b = Buffer::new(&[0; 128]);
    let v = b.view();
    let mut writers: Vec<_> = (0..64)
        .map(|i| v.slice(i * 2..i * 2 + 2).unwrap().borrow(Write).unwrap())
        .collect();
    drop(writers.swap_remove(23));
    let gap = v.slice(46..48).unwrap();
    let a = gap.borrow(Read).unwrap();
    let b2 = gap.borrow(Read).unwrap();
    assert!(matches!(
        v.slice(45..47).unwrap().borrow(Read),
        Err(Error::Conflict { .. })
    ));
    assert!(matches!(gap.borrow(Write), Err(Error::Conflict { .. })));
    drop((a, b2));
    writers.push(gap.borrow(Write).unwrap());
    let empty = v.slice(46..46).unwrap().borrow(Write).unwrap();
    assert!(matches!(gap.borrow(Read), Err(Error::Conflict { .. })));
    drop(writers);
    assert!(!b.try_close());
    drop(empty);
    assert!(b.try_close());
}
