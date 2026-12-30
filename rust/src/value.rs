use alloc::{borrow::ToOwned, boxed::Box, string::String, vec::Vec};

/// A StoreString data value.
///
/// Collections are insertion-ordered (like the other reference
/// implementations' `Map`/`Set`): `Dict` stores entries as pairs, `Set`
/// stores deduplicated elements, and `Record` stores fields as pairs.
/// Parsers maintain those invariants; re-setting an existing key/field
/// replaces its value in place, preserving its original position.
///
/// [`Value`] implements `PartialEq` but not `Eq`/`Hash`, following the
/// `f64` payload: `NaN != NaN` and `-0.0 == 0.0` under Rust `f64`
/// semantics. Dictionary/set identity follows the same rules.
/// Equality, comparison, cloning, `Debug`, and dropping are all
/// iterative (explicit heap stacks) so deeply nested hand-built
/// trees cannot overflow the call stack in any of those operations.
///
/// Because `Drop` is implemented manually, payloads cannot be moved
/// out of an owned `Value` by by-value destructuring (E0509). Use
/// [`Value::take`] / `core::mem::take` (via [`Default`]) or the
/// zero-copy `into_*` extractors instead.
#[derive(Default)]
pub enum Value {
    /// `nil`
    #[default]
    Nil,
    /// `true` / `false`
    Bool(bool),
    /// Decimal or radix integer. Range is `i64`; literals outside it are
    /// a parse error rather than silently rounding or wrapping.
    Int(i64),
    /// Floating-point literal (`3.14`, `1.5e-3`, ...). Non-finite values
    /// cannot be serialized.
    Float(f64),
    /// `'...'`
    String(String),
    /// `#foo`, `#at:put:`, `#'hello world'` — distinct from `String`.
    Symbol(String),
    /// `$a`
    Char(char),
    /// `#[0 127 255]`
    Bytes(Vec<u8>),
    /// `#(...)` literal arrays and `OrderedCollection`/`Array` values.
    Array(Vec<Value>),
    /// `Set` values (insertion-ordered, deduplicated).
    Set(Vec<Value>),
    /// `Dictionary` / `IdentityDictionary` values as ordered entries.
    Dict(Vec<(Value, Value)>),
    /// Association: `key -> value`
    Association(Box<Value>, Box<Value>),
    /// Point: `x @ y`
    Point(Box<Value>, Box<Value>),
    /// Tagged record: `SomeClass field: value ...`
    Record(StoreRecord),
}

/// Borrowed total-order view of a [`Value`], for `O(N log N)`
/// duplicate checks in the serializer without allocating owned key
/// trees (the previous owned `CanonKey` deep-cloned every string,
/// byte buffer, and nested vector it indexed).
///
/// `Ord` is consistent with `Value::PartialEq` for values containing
/// no `NaN` (call sites check [`has_nan`] first; under `PartialEq`
/// `NaN != NaN`, so no total order can agree with it there):
/// `-0.0 == 0.0`, so float comparison normalizes signed zero before
/// `total_cmp`; distinct non-zero floats order by `total_cmp`.
/// Variants order by their declaration rank, payloads lexicographically.
pub(crate) struct CanonRef<'a>(pub(crate) &'a Value);

fn canon_rank(v: &Value) -> u8 {
    match v {
        Value::Nil => 0,
        Value::Bool(_) => 1,
        Value::Int(_) => 2,
        Value::Float(_) => 3,
        Value::String(_) => 4,
        Value::Symbol(_) => 5,
        Value::Char(_) => 6,
        Value::Bytes(_) => 7,
        Value::Array(_) => 8,
        Value::Set(_) => 9,
        Value::Dict(_) => 10,
        Value::Association(..) => 11,
        Value::Point(..) => 12,
        Value::Record(_) => 13,
    }
}

/// Lexicographic byte comparison. Short buffers dominate index
/// lookups (symbols, dict keys, short strings), where an inline
/// loop beats a `memcmp` call; long buffers keep the optimized
/// slice compare.
fn cmp_bytes(a: &[u8], b: &[u8]) -> core::cmp::Ordering {
    use core::cmp::Ordering;
    if a.len().min(b.len()) >= 32 {
        return a.cmp(b);
    }
    for (x, y) in a.iter().zip(b.iter()) {
        match x.cmp(y) {
            Ordering::Equal => {}
            ord => return ord,
        }
    }
    a.len().cmp(&b.len())
}

/// Leaf-only comparison fast path: `Some(ordering)` when neither side
/// is a container (the overwhelmingly common case in index lookups),
/// `None` when the iterative machinery below is needed.
fn cmp_leaf(a: &Value, b: &Value) -> Option<core::cmp::Ordering> {
    use core::cmp::Ordering;
    Some(match (a, b) {
        (Value::Nil, Value::Nil) => Ordering::Equal,
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Int(x), Value::Int(y)) => x.cmp(y),
        (Value::Float(x), Value::Float(y)) => {
            let nx = if *x == 0.0 { 0.0 } else { *x };
            let ny = if *y == 0.0 { 0.0 } else { *y };
            nx.total_cmp(&ny)
        }
        (Value::String(x), Value::String(y)) => cmp_bytes(x.as_bytes(), y.as_bytes()),
        (Value::Symbol(x), Value::Symbol(y)) => cmp_bytes(x.as_bytes(), y.as_bytes()),
        (Value::Char(x), Value::Char(y)) => x.cmp(y),
        (Value::Bytes(x), Value::Bytes(y)) => cmp_bytes(x, y),
        (
            Value::Nil
            | Value::Bool(_)
            | Value::Int(_)
            | Value::Float(_)
            | Value::String(_)
            | Value::Symbol(_)
            | Value::Char(_)
            | Value::Bytes(_),
            _,
        )
        | (
            _,
            Value::Nil
            | Value::Bool(_)
            | Value::Int(_)
            | Value::Float(_)
            | Value::String(_)
            | Value::Symbol(_)
            | Value::Char(_)
            | Value::Bytes(_),
        ) => return None,
        _ => return None,
    })
}

enum CmpWork<'a> {
    Pair(&'a Value, &'a Value),
    Field(&'a str, &'a Value, &'a str, &'a Value),
    Len(usize, usize),
}

/// Iterative (explicit-stack) lexicographic comparison, so comparing
/// deeply nested hand-built values cannot overflow the call stack.
/// Tasks are processed in preorder; a sequence's `Len` task sits
/// below all its element pairs and is only reached when every pair
/// compared equal, which yields exactly lexicographic ordering.
/// `Len` must CONTINUE on equality rather than return: a nested
/// container's `Len` sits ABOVE the outer container's remaining
/// sibling pairs on the stack, so returning `Equal` there would
/// discard siblings not yet compared (e.g. `#((1) 10)` vs
/// `#((1) 20)`).
fn cmp_value(a: &Value, b: &Value) -> core::cmp::Ordering {
    use core::cmp::Ordering;
    // Cross-variant fast path: rank is 1:1 with the variant, so
    // differing ranks decide the order with no allocation. (Without
    // this, `cmp_leaf` returns `None` for mixed variants and every
    // heterogeneous lookup heap-allocated the work stack only to
    // evaluate exactly this rank comparison.)
    let rank = canon_rank(a).cmp(&canon_rank(b));
    if rank != Ordering::Equal {
        return rank;
    }
    if let Some(ord) = cmp_leaf(a, b) {
        return ord;
    }
    let mut stack: Vec<CmpWork<'_>> = Vec::new();
    stack.push(CmpWork::Pair(a, b));
    while let Some(work) = stack.pop() {
        match work {
            CmpWork::Len(la, lb) => {
                let ord = la.cmp(&lb);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            CmpWork::Field(nx, vx, ny, vy) => {
                let ord = nx.cmp(ny);
                if ord != Ordering::Equal {
                    return ord;
                }
                stack.push(CmpWork::Pair(vx, vy));
            }
            CmpWork::Pair(x, y) => {
                let rank = canon_rank(x).cmp(&canon_rank(y));
                if rank != Ordering::Equal {
                    return rank;
                }
                match (x, y) {
                    (Value::Nil, Value::Nil) => {}
                    (Value::Bool(p), Value::Bool(q)) => {
                        let ord = p.cmp(q);
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    (Value::Int(p), Value::Int(q)) => {
                        let ord = p.cmp(q);
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    (Value::Float(p), Value::Float(q)) => {
                        let np = if *p == 0.0 { 0.0 } else { *p };
                        let nq = if *q == 0.0 { 0.0 } else { *q };
                        let ord = np.total_cmp(&nq);
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    (Value::String(p), Value::String(q)) => {
                        let ord = p.cmp(q);
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    (Value::Symbol(p), Value::Symbol(q)) => {
                        let ord = p.cmp(q);
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    (Value::Char(p), Value::Char(q)) => {
                        let ord = p.cmp(q);
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    (Value::Bytes(p), Value::Bytes(q)) => {
                        let ord = p.cmp(q);
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    (Value::Array(p), Value::Array(q)) | (Value::Set(p), Value::Set(q)) => {
                        stack.push(CmpWork::Len(p.len(), q.len()));
                        for i in (0..p.len().min(q.len())).rev() {
                            stack.push(CmpWork::Pair(&p[i], &q[i]));
                        }
                    }
                    (Value::Dict(p), Value::Dict(q)) => {
                        stack.push(CmpWork::Len(p.len(), q.len()));
                        for i in (0..p.len().min(q.len())).rev() {
                            stack.push(CmpWork::Pair(&p[i].1, &q[i].1));
                            stack.push(CmpWork::Pair(&p[i].0, &q[i].0));
                        }
                    }
                    (Value::Association(kx, vx), Value::Association(ky, vy)) => {
                        stack.push(CmpWork::Pair(vx, vy));
                        stack.push(CmpWork::Pair(kx, ky));
                    }
                    (Value::Point(xx, yx), Value::Point(xy, yy)) => {
                        stack.push(CmpWork::Pair(yx, yy));
                        stack.push(CmpWork::Pair(xx, xy));
                    }
                    (Value::Record(rx), Value::Record(ry)) => {
                        let ord = rx.class_name.cmp(&ry.class_name);
                        if ord != Ordering::Equal {
                            return ord;
                        }
                        stack.push(CmpWork::Len(rx.fields.len(), ry.fields.len()));
                        for i in (0..rx.fields.len().min(ry.fields.len())).rev() {
                            stack.push(CmpWork::Field(
                                &rx.fields[i].0,
                                &rx.fields[i].1,
                                &ry.fields[i].0,
                                &ry.fields[i].1,
                            ));
                        }
                    }
                    _ => unreachable!("equal ranks imply equal variants"),
                }
            }
        }
    }
    Ordering::Equal
}

impl PartialEq for CanonRef<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == core::cmp::Ordering::Equal
    }
}

impl Eq for CanonRef<'_> {}

impl PartialOrd for CanonRef<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CanonRef<'_> {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        cmp_value(self.0, other.0)
    }
}

/// Whether the value contains a `NaN` float anywhere (iterative, so
/// arbitrarily deep hand-built trees cannot overflow the stack here).
pub(crate) fn has_nan(value: &Value) -> bool {
    match value {
        Value::Float(f) => return f.is_nan(),
        Value::Nil
        | Value::Bool(_)
        | Value::Int(_)
        | Value::String(_)
        | Value::Symbol(_)
        | Value::Char(_)
        | Value::Bytes(_) => return false,
        _ => {}
    }
    // Only containers are pushed onto the stack (Float children are
    // checked inline at expansion time): pushing every node made the
    // stack proportional to total node count for trees that contain
    // no floats at all.
    let mut stack: Vec<&Value> = Vec::new();
    stack.push(value);
    while let Some(v) = stack.pop() {
        match v {
            Value::Array(items) | Value::Set(items) => {
                for item in items {
                    if let Value::Float(f) = item {
                        if f.is_nan() {
                            return true;
                        }
                    } else if item.is_container() {
                        stack.push(item);
                    }
                }
            }
            Value::Dict(entries) => {
                for (k, val) in entries {
                    for item in [k, val] {
                        if let Value::Float(f) = item {
                            if f.is_nan() {
                                return true;
                            }
                        } else if item.is_container() {
                            stack.push(item);
                        }
                    }
                }
            }
            Value::Association(k, val) | Value::Point(k, val) => {
                for item in [&**k, &**val] {
                    if let Value::Float(f) = item {
                        if f.is_nan() {
                            return true;
                        }
                    } else if item.is_container() {
                        stack.push(item);
                    }
                }
            }
            Value::Record(record) => {
                for (_, val) in &record.fields {
                    if let Value::Float(f) = val {
                        if f.is_nan() {
                            return true;
                        }
                    } else if val.is_container() {
                        stack.push(val);
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// Iterative structural equality (explicit pair stack), matching the
/// derived `PartialEq` semantics including `f64` rules (`NaN != NaN`,
/// `-0.0 == 0.0`). Leaf-vs-leaf comparisons fast-path without
/// allocating.
fn eq_value(a: &Value, b: &Value) -> bool {
    fn leaf_eq(a: &Value, b: &Value) -> Option<bool> {
        Some(match (a, b) {
            (Value::Nil, Value::Nil) => true,
            (Value::Bool(x), Value::Bool(y)) => x == y,
            (Value::Int(x), Value::Int(y)) => x == y,
            (Value::Float(x), Value::Float(y)) => x == y,
            (Value::String(x), Value::String(y)) => x == y,
            (Value::Symbol(x), Value::Symbol(y)) => x == y,
            (Value::Char(x), Value::Char(y)) => x == y,
            (Value::Bytes(x), Value::Bytes(y)) => x == y,
            (
                Value::Nil
                | Value::Bool(_)
                | Value::Int(_)
                | Value::Float(_)
                | Value::String(_)
                | Value::Symbol(_)
                | Value::Char(_)
                | Value::Bytes(_),
                _,
            )
            | (
                _,
                Value::Nil
                | Value::Bool(_)
                | Value::Int(_)
                | Value::Float(_)
                | Value::String(_)
                | Value::Symbol(_)
                | Value::Char(_)
                | Value::Bytes(_),
            ) => return Some(false),
            _ => return None,
        })
    }
    if let Some(eq) = leaf_eq(a, b) {
        return eq;
    }
    let mut stack: Vec<(&Value, &Value)> = Vec::new();
    stack.push((a, b));
    while let Some((x, y)) = stack.pop() {
        match (x, y) {
            (Value::Nil, Value::Nil) => {}
            (Value::Bool(p), Value::Bool(q)) => {
                if p != q {
                    return false;
                }
            }
            (Value::Int(p), Value::Int(q)) => {
                if p != q {
                    return false;
                }
            }
            (Value::Float(p), Value::Float(q)) => {
                if p != q {
                    return false;
                }
            }
            (Value::String(p), Value::String(q)) => {
                if p != q {
                    return false;
                }
            }
            (Value::Symbol(p), Value::Symbol(q)) => {
                if p != q {
                    return false;
                }
            }
            (Value::Char(p), Value::Char(q)) => {
                if p != q {
                    return false;
                }
            }
            (Value::Bytes(p), Value::Bytes(q)) => {
                if p != q {
                    return false;
                }
            }
            (Value::Array(p), Value::Array(q)) | (Value::Set(p), Value::Set(q)) => {
                if p.len() != q.len() {
                    return false;
                }
                for i in 0..p.len() {
                    stack.push((&p[i], &q[i]));
                }
            }
            (Value::Dict(p), Value::Dict(q)) => {
                if p.len() != q.len() {
                    return false;
                }
                for i in 0..p.len() {
                    stack.push((&p[i].0, &q[i].0));
                    stack.push((&p[i].1, &q[i].1));
                }
            }
            (Value::Association(kx, vx), Value::Association(ky, vy)) => {
                stack.push((kx, ky));
                stack.push((vx, vy));
            }
            (Value::Point(xx, yx), Value::Point(xy, yy)) => {
                stack.push((xx, xy));
                stack.push((yx, yy));
            }
            (Value::Record(rx), Value::Record(ry)) => {
                if rx.class_name != ry.class_name || rx.fields.len() != ry.fields.len() {
                    return false;
                }
                for i in 0..rx.fields.len() {
                    if rx.fields[i].0 != ry.fields[i].0 {
                        return false;
                    }
                    stack.push((&rx.fields[i].1, &ry.fields[i].1));
                }
            }
            _ => return false,
        }
    }
    true
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        eq_value(self, other)
    }
}

impl Value {
    /// Whether this value has descendants that need iterative
    /// draining: a non-empty container, or an `Association`/`Point`.
    /// Leaves (and drained shells) return false.
    pub(crate) fn is_container(&self) -> bool {
        match self {
            Value::Array(items) | Value::Set(items) => !items.is_empty(),
            Value::Dict(entries) => !entries.is_empty(),
            Value::Record(record) => !record.fields.is_empty(),
            Value::Association(..) | Value::Point(..) => true,
            _ => false,
        }
    }

    /// Moves this value's direct *container* children into `stack`,
    /// leaving empty containers / `Nil` placeholders behind so the
    /// shell drops shallowly. Leaf children are dropped in place by
    /// the caller loops below — never pushed, moved, or allocated
    /// for. Used by the iterative `Drop` impl.
    fn take_children(&mut self, stack: &mut Vec<Value>) {
        match self {
            Value::Array(items) | Value::Set(items) => {
                let owned = core::mem::take(items);
                for child in owned {
                    if child.is_container() {
                        stack.push(child);
                    }
                }
            }
            Value::Dict(entries) => {
                let owned = core::mem::take(entries);
                for (k, v) in owned {
                    if k.is_container() {
                        stack.push(k);
                    }
                    if v.is_container() {
                        stack.push(v);
                    }
                }
            }
            Value::Association(k, v) | Value::Point(k, v) => {
                let first = core::mem::replace(&mut **k, Value::Nil);
                if first.is_container() {
                    stack.push(first);
                }
                let second = core::mem::replace(&mut **v, Value::Nil);
                if second.is_container() {
                    stack.push(second);
                }
            }
            Value::Record(record) => {
                let owned = core::mem::take(&mut record.fields);
                for (_, v) in owned {
                    if v.is_container() {
                        stack.push(v);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Iterative drop: drains the tree through an explicit heap stack so
/// dropping a deeply nested hand-built value cannot overflow the
/// call stack during destructor unwinding. Scalars and empty
/// containers take the fast path; leaf children are dropped in
/// place without ever touching the stack (no allocation, no bulk
/// scalar movement) — only container children are pushed.
impl Drop for Value {
    fn drop(&mut self) {
        if !self.is_container() {
            return;
        }
        let mut stack: Vec<Value> = Vec::new();
        self.take_children(&mut stack);
        while let Some(mut child) = stack.pop() {
            child.take_children(&mut stack);
        }
    }
}

enum CloneFrame<'a> {
    Array {
        items: &'a [Value],
        idx: usize,
        acc: Vec<Value>,
    },
    Set {
        items: &'a [Value],
        idx: usize,
        acc: Vec<Value>,
    },
    Dict {
        entries: &'a [(Value, Value)],
        idx: usize,
        key_done: bool,
        pending_key: Option<Value>,
        acc: Vec<(Value, Value)>,
    },
    Association {
        value: &'a Value,
        key: Option<Value>,
    },
    Point {
        y: &'a Value,
        x: Option<Value>,
    },
    Record {
        record: &'a StoreRecord,
        idx: usize,
        acc: Vec<(String, Value)>,
    },
}

enum CloneAbsorb<'a> {
    Next(&'a Value),
    Finished(Value),
}

fn absorb_clone<'a>(frame: &mut CloneFrame<'a>, child: Value) -> CloneAbsorb<'a> {
    match frame {
        CloneFrame::Array { items, idx, acc } => {
            let items_ref = *items;
            acc.push(child);
            *idx += 1;
            if *idx < items_ref.len() {
                CloneAbsorb::Next(&items_ref[*idx])
            } else {
                CloneAbsorb::Finished(Value::Array(core::mem::take(acc)))
            }
        }
        CloneFrame::Set { items, idx, acc } => {
            let items_ref = *items;
            acc.push(child);
            *idx += 1;
            if *idx < items_ref.len() {
                CloneAbsorb::Next(&items_ref[*idx])
            } else {
                CloneAbsorb::Finished(Value::Set(core::mem::take(acc)))
            }
        }
        CloneFrame::Dict {
            entries,
            idx,
            key_done,
            pending_key,
            acc,
        } => {
            let entries_ref = *entries;
            if !*key_done {
                *pending_key = Some(child);
                *key_done = true;
                CloneAbsorb::Next(&entries_ref[*idx].1)
            } else {
                let key = pending_key.take().expect("dict key recorded");
                acc.push((key, child));
                *idx += 1;
                *key_done = false;
                if *idx < entries_ref.len() {
                    CloneAbsorb::Next(&entries_ref[*idx].0)
                } else {
                    CloneAbsorb::Finished(Value::Dict(core::mem::take(acc)))
                }
            }
        }
        CloneFrame::Association { value, key } => {
            if key.is_none() {
                *key = Some(child);
                CloneAbsorb::Next(value)
            } else {
                let key = key.take().expect("association key recorded");
                CloneAbsorb::Finished(Value::Association(Box::new(key), Box::new(child)))
            }
        }
        CloneFrame::Point { y, x } => {
            if x.is_none() {
                *x = Some(child);
                CloneAbsorb::Next(y)
            } else {
                let x = x.take().expect("point x recorded");
                CloneAbsorb::Finished(Value::Point(Box::new(x), Box::new(child)))
            }
        }
        CloneFrame::Record { record, idx, acc } => {
            let record_ref = *record;
            acc.push((record_ref.fields[*idx].0.clone(), child));
            *idx += 1;
            if *idx < record_ref.fields.len() {
                CloneAbsorb::Next(&record_ref.fields[*idx].1)
            } else {
                CloneAbsorb::Finished(Value::Record(StoreRecord {
                    class_name: record_ref.class_name.clone(),
                    fields: core::mem::take(acc),
                }))
            }
        }
    }
}

/// Iterative deep clone (explicit frame stack), so cloning deeply
/// nested hand-built values cannot overflow the call stack.
fn clone_value(root: &Value) -> Value {
    let mut stack: Vec<CloneFrame<'_>> = Vec::new();
    let mut node: &Value = root;
    let mut completed: Option<Value> = None;
    loop {
        if let Some(done) = completed.take() {
            let Some(frame) = stack.last_mut() else {
                return done;
            };
            match absorb_clone(frame, done) {
                CloneAbsorb::Next(next) => node = next,
                CloneAbsorb::Finished(value) => {
                    stack.pop();
                    completed = Some(value);
                }
            }
            continue;
        }
        match node {
            Value::Nil => completed = Some(Value::Nil),
            Value::Bool(b) => completed = Some(Value::Bool(*b)),
            Value::Int(n) => completed = Some(Value::Int(*n)),
            Value::Float(f) => completed = Some(Value::Float(*f)),
            Value::String(s) => completed = Some(Value::String(s.clone())),
            Value::Symbol(s) => completed = Some(Value::Symbol(s.clone())),
            Value::Char(c) => completed = Some(Value::Char(*c)),
            Value::Bytes(data) => completed = Some(Value::Bytes(data.clone())),
            Value::Array(items) => {
                if items.is_empty() {
                    completed = Some(Value::Array(Vec::new()));
                } else {
                    stack.push(CloneFrame::Array {
                        items,
                        idx: 0,
                        acc: Vec::new(),
                    });
                    node = &items[0];
                }
            }
            Value::Set(items) => {
                if items.is_empty() {
                    completed = Some(Value::Set(Vec::new()));
                } else {
                    stack.push(CloneFrame::Set {
                        items,
                        idx: 0,
                        acc: Vec::new(),
                    });
                    node = &items[0];
                }
            }
            Value::Dict(entries) => {
                if entries.is_empty() {
                    completed = Some(Value::Dict(Vec::new()));
                } else {
                    stack.push(CloneFrame::Dict {
                        entries,
                        idx: 0,
                        key_done: false,
                        pending_key: None,
                        acc: Vec::new(),
                    });
                    node = &entries[0].0;
                }
            }
            Value::Association(k, v) => {
                stack.push(CloneFrame::Association {
                    value: v,
                    key: None,
                });
                node = k;
            }
            Value::Point(x, y) => {
                stack.push(CloneFrame::Point { y, x: None });
                node = x;
            }
            Value::Record(record) => {
                if record.fields.is_empty() {
                    completed = Some(Value::Record(StoreRecord {
                        class_name: record.class_name.clone(),
                        fields: Vec::new(),
                    }));
                } else {
                    stack.push(CloneFrame::Record {
                        record,
                        idx: 0,
                        acc: Vec::new(),
                    });
                    node = &record.fields[0].1;
                }
            }
        }
    }
}

impl Clone for Value {
    fn clone(&self) -> Self {
        clone_value(self)
    }
}

enum DFrame<'a> {
    Array {
        items: &'a [Value],
        idx: usize,
    },
    Set {
        items: &'a [Value],
        idx: usize,
    },
    Dict {
        entries: &'a [(Value, Value)],
        idx: usize,
        value_stage: bool,
    },
    Association {
        value: &'a Value,
        value_stage: bool,
    },
    Point {
        y: &'a Value,
        value_stage: bool,
    },
    Record {
        record: &'a StoreRecord,
        idx: usize,
    },
}

enum DAbsorb<'a> {
    Next(&'a Value),
    Finished,
}

fn absorb_debug<'a>(
    frame: &mut DFrame<'a>,
    f: &mut core::fmt::Formatter<'_>,
) -> core::result::Result<DAbsorb<'a>, core::fmt::Error> {
    match frame {
        DFrame::Array { items, idx } | DFrame::Set { items, idx } => {
            let items_ref = *items;
            *idx += 1;
            if *idx < items_ref.len() {
                write!(f, ", ")?;
                Ok(DAbsorb::Next(&items_ref[*idx]))
            } else {
                write!(f, "])")?;
                Ok(DAbsorb::Finished)
            }
        }
        DFrame::Dict {
            entries,
            idx,
            value_stage,
        } => {
            let entries_ref = *entries;
            if !*value_stage {
                write!(f, ", ")?;
                *value_stage = true;
                Ok(DAbsorb::Next(&entries_ref[*idx].1))
            } else {
                write!(f, ")")?;
                *idx += 1;
                *value_stage = false;
                if *idx < entries_ref.len() {
                    write!(f, ", (")?;
                    Ok(DAbsorb::Next(&entries_ref[*idx].0))
                } else {
                    write!(f, "])")?;
                    Ok(DAbsorb::Finished)
                }
            }
        }
        DFrame::Association { value, value_stage } => {
            if !*value_stage {
                write!(f, ", ")?;
                *value_stage = true;
                Ok(DAbsorb::Next(value))
            } else {
                write!(f, ")")?;
                Ok(DAbsorb::Finished)
            }
        }
        DFrame::Point { y, value_stage } => {
            if !*value_stage {
                write!(f, ", ")?;
                *value_stage = true;
                Ok(DAbsorb::Next(y))
            } else {
                write!(f, ")")?;
                Ok(DAbsorb::Finished)
            }
        }
        DFrame::Record { record, idx } => {
            let record_ref = *record;
            write!(f, ")")?;
            *idx += 1;
            if *idx < record_ref.fields.len() {
                write!(f, ", ({:?}, ", record_ref.fields[*idx].0)?;
                Ok(DAbsorb::Next(&record_ref.fields[*idx].1))
            } else {
                write!(f, "] }})")?;
                Ok(DAbsorb::Finished)
            }
        }
    }
}

/// Iterative `Debug` (explicit frame stack, streaming into the
/// formatter), reproducing the derived format exactly so deeply
/// nested values cannot overflow the call stack via `{:?}`.
impl core::fmt::Debug for Value {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut stack: Vec<DFrame<'_>> = Vec::new();
        let mut node: &Value = self;
        let mut completed = false;
        loop {
            if completed {
                completed = false;
                let Some(frame) = stack.last_mut() else {
                    return Ok(());
                };
                match absorb_debug(frame, f)? {
                    DAbsorb::Next(next) => node = next,
                    DAbsorb::Finished => {
                        stack.pop();
                        completed = true;
                    }
                }
                continue;
            }
            match node {
                Value::Nil => {
                    write!(f, "Nil")?;
                    completed = true;
                }
                Value::Bool(b) => {
                    write!(f, "Bool({b})")?;
                    completed = true;
                }
                Value::Int(n) => {
                    write!(f, "Int({n})")?;
                    completed = true;
                }
                Value::Float(x) => {
                    write!(f, "Float({x:?})")?;
                    completed = true;
                }
                Value::String(s) => {
                    write!(f, "String({s:?})")?;
                    completed = true;
                }
                Value::Symbol(s) => {
                    write!(f, "Symbol({s:?})")?;
                    completed = true;
                }
                Value::Char(c) => {
                    write!(f, "Char({c:?})")?;
                    completed = true;
                }
                Value::Bytes(data) => {
                    write!(f, "Bytes([")?;
                    for (i, byte) in data.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{byte}")?;
                    }
                    write!(f, "])")?;
                    completed = true;
                }
                Value::Array(items) => {
                    if items.is_empty() {
                        write!(f, "Array([])")?;
                        completed = true;
                    } else {
                        write!(f, "Array([")?;
                        stack.push(DFrame::Array { items, idx: 0 });
                        node = &items[0];
                    }
                }
                Value::Set(items) => {
                    if items.is_empty() {
                        write!(f, "Set([])")?;
                        completed = true;
                    } else {
                        write!(f, "Set([")?;
                        stack.push(DFrame::Set { items, idx: 0 });
                        node = &items[0];
                    }
                }
                Value::Dict(entries) => {
                    if entries.is_empty() {
                        write!(f, "Dict([])")?;
                        completed = true;
                    } else {
                        write!(f, "Dict([(")?;
                        stack.push(DFrame::Dict {
                            entries,
                            idx: 0,
                            value_stage: false,
                        });
                        node = &entries[0].0;
                    }
                }
                Value::Association(k, v) => {
                    write!(f, "Association(")?;
                    stack.push(DFrame::Association {
                        value: v,
                        value_stage: false,
                    });
                    node = k;
                }
                Value::Point(x, y) => {
                    write!(f, "Point(")?;
                    stack.push(DFrame::Point {
                        y,
                        value_stage: false,
                    });
                    node = x;
                }
                Value::Record(record) => {
                    write!(
                        f,
                        "Record(StoreRecord {{ class_name: {:?}, fields: [",
                        record.class_name
                    )?;
                    if record.fields.is_empty() {
                        write!(f, "] }})")?;
                        completed = true;
                    } else {
                        write!(f, "({:?}, ", record.fields[0].0)?;
                        stack.push(DFrame::Record { record, idx: 0 });
                        node = &record.fields[0].1;
                    }
                }
            }
        }
    }
}

impl Value {
    /// Constructs an association `key -> value`.
    pub fn association(key: Value, value: Value) -> Value {
        Value::Association(Box::new(key), Box::new(value))
    }

    /// Constructs a point `x @ y`.
    pub fn point(x: Value, y: Value) -> Value {
        Value::Point(Box::new(x), Box::new(y))
    }
}

impl Value {
    /// Takes the value out by move, leaving `Value::Nil` in its place.
    /// (Manual `Drop` means payloads cannot be moved out by by-value
    /// destructuring — E0509 — so use `take` / `into_*` instead.)
    pub fn take(&mut self) -> Value {
        core::mem::replace(self, Value::Nil)
    }

    /// Extracts the `String` payload by move, or returns `Err(self)`
    /// unchanged if this is not a `String` value.
    pub fn into_string(mut self) -> Result<String, Self> {
        if matches!(self, Value::String(_)) {
            let s = match &mut self {
                Value::String(s) => core::mem::take(s),
                _ => unreachable!(),
            };
            Ok(s)
        } else {
            Err(self)
        }
    }

    /// Extracts the `Symbol` payload by move, or returns `Err(self)`
    /// unchanged if this is not a `Symbol` value.
    pub fn into_symbol(mut self) -> Result<String, Self> {
        if matches!(self, Value::Symbol(_)) {
            let s = match &mut self {
                Value::Symbol(s) => core::mem::take(s),
                _ => unreachable!(),
            };
            Ok(s)
        } else {
            Err(self)
        }
    }

    /// Extracts the `Bytes` payload by move, or returns `Err(self)`
    /// unchanged if this is not a `Bytes` value.
    pub fn into_bytes(mut self) -> Result<Vec<u8>, Self> {
        if matches!(self, Value::Bytes(_)) {
            let b = match &mut self {
                Value::Bytes(b) => core::mem::take(b),
                _ => unreachable!(),
            };
            Ok(b)
        } else {
            Err(self)
        }
    }

    /// Extracts the `Array` payload by move, or returns `Err(self)`
    /// unchanged if this is not an `Array` value.
    pub fn into_array(mut self) -> Result<Vec<Value>, Self> {
        if matches!(self, Value::Array(_)) {
            let a = match &mut self {
                Value::Array(a) => core::mem::take(a),
                _ => unreachable!(),
            };
            Ok(a)
        } else {
            Err(self)
        }
    }

    /// Extracts the `Set` payload by move, or returns `Err(self)`
    /// unchanged if this is not a `Set` value.
    pub fn into_set(mut self) -> Result<Vec<Value>, Self> {
        if matches!(self, Value::Set(_)) {
            let a = match &mut self {
                Value::Set(a) => core::mem::take(a),
                _ => unreachable!(),
            };
            Ok(a)
        } else {
            Err(self)
        }
    }

    /// Extracts the `Dict` payload by move, or returns `Err(self)`
    /// unchanged if this is not a `Dict` value.
    pub fn into_dict(mut self) -> Result<Vec<(Value, Value)>, Self> {
        if matches!(self, Value::Dict(_)) {
            let d = match &mut self {
                Value::Dict(d) => core::mem::take(d),
                _ => unreachable!(),
            };
            Ok(d)
        } else {
            Err(self)
        }
    }

    /// Extracts the `(key, value)` payloads by move, or returns
    /// `Err(self)` unchanged if this is not an `Association` value.
    pub fn into_association(mut self) -> Result<(Value, Value), Self> {
        if matches!(self, Value::Association(..)) {
            let pair = match &mut self {
                Value::Association(k, v) => (
                    core::mem::replace(&mut **k, Value::Nil),
                    core::mem::replace(&mut **v, Value::Nil),
                ),
                _ => unreachable!(),
            };
            Ok(pair)
        } else {
            Err(self)
        }
    }

    /// Extracts the `(x, y)` payloads by move, or returns `Err(self)`
    /// unchanged if this is not a `Point` value.
    pub fn into_point(mut self) -> Result<(Value, Value), Self> {
        if matches!(self, Value::Point(..)) {
            let pair = match &mut self {
                Value::Point(x, y) => (
                    core::mem::replace(&mut **x, Value::Nil),
                    core::mem::replace(&mut **y, Value::Nil),
                ),
                _ => unreachable!(),
            };
            Ok(pair)
        } else {
            Err(self)
        }
    }

    /// Extracts the `Record` payload by move, or returns `Err(self)`
    /// unchanged if this is not a `Record` value.
    pub fn into_record(mut self) -> Result<StoreRecord, Self> {
        if matches!(self, Value::Record(_)) {
            let r = match &mut self {
                Value::Record(r) => core::mem::take(r),
                _ => unreachable!(),
            };
            Ok(r)
        } else {
            Err(self)
        }
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}

impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Value::Int(v)
    }
}

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Float(v)
    }
}

impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::String(v)
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::String(v.to_owned())
    }
}

impl From<char> for Value {
    fn from(v: char) -> Self {
        Value::Char(v)
    }
}

/// A tagged domain record (`ClassName field1: v1 field2: v2`).
///
/// Any uppercase class name outside the built-in collection classes
/// (`Dictionary`, `IdentityDictionary`, `OrderedCollection`, `Array`,
/// `Set`) is treated as a record class. Fields keep insertion order;
/// setting an existing field replaces its value in place.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StoreRecord {
    pub class_name: String,
    pub fields: Vec<(String, Value)>,
}

impl StoreRecord {
    pub fn new(class_name: impl Into<String>) -> Self {
        StoreRecord {
            class_name: class_name.into(),
            fields: Vec::new(),
        }
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    /// Sets a field, replacing the value in place if the field already
    /// exists (preserving its original position).
    pub fn set_field(&mut self, name: impl Into<String>, value: Value) {
        let name = name.into();
        if let Some(slot) = self.fields.iter_mut().find(|(n, _)| *n == name) {
            slot.1 = value;
        } else {
            self.fields.push((name, value));
        }
    }
}

/// One framed record in a `!`-delimited chunk stream.
#[derive(Debug, Clone, PartialEq)]
pub struct StoreChunk {
    /// Metadata header chunk value, if present. `None` marks a standalone
    /// payload chunk. (A header that literally parses to `nil` is
    /// `Some(Value::Nil)`.)
    pub header: Option<Value>,
    pub value: Value,
}

impl StoreChunk {
    pub fn new(value: Value, header: Option<Value>) -> Self {
        StoreChunk { header, value }
    }
}
