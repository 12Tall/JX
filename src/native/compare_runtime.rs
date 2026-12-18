// A nominal layout is identified by its linked ID, never its display name.
// All arrays use None for that ID, regardless of the storage constraint.
impl compare::DeepValue for Item {
    fn pair(&self, other: &Self) -> compare::Pair {
        use compare::Pair::{Branch, Leaf};
        match (self, other) {
            (Self::Int(a), Self::Int(b)) => Leaf(a == b),
            (Self::Long(a), Self::Long(b)) => Leaf(a == b),
            (Self::Int(a), Self::Long(b)) | (Self::Long(b), Self::Int(a)) => {
                Leaf(i64::from(*a) == *b)
            }
            (Self::Number(a), Self::Number(b)) => Leaf(a == b),
            (Self::Bool(a), Self::Bool(b)) => Leaf(a == b),
            (Self::Text(a), Self::Text(b)) => Leaf(a == b),
            (Self::Handle(a), Self::Handle(b)) => Leaf(a.same(b.as_ref())),
            (Self::Node(a), Self::Node(b)) => {
                let shape = a.shape();
                if shape != b.shape() {
                    return Leaf(false);
                }
                Branch {
                    left: Rc::as_ptr(a).cast::<()>() as usize,
                    right: Rc::as_ptr(b).cast::<()>() as usize,
                    len: shape.1,
                }
            }
            _ => Leaf(false),
        }
    }

    fn child(&self, other: &Self, index: usize) -> Option<(Self, Self)> {
        let (Self::Node(a), Self::Node(b)) = (self, other) else {
            return None;
        };
        Some((a.child(index)?, b.child(index)?))
    }
}

fn deep_equal<A: NativeValue, B: NativeValue>(a: A, b: B, pos: &str) -> bool {
    compare::deep_equal(a.item(), b.item()).unwrap_or_else(|message| fail(pos, message))
}
