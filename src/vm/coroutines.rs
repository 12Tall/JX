//! Opt-in, single-threaded VM task group. A suspension moves the entire
//! continuation back to the FIFO; no Rust stack, worker or borrowed pointer
//! is captured. Each task keeps its own value stack and pending cleanups.
use super::*;
use std::collections::VecDeque;

pub(super) struct Frames<'a> {
    pub frame: Frame<'a>,
    pub callers: Vec<Frame<'a>>,
    pub cooperative: bool,
}
impl<'a> Frames<'a> {
    pub fn new(module: usize, code: &'a Code, cooperative: bool) -> Self {
        Self {
            frame: Frame {
                code,
                module,
                source: module,
                pc: 0,
                base: 0,
                cursor_base: 0,
                result: &Type::Dynamic,
                deferred_return: None,
            },
            callers: Vec::new(),
            cooperative,
        }
    }
}

pub(super) enum Request {
    Yield,
    Wait(usize),
}
pub(super) struct Pause<'a> {
    pub frames: Frames<'a>,
    pub request: Request,
    pub pos: Pos,
}

pub(super) fn request(
    site: &CallSite,
    stack: &mut Vec<Value>,
    pos: Pos,
) -> Result<Option<Request>> {
    let name = site.name.as_str();
    if !matches!(name, "yieldNow" | "awaitTask" | "cancelTasks") {
        return Ok(None);
    }
    if site.named.is_some() || site.argc != usize::from(name == "awaitTask") {
        return Err(pos.error(format!("invalid arguments to {name}")));
    }
    let request = match name {
        "yieldNow" => Request::Yield,
        "awaitTask" => {
            let Some(Value::Int(index)) = stack.pop() else {
                return Err(pos.error("awaitTask requires an i32 index"));
            };
            Request::Wait(usize::try_from(index).map_err(|_| pos.error("invalid coroutine index"))?)
        }
        _ => return Err(pos.error("coroutine group cancelled")),
    };
    // The call has already advanced PC. On resume this is its return value.
    stack.push(Value::Bool(true));
    Ok(Some(request))
}

struct Task<'a> {
    frames: Option<Frames<'a>>,
    execution: cleanup::Execution,
    waiting: Option<(usize, Pos)>,
}

fn schedule(
    vm: &mut Runtime,
    module: usize,
    entries: &[Code],
    out: &mut impl Write,
    undo: &mut ArrayConstraintUndo,
) -> Result<()> {
    let mut tasks: Vec<_> = entries
        .iter()
        .map(|entry| Task {
            frames: Some(Frames::new(module, entry, true)),
            execution: cleanup::Execution::default(),
            waiting: None,
        })
        .collect();
    let mut ready: VecDeque<_> = (0..tasks.len()).collect();
    let mut waiters = vec![Vec::<usize>::new(); tasks.len()];
    let mut run = || -> Result<()> {
        while let Some(id) = ready.pop_front() {
            let task = &mut tasks[id];
            let frames = task.frames.take().expect("one ready entry per task");
            let mut active = frames.frame.source;
            match vm.resume(frames, &mut active, out, undo, &mut task.execution)? {
                None => {
                    // A finished task never re-enters the queue. Waiters registered
                    // after this point see the finished state directly.
                    for waiter in waiters[id].drain(..) {
                        tasks[waiter].waiting = None;
                        ready.push_back(waiter);
                    }
                }
                Some(Pause {
                    frames,
                    request,
                    pos,
                }) => {
                    task.frames = Some(frames);
                    match request {
                        Request::Yield => ready.push_back(id),
                        Request::Wait(target) => {
                            if target >= tasks.len() {
                                return Err(pos.error("invalid coroutine index"));
                            }
                            if tasks[target].frames.is_none() {
                                ready.push_back(id);
                                continue;
                            }
                            // A task can have just one mandatory wait. Detect the
                            // closing edge immediately even if other tasks can run.
                            let mut cursor = target;
                            let mut chain = vec![id];
                            loop {
                                chain.push(cursor);
                                if cursor == id {
                                    return Err(pos.error(format!(
                                        "coroutine dependency deadlock: {chain:?}"
                                    )));
                                }
                                let Some((next, _)) = tasks[cursor].waiting else {
                                    break;
                                };
                                cursor = next;
                            }
                            tasks[id].waiting = Some((target, pos));
                            waiters[target].push(id);
                        }
                    }
                }
            }
        }
        debug_assert!(tasks.iter().all(|task| task.frames.is_none()));
        Ok(())
    };
    let result = run();
    if result.is_err() {
        // Stop dispatch before invoking user cleanup. Its errors cannot replace
        // the first failure or resume a task already removed from the queue.
        for task in tasks.iter_mut().rev() {
            task.execution.unwind(0, vm, out, undo);
        }
    }
    result
}

impl Vm {
    pub fn run_coroutines(path: &Path, names: &[String], out: &mut impl Write) -> ModuleResult<()> {
        let graph = ModuleGraph::coroutine_file(path)?;
        let entry = &graph.modules[0];
        let error = |message: &str| ModuleError::at_start(&entry.source, message);
        if !(1..=1024).contains(&names.len()) {
            return Err(error("expected 1 to 1024 coroutine entry names"));
        }
        let mut entries = Vec::new();
        for name in names {
            let Some(stmt)=entry.body.iter().find(|s|matches!(&s.kind,Statement::Function(n,p,_,_) if n==name && p.is_empty() && !n.starts_with('#'))) else {
                return Err(error(&format!("expected a zero-argument coroutine function '{name}'")));
            };
            let call = CallSite {
                name: name.clone(),
                argc: 0,
                named: None,
                tail: false,
                target: None,
            };
            entries.push(vec![
                (stmt.pos, Op::Call(Box::new(call))),
                (stmt.pos, Op::Discard),
            ]);
        }
        let mut vm = Self::default();
        vm.execute_graph(graph, false, out)?;
        let module = vm.modules.len() - 1;
        let mut undo = ArrayConstraintUndo::new(vm.next_run);
        let mut runtime = Runtime {
            modules: &vm.modules,
            methods: &vm.methods,
            globals: &mut vm.globals,
            next_run: vm.next_run + 1,
        };
        schedule(&mut runtime, module, &entries, out, &mut undo)
            .map_err(|e| ModuleError::new(&vm.modules[module].source, e))
    }
}
