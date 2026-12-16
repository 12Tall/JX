use super::*;

fn planned(q: &Slot, f: impl Fn(i32) -> Result<i32, Failure> + Send + 'static) -> Work {
    q.submit(&Buffer::new(1).unwrap());
    plan_map(q, f).unwrap()
}

#[test]
fn all_three_worker_plans_match_an_independent_execution_order_oracle() {
    // None, one of three, or a distinct pair in either mode. A plan is
    // viable iff at least one permutation can execute it to completion.
    let mut rules = vec![None];
    for a in 0..3 {
        rules.push(Some(([a, a], false)));
        for b in a + 1..3 {
            for either in [true, false] {
                rules.push(Some(([a, b], either)));
            }
        }
    }
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for &a in &rules {
        for &b in &rules {
            for &c in &rules {
                let plan = [a, b, c];
                let viable = orders.iter().any(|rank| {
                    plan.iter().enumerate().all(|(i, rule)| {
                        rule.is_none_or(|([a, b], either)| {
                            if either {
                                rank[i] > rank[a].min(rank[b])
                            } else {
                                rank[i] > rank[a].max(rank[b])
                            }
                        })
                    })
                });
                for order in orders {
                    let mut waits = Waits::default();
                    for i in 0..3 {
                        waits.insert(i);
                    }
                    let accepted = order.into_iter().all(|i| {
                        plan[i].is_none_or(|(deps, either)| {
                            waits.register(i, deps, either, "1:1").is_ok()
                        })
                    });
                    assert_eq!(accepted, viable, "{plan:?}");
                }
            }
        }
    }
}

#[test]
fn rejected_rule_rolls_back_and_stopped_work_only_releases_on_commit() {
    let mut waits = Waits::default();
    for i in 1..=4 {
        waits.insert(i);
    }
    waits.register(1, [2, 3], true, "2:1").unwrap();
    waits.register(2, [1, 1], false, "3:1").unwrap();
    let err = waits.register(3, [1, 4], false, "4:1").unwrap_err();
    assert_eq!(
        err,
        "task dependency deadlock: #3 at 4:1 -> #1 at 2:1 -> #3"
    );
    waits.register(3, [4, 4], false, "5:1").unwrap();
    waits.stop(4);
    assert!(waits.release());
    assert!(!waits.ready(3));
    waits.commit(4);
    assert!(waits.ready(3) && !waits.ready(1));
    waits.commit(3);
    assert!(waits.ready(1) && !waits.ready(2));
    waits.commit(1);
    assert!(waits.ready(2));
}

#[test]
fn either_does_not_wait_for_both_and_dependencies_do_not_join_or_take_results() {
    let mut group = Group::enter(false);
    let q = Slot::default();
    let (entered, observed) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let slow = planned(&q, move |_| {
        entered.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        Ok(1)
    });
    let independent = planned(&q, |_| Ok(2));
    let either = planned(&q, |_| Ok(3));
    let both = planned(&q, |_| Ok(4));
    after(&either, &slow, Some(&independent), true, "1:1").unwrap();
    after(&both, &slow, Some(&either), false, "2:1").unwrap();
    assert!(observed.try_recv().is_err());
    assert!(run_plan().unwrap());
    observed.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(either.join_for(1500), Ok("completed"));
    assert_eq!(both.join_for(10), Ok("timeout"));
    assert!(!independent.joined());
    release.send(()).unwrap();
    assert_eq!(both.join(), Ok("completed"));
    group.finish(false).unwrap();
    for (i, w) in [slow, independent, either, both].iter().enumerate() {
        assert!(w.joined());
        assert_eq!(
            w.result().unwrap().acquire(false).unwrap().read(0),
            Ok(i as i32 + 1)
        );
    }
}

#[test]
fn unlaunched_plan_deadline_wakes_without_any_parent_poll() {
    let mut group = Group::enter(false);
    let q = Slot::default();
    let w = planned(&q, |_| panic!("draft ran"));
    let ctrl = current().unwrap();
    let thread = w.0.borrow_mut().thread.take().unwrap();
    let (done, rx) = mpsc::channel();
    // Observe actual exit without join_for, which would release the batch.
    w.0.borrow_mut().thread = Some(thread::spawn(move || {
        let outcome = thread.join().unwrap();
        done.send(()).unwrap();
        outcome
    }));
    ctrl.lock()
        .unwrap()
        .shorten(Instant::now() + Duration::from_millis(20));
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(w.join(), Ok("expired"));
    assert_eq!(group.finish(false).unwrap_err(), DEADLINE_ERROR);
}

#[test]
fn fast_failure_and_panics_stop_planned_dependents_before_they_can_run() {
    let mut group = Group::enter(true);
    let q = Slot::default();
    let a = planned(&q, |_| Ok(1));
    let b = planned(&q, |_| std::panic::resume_unwind(Box::new("test")));
    after(&a, &b, None, false, "1:1").unwrap();
    assert_eq!(a.join_for(2000), Ok("cancelled"));
    assert_eq!(a.result().unwrap_err(), "worker panicked");
    assert_eq!(
        group.finish(false).unwrap_err(),
        "parallel: #2: worker panicked"
    );
    assert!(b.joined());
}
