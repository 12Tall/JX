//! Keep the argument storage of each trampoline local to its recursive cycle.
use super::{Definitions, Expression, FunctionDecl, Linked, Owner};
use crate::syntax::{Expr, visit_exits};
use std::collections::HashSet;

// A trampoline would discard cleanup guards before calling the successor.
pub(super) fn has_cleanup(body: &[crate::syntax::Stmt]) -> bool {
    use crate::syntax::Statement::*;
    body.iter().any(|s| match &s.kind {
        Defer { .. } | Try(..) | Throw(_) => true,
        Function(_, _, _, b)
        | Block(b)
        | While(_, b)
        | DoWhile(_, b)
        | For { body: b, .. }
        | ForIn { body: b, .. } => has_cleanup(b),
        If(_, a, b) => has_cleanup(a) || has_cleanup(b),
        Switch(_, arms) => arms.iter().any(|a| has_cleanup(&a.body)),
        _ => false,
    })
}

// Method dispatch may call back into an importing module via a specialized
// parameter. Iterate over the whole call graph, whose depth is not bounded
// like the syntax tree.
pub(super) fn group_cycles(
    defs: &mut Definitions,
    modules: &[Linked],
    declarations: &[FunctionDecl],
) {
    let n = defs.functions.len();
    let mut reusable = HashSet::new();
    let mut tail_exits = HashSet::new();
    let mut edges = vec![Vec::new(); n];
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
        visit_exits(declarations[sig.decl].body, true, &mut |expr| {
            pending.push(expr);
        });
        while let Some(expr) = pending.pop() {
            // The sign test after compareTo keeps the caller live.
            if matches!(&expr.kind, Expression::Arithmetic(op, _) if crate::syntax::infix_method(op) == Some("compareTo"))
            {
                continue;
            }
            if defs.resources
                && matches!(
                    expr.kind,
                    Expression::Call(..)
                        | Expression::MethodCall { .. }
                        | Expression::Arithmetic(..)
                )
            {
                tail_exits.insert((ctx.owner, expr as *const Expr));
            }
            let id = match &expr.kind {
                Expression::Call(name, _) => ctx.target(name, expr),
                Expression::MethodCall { .. } | Expression::Arithmetic(..) => {
                    if let Some(id) = ctx.dispatch(expr) {
                        let dispatch = &defs.dispatches[id];
                        if dispatch.sig.result == sig.result {
                            reusable.insert((ctx.owner, expr as *const Expr));
                            for arm in &dispatch.arms {
                                let target = arm.target;
                                if defs.functions[target].result == sig.result {
                                    edges[i].push(target);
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
                reusable.insert((ctx.owner, expr as *const Expr));
                edges[i].push(id);
            }
        }
    }

    // A compatible direct return also reuses the logical call depth when
    // the callee is outside the caller's recursive component.
    defs.reusable = reusable;

    // Lifetime is a property of the source exit, not of whether the
    // callee needs a conversion or belongs to the same recursive group.
    defs.tail_exits = tail_exits;

    crate::call_graph::visit_components(&edges, |component| {
        let start = component[0];
        // Even without defaults, dropping reference-counted parameters can
        // prevent rustc from optimizing the recursive call into a jump.
        if component.len() > 1 || edges[start].contains(&start) {
            for &i in &component {
                defs.functions[i].tail_group = Some(defs.tail_groups.len());
            }
            defs.tail_groups.push(component);
        }
    });
}
