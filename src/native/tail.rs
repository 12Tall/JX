//! Keep the argument storage of each trampoline local to its recursive cycle.
use super::{Expr, Expression, Signature, Statement, Stmt, Symbol, Symbols};

fn visit_returns(body: &[Stmt], visit: &mut impl FnMut(&str)) {
    fn tail(expr: &Expr, visit: &mut impl FnMut(&str)) {
        match &expr.kind {
            Expression::Call(name, _) => visit(name),
            Expression::Choose(_, yes, no) => {
                tail(yes, visit);
                tail(no, visit);
            }
            _ => {}
        }
    }
    for stmt in body {
        match &stmt.kind {
            Statement::Return(expr) => tail(expr, visit),
            Statement::If(_, yes, no) => {
                visit_returns(yes, visit);
                visit_returns(no, visit);
            }
            Statement::Block(body)
            | Statement::While(_, body)
            | Statement::DoWhile(_, body)
            | Statement::For { body, .. } => visit_returns(body, visit),
            Statement::Switch(_, arms) => {
                for arm in arms {
                    visit_returns(&arm.body, visit);
                }
            }
            _ => {}
        }
    }
}

// The module graph is acyclic, so recursive groups cannot span modules.
// Iterate over the call graph (unbounded depth), unlike the bounded syntax tree.
pub(super) fn group_cycles<'a>(
    functions: &mut [Signature],
    base: usize,
    bodies: impl Iterator<Item = &'a [Stmt]>,
    symbols: &Symbols,
    groups: &mut Vec<Vec<usize>>,
) {
    let local = &mut functions[base..];
    let n = local.len();
    let mut edges = vec![Vec::new(); n];
    let mut incoming = vec![Vec::new(); n];
    for (i, body) in bodies.enumerate() {
        visit_returns(body, &mut |name| {
            if let Some(Symbol::Function(id)) = symbols.get(name).map(|b| b.symbol)
                && id >= base
                && local[id - base].result == local[i].result
            {
                edges[i].push(id - base);
                incoming[id - base].push(i);
            }
        });
    }

    // Kosaraju: finish order, then components on the reversed graph.
    let mut seen = vec![false; n];
    let mut order = Vec::with_capacity(n);
    let mut work = Vec::new();
    for start in 0..n {
        work.push((start, false));
        while let Some((i, leaving)) = work.pop() {
            if leaving {
                order.push(i);
            } else if !std::mem::replace(&mut seen[i], true) {
                work.push((i, true));
                work.extend(edges[i].iter().map(|&j| (j, false)));
            }
        }
    }
    for start in order.into_iter().rev() {
        if !seen[start] {
            continue;
        }
        let mut component = Vec::new();
        let mut pending = vec![start];
        while let Some(i) = pending.pop() {
            if std::mem::take(&mut seen[i]) {
                component.push(i);
                pending.extend(&incoming[i]);
            }
        }
        // Even without defaults, dropping reference-counted parameters can
        // prevent rustc from optimizing the recursive call into a jump.
        if component.len() > 1 || edges[start].contains(&start) {
            for &i in &component {
                local[i].tail_group = Some(groups.len());
            }
            groups.push(component.into_iter().map(|i| base + i).collect());
        }
    }
}
