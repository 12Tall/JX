//! Keep the argument storage of each trampoline local to its recursive cycle.
use super::{Definitions, Expression, FunctionDecl, Linked, Owner};
use crate::syntax::visit_returns;

// Method dispatch may call back into an importing module via a specialized
// parameter. Iterate over the whole call graph, whose depth is not bounded
// like the syntax tree.
pub(super) fn group_cycles(
    defs: &mut Definitions,
    modules: &[Linked],
    declarations: &[FunctionDecl],
) {
    let n = defs.functions.len();
    let mut edges = vec![Vec::new(); n];
    let mut incoming = vec![Vec::new(); n];
    for (i, sig) in defs
        .functions
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.template)
    {
        let ctx = modules[sig.module].context(defs, Owner::Function(i));
        if sig.unit {
            continue;
        }
        let mut pending = Vec::new();
        visit_returns(declarations[sig.decl].body, &mut |expr| {
            pending.push(expr);
        });
        while let Some(expr) = pending.pop() {
            let id = match &expr.kind {
                Expression::Call(name, _) => ctx.target(name, expr),
                Expression::MethodCall { .. } => {
                    if let Some(id) = ctx.dispatch(expr) {
                        let dispatch = &defs.dispatches[id];
                        if dispatch.sig.result == sig.result {
                            for arm in &dispatch.arms {
                                let target = arm.target;
                                if defs.functions[target].result == sig.result {
                                    edges[i].push(target);
                                    incoming[target].push(i);
                                }
                            }
                        }
                    }
                    ctx.site(expr)
                }
                Expression::Choose(_, yes, no) => {
                    pending.extend([yes.as_ref(), no.as_ref()]);
                    None
                }
                _ => None,
            };
            if let Some(id) = id
                && defs.functions[id].result == sig.result
            {
                edges[i].push(id);
                incoming[id].push(i);
            }
        }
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
                defs.functions[i].tail_group = Some(defs.tail_groups.len());
            }
            defs.tail_groups.push(component);
        }
    }
}
