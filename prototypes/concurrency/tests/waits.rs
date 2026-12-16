use jx_concurrency_probe::graph::{Dependency, Graph, Mode, Reject, Wait};
use std::sync::{Barrier, Mutex};
use std::thread;

// Independent oracle: can the 3 tasks finish in ANY of the six possible
// orders? Bit 3 encodes ANY; bits 0..2 encode the required task IDs.
fn viable(spec: [u8; 3]) -> bool {
    [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ]
    .iter()
    .any(|order| {
        let mut done = 0;
        for &i in order {
            let deps = spec[i] & 7;
            let ready = if spec[i] & 8 != 0 {
                deps & done != 0
            } else {
                deps & done == deps
            };
            if !ready {
                return false;
            }
            done |= 1 << i;
        }
        true
    })
}

fn build(code: u8) -> Wait<'static> {
    Wait {
        mode: if code & 8 != 0 { Mode::Any } else { Mode::All },
        deps: (0..3)
            .filter(|i| code & (1 << i) != 0)
            .map(|i| Dependency::Task(i, None))
            .collect(),
        timeout: false,
        site: "matrix",
    }
}

#[test]
fn every_three_task_graph_matches_completion_permutations() {
    let mut cases = 0;
    for encoded in 0..4096 {
        let spec = std::array::from_fn(|i| ((encoded >> (4 * i)) & 15) as u8);
        if spec.contains(&8) {
            continue;
        } // Empty ANY is invalid input.
        let mut g = Graph::default();
        let mut accepted = true;
        for (i, code) in spec.iter().enumerate() {
            if let Err(err) = g.register(i as u64, build(*code)) {
                let Reject::Deadlock(path) = err else {
                    panic!("unexpected error")
                };
                assert_eq!(path.first().unwrap().from, i as u64);
                assert_eq!(path.last().unwrap().to, i as u64);
                assert!(path.windows(2).all(|p| p[0].to == p[1].from));
                assert!(
                    path.iter()
                        .all(|edge| spec[edge.from as usize] & (1 << edge.to) != 0)
                );
                accepted = false;
                break;
            }
        }
        assert_eq!(accepted, viable(spec), "deps={spec:?}");
        cases += 1;
    }
    assert_eq!(cases, 3375);
}

#[test]
fn two_real_workers_reject_one_closing_edge_before_blocking() {
    use jx_concurrency_probe::handoff::{Outcome, submit};
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc::sync_channel,
        },
        time::Duration,
    };
    let (tx, rx) = sync_channel(2);
    let tickets = [submit(&tx, ()).unwrap(), submit(&tx, ()).unwrap()];
    let rejected = AtomicUsize::new(0);
    let graph = Mutex::new(Graph::default());
    let gate = Barrier::new(2);
    thread::scope(|s| {
        for me in 0..2 {
            let job = rx.recv().unwrap();
            let peer = &tickets[1 - me];
            let (gate, graph, rejected) = (&gate, &graph, &rejected);
            s.spawn(move || {
                assert!(job.run(|_, _| {
                    gate.wait();
                    // The logical join is mandatory. The wall-clock timeout
                    // below is a test watchdog, not a scheduler escape.
                    let registered = graph
                        .lock()
                        .unwrap()
                        .register(me as u64, build(1 << (1 - me)));
                    match registered {
                        Ok(token) => {
                            assert_eq!(peer.wait(Duration::from_secs(5)), Ok(Outcome::Completed));
                            assert!(graph.lock().unwrap().finish(&token).is_some());
                        }
                        Err(Reject::Deadlock(path)) => {
                            assert_eq!(path.len(), 2);
                            rejected.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(e) => panic!("unexpected wait error: {e:?}"),
                    }
                }));
            });
        }
    });
    assert_eq!(rejected.into_inner(), 1);
    let graph = graph.into_inner().unwrap();
    assert!(graph.waiting(0).is_none() && graph.waiting(1).is_none());
}

#[test]
fn racing_wakes_remove_one_wait_and_do_not_affect_the_next_generation() {
    let g = Mutex::new(Graph::default());
    let old = g.lock().unwrap().register(0, build(2)).unwrap();
    let gate = Barrier::new(3);
    let wins = thread::scope(|s| {
        let workers: Vec<_> = (0..3)
            .map(|_| {
                s.spawn(|| {
                    gate.wait();
                    g.lock().unwrap().finish(&old).is_some()
                })
            })
            .collect();
        workers
            .into_iter()
            .filter_map(|w| w.join().unwrap().then_some(()))
            .count()
    });
    assert_eq!(wins, 1);
    let mut g = g.into_inner().unwrap();
    let next = g.register(0, build(4)).unwrap();
    assert!(g.finish(&old).is_none());
    assert!(g.finish(&next).is_some());
}
