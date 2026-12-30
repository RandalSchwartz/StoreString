use alloc::{borrow::ToOwned, collections::BTreeMap, format, string::String, vec::Vec};

use crate::error::{Result, StoreStringError};
use crate::lexer::{is_with_selector, selector_keys, BinOp, Lexer, TokKind, Token};
use crate::value::{CanonRef, StoreRecord, Value};
use crate::ParseOptions;

/// Floor for the syntactic-recursion cap (grouping parentheses and
/// literal arrays), independent of the semantic `max_depth`. The actual
/// cap scales with `max_depth` (see `Parser::new`) so configurations
/// with `max_depth > 256` are not rejected early, while `((((...))))`
/// inputs whose constructed value is shallow still cannot exhaust the
/// call stack.
const HARD_RECURSION_DEPTH: usize = 256;

/// Intermediate evaluation object: either a constructed data value or a
/// not-yet-consumed class reference (only valid as the receiver of `new`,
/// a `with:` constructor, or a tagged-record keyword constructor).
///
/// `depth` is the structural nesting depth of the constructed value:
/// leaves are 0, each container/association/point/record adds one level
/// over its deepest child. Every constructor checks this against
/// `max_depth`, so any value the parser produces has depth <= max_depth
/// and its canonical stringification (one paren level per constructor)
/// reparses within the same budget — the parse/stringify round-trip
/// invariant the fuzz targets assert.
#[derive(Debug, Clone)]
enum ObjKind {
    Value(Value),
    ClassRef(String, usize),
}

/// Membership/position index maintained alongside a `Set`/`Dict`/
/// `Record` under construction, so inserts are `O(log N)` instead of
/// a linear `Vec` scan per insert (`O(N^2)` total — seconds-to-minutes
/// for the ~500k-element collections the default 16 MiB / 1M-element
/// limits admit). The insertion-ordered `Vec<Value>` remains the
/// source of truth for order; the index only mirrors it.
///
/// Order-based membership index for `Set`/`Dict` under construction:
/// an AVL tree (arena-allocated in a `Vec`) over positions in the
/// insertion-ordered entries `Vec`, comparing candidates against
/// entries with the iterative `CanonRef` order. Deterministic
/// `O(log N)` search/insert for every input — no hashing (hence no
/// hash-collision DoS, no whole-subtree re-hashing), no leaf-buffer
/// clones (nodes hold only a position + child links), and
/// comparisons early-exit at the first differing component.
#[derive(Debug, Clone)]
struct AvlNode {
    idx: usize,
    left: Option<usize>,
    right: Option<usize>,
    height: u32,
}

#[derive(Debug, Clone, Default)]
struct AvlIndex {
    nodes: Vec<AvlNode>,
    root: Option<usize>,
}

impl AvlIndex {
    fn find(&self, cmp: &dyn Fn(usize) -> core::cmp::Ordering) -> Option<usize> {
        let mut cur = self.root;
        while let Some(n) = cur {
            let node = &self.nodes[n];
            match cmp(node.idx) {
                core::cmp::Ordering::Equal => return Some(node.idx),
                core::cmp::Ordering::Less => cur = node.left,
                core::cmp::Ordering::Greater => cur = node.right,
            }
        }
        None
    }

    fn insert(&mut self, idx: usize, cmp: &dyn Fn(usize) -> core::cmp::Ordering) {
        self.root = avl_insert(&mut self.nodes, self.root, idx, cmp);
    }
}

fn avl_height(nodes: &[AvlNode], link: Option<usize>) -> u32 {
    link.map_or(0, |i| nodes[i].height)
}

fn avl_update(nodes: &mut [AvlNode], link: Option<usize>) {
    if let Some(i) = link {
        let h = 1 + avl_height(nodes, nodes[i].left).max(avl_height(nodes, nodes[i].right));
        nodes[i].height = h;
    }
}

fn avl_rotate_right(nodes: &mut [AvlNode], y: usize) -> usize {
    let x = nodes[y].left.expect("rotate right requires left child");
    let t = nodes[x].right;
    nodes[x].right = Some(y);
    nodes[y].left = t;
    avl_update(nodes, Some(y));
    avl_update(nodes, Some(x));
    x
}

fn avl_rotate_left(nodes: &mut [AvlNode], x: usize) -> usize {
    let y = nodes[x].right.expect("rotate left requires right child");
    let t = nodes[y].left;
    nodes[y].left = Some(x);
    nodes[x].right = t;
    avl_update(nodes, Some(x));
    avl_update(nodes, Some(y));
    y
}

fn avl_insert(
    nodes: &mut Vec<AvlNode>,
    root: Option<usize>,
    idx: usize,
    cmp: &dyn Fn(usize) -> core::cmp::Ordering,
) -> Option<usize> {
    use core::cmp::Ordering;
    // Iterative descent recording the ancestor path (AVL height is
    // O(log N), so the path stays tiny), then unwind rebalancing.
    // `Equal` means order-equal but not `PartialEq`-equal (only
    // reachable for `NaN`-bearing values, which callers verify
    // separately); those insert to the right as distinct nodes.
    let mut path: Vec<usize> = Vec::new();
    let mut cur = root;
    loop {
        match cur {
            None => {
                let pos = nodes.len();
                nodes.push(AvlNode {
                    idx,
                    left: None,
                    right: None,
                    height: 1,
                });
                match path.last() {
                    Some(&parent) => {
                        if cmp(nodes[parent].idx) == Ordering::Less {
                            nodes[parent].left = Some(pos);
                        } else {
                            nodes[parent].right = Some(pos);
                        }
                    }
                    None => return Some(pos),
                }
                break;
            }
            Some(n) => {
                path.push(n);
                cur = if cmp(nodes[n].idx) == Ordering::Less {
                    nodes[n].left
                } else {
                    nodes[n].right
                };
            }
        }
    }
    let mut new_root = root;
    for i in (0..path.len()).rev() {
        let anc = path[i];
        avl_update(nodes, Some(anc));
        let balance =
            avl_height(nodes, nodes[anc].left) as i32 - avl_height(nodes, nodes[anc].right) as i32;
        let mut sub = anc;
        if balance > 1 {
            let l = nodes[anc].left.expect("left-heavy requires left child");
            // Left-right case (including order-Equal right-branching
            // inserts under `l`): inner rotation first. The predicate
            // must be `!= Less`, not `== Greater`, or Equal inserts
            // would skip it and leave balance -2.
            if cmp(nodes[l].idx) != Ordering::Less {
                let new_left = avl_rotate_left(nodes, l);
                nodes[anc].left = Some(new_left);
            }
            sub = avl_rotate_right(nodes, anc);
        } else if balance < -1 {
            let r = nodes[anc].right.expect("right-heavy requires right child");
            if cmp(nodes[r].idx) == Ordering::Less {
                let new_right = avl_rotate_right(nodes, r);
                nodes[anc].right = Some(new_right);
            }
            sub = avl_rotate_left(nodes, anc);
        }
        if i == 0 {
            new_root = Some(sub);
        } else {
            let parent = path[i - 1];
            if nodes[parent].left == Some(anc) {
                nodes[parent].left = Some(sub);
            } else {
                nodes[parent].right = Some(sub);
            }
        }
    }
    new_root
}

#[derive(Debug, Clone)]
enum CollectionIndex {
    Set(AvlIndex),
    Dict(AvlIndex),
    Record(BTreeMap<String, usize>),
}

/// Total node + leaf-buffer weight of a subtree (1 per node, plus
/// `String`/`Symbol`/`Bytes` payload lengths scaled down by
/// `size_of::<Value>()`), computed iteratively. Charged against
/// `max_elements` when the parser is forced to clone a subtree
/// (retained cascade/binary receivers), so total clone work stays
/// proportional to the element budget instead of unbounded
/// `size x count` memcpy amplification — while a single multi-MiB
/// leaf (input budget is 16 MiB vs 1M elements by default) is not
/// falsely rejected for costing its raw byte length in elements.
/// Scaling by the `Value` size keeps worst-case clone memcpy
/// bounded by roughly `size_of::<Value>()` bytes per charged
/// element.
fn subtree_weight(v: &Value) -> usize {
    fn scaled_len(len: usize) -> usize {
        len / core::mem::size_of::<Value>()
    }
    fn leaf_extra(v: &Value) -> usize {
        match v {
            Value::String(s) | Value::Symbol(s) => scaled_len(s.len()),
            Value::Bytes(data) => scaled_len(data.len()),
            _ => 0,
        }
    }
    match v {
        Value::Nil
        | Value::Bool(_)
        | Value::Int(_)
        | Value::Float(_)
        | Value::String(_)
        | Value::Symbol(_)
        | Value::Char(_)
        | Value::Bytes(_) => return 1usize.saturating_add(leaf_extra(v)),
        _ => {}
    }
    fn is_container(v: &Value) -> bool {
        matches!(
            v,
            Value::Array(_)
                | Value::Set(_)
                | Value::Dict(_)
                | Value::Record(_)
                | Value::Association(..)
                | Value::Point(..)
        )
    }
    // Leaves are counted inline at expansion time and never pushed;
    // only containers go on the stack, so stack size (and growth
    // reallocations) stay proportional to container count, not
    // total node count.
    let mut total = 1usize.saturating_add(leaf_extra(v));
    let mut stack: Vec<&Value> = Vec::new();
    stack.push(v);
    while let Some(current) = stack.pop() {
        match current {
            Value::Array(items) | Value::Set(items) => {
                for item in items {
                    total = total.saturating_add(1).saturating_add(leaf_extra(item));
                    if is_container(item) {
                        stack.push(item);
                    }
                }
            }
            Value::Dict(entries) => {
                for (k, val) in entries {
                    for item in [k, val] {
                        total = total.saturating_add(1).saturating_add(leaf_extra(item));
                        if is_container(item) {
                            stack.push(item);
                        }
                    }
                }
            }
            Value::Association(k, val) | Value::Point(k, val) => {
                for item in [k, val] {
                    total = total.saturating_add(1).saturating_add(leaf_extra(item));
                    if is_container(item) {
                        stack.push(item);
                    }
                }
            }
            Value::Record(record) => {
                total = total.saturating_add(scaled_len(record.class_name.len()));
                for (name, val) in &record.fields {
                    total = total
                        .saturating_add(scaled_len(name.len()))
                        .saturating_add(1)
                        .saturating_add(leaf_extra(val));
                    if is_container(val) {
                        stack.push(val);
                    }
                }
            }
            _ => {}
        }
    }
    total
}

#[derive(Debug, Clone)]
struct Obj {
    kind: ObjKind,
    depth: usize,
    index: Option<CollectionIndex>,
}

impl Obj {
    fn leaf(value: Value) -> Self {
        Obj {
            kind: ObjKind::Value(value),
            depth: 0,
            index: None,
        }
    }

    fn wrapped(value: Value, depth: usize) -> Self {
        Obj {
            kind: ObjKind::Value(value),
            depth,
            index: None,
        }
    }

    fn wrapped_with_index(value: Value, depth: usize, index: Option<CollectionIndex>) -> Self {
        Obj {
            kind: ObjKind::Value(value),
            depth,
            index,
        }
    }

    fn class_ref(name: String, pos: usize) -> Self {
        Obj {
            kind: ObjKind::ClassRef(name, pos),
            depth: 0,
            index: None,
        }
    }

    /// Builds the collection index from the current value on first use
    /// (for values not constructed through an indexed path).
    fn ensure_collection_index(&mut self) {
        if self.index.is_some() {
            return;
        }
        let index = match &self.kind {
            ObjKind::Value(Value::Set(items)) => {
                let mut tree = AvlIndex::default();
                for idx in 0..items.len() {
                    tree.insert(idx, &|i: usize| {
                        CanonRef(&items[idx]).cmp(&CanonRef(&items[i]))
                    });
                }
                Some(CollectionIndex::Set(tree))
            }
            ObjKind::Value(Value::Dict(entries)) => {
                let mut tree = AvlIndex::default();
                for idx in 0..entries.len() {
                    tree.insert(idx, &|i: usize| {
                        CanonRef(&entries[idx].0).cmp(&CanonRef(&entries[i].0))
                    });
                }
                Some(CollectionIndex::Dict(tree))
            }
            ObjKind::Value(Value::Record(record)) => {
                let mut map = BTreeMap::new();
                for (idx, (name, _)) in record.fields.iter().enumerate() {
                    map.insert(name.clone(), idx);
                }
                Some(CollectionIndex::Record(map))
            }
            _ => None,
        };
        self.index = index;
    }

    fn into_value(self) -> Result<Value> {
        match self.kind {
            ObjKind::Value(v) => Ok(v),
            ObjKind::ClassRef(name, pos) => Err(StoreStringError::at(
                format!("Bare class reference '{name}' is not a valid value"),
                pos,
            )),
        }
    }

    fn as_value(&self) -> Result<Value> {
        match &self.kind {
            ObjKind::Value(v) => Ok(v.clone()),
            ObjKind::ClassRef(name, pos) => Err(StoreStringError::at(
                format!("Bare class reference '{name}' is not a valid value"),
                *pos,
            )),
        }
    }
}

/// Result of parsing an expression level: the receiver of the first
/// message send at this level (needed for cascades), the resulting
/// value, and whether any message was sent. `receiver` is populated
/// lazily — only once a message is actually sent — so plain primaries
/// never deep-clone their resulting subtree. Mirrors the threading in
/// the JavaScript/Dart/Perl reference implementations.
struct EvalResult {
    receiver: Option<Obj>,
    value: Obj,
    has_message: bool,
}

/// A completed subexpression value on its way to a continuation task:
/// either a bare `Obj` (primary/cascade results) or an `EvalResult`
/// threading receiver/message state through unary/binary/keyword tails.
enum Reg {
    Obj(Obj),
    Eval(EvalResult),
}

#[derive(Clone, Copy)]
enum KwCompletion {
    First,
    CascadeSegment,
}

/// Continuation tasks for the explicit-stack expression machine
/// (`Parser::parse_machine`). Nesting depth lives in this heap `Vec`,
/// never in call frames, so arbitrarily deep (within the configured
/// counters) parenthesized/keyword/binary nesting parses on any
/// thread stack. The grammar is a finite, side-effect-free
/// construction subset, so every send's continuation is one of these
/// fixed shapes.
enum Task {
    EvalPrimary,
    /// Evaluates trailing unary sends on the primary. With
    /// `preserve_receiver`, a `yourself` followed by `;` parks the
    /// value as the cascade receiver (the dummy result is dropped
    /// unread by `CascadeLoop`); without it (binary RHS / keyword
    /// argument subexpressions, whose consumers drop the receiver
    /// unread), `yourself` moves the value through.
    UnaryAfterPrimary {
        preserve_receiver: bool,
    },
    BinaryEnter {
        preserve_receiver: bool,
    },
    BinaryLoop {
        receiver: Option<Obj>,
        value: Obj,
        preserve_receiver: bool,
    },
    BinarySend {
        receiver: Option<Obj>,
        lhs: Obj,
        op: BinOp,
        pos: usize,
        preserve_receiver: bool,
    },
    KeywordTail,
    KeywordArgs {
        receiver: Obj,
        selector: String,
        pos: usize,
        args: Vec<Obj>,
        expecting_arg: bool,
        completion: KwCompletion,
    },
    CascadeEnter,
    CascadeLoop {
        receiver: Option<Obj>,
        value: Obj,
        has_message: bool,
    },
    CascadeSegBinarySend {
        receiver: Obj,
        op: BinOp,
        pos: usize,
    },
    CloseParen,
}

fn take_obj(reg: &mut Option<Reg>) -> Obj {
    match reg.take() {
        Some(Reg::Obj(obj)) => obj,
        _ => panic!("internal parser stack invariant: expected Obj"),
    }
}

fn take_eval(reg: &mut Option<Reg>) -> EvalResult {
    match reg.take() {
        Some(Reg::Eval(ev)) => ev,
        _ => panic!("internal parser stack invariant: expected Eval"),
    }
}

/// Pushes tasks evaluating a unary-level subexpression
/// (primary + unary tail), leaving its `Eval` in the register.
/// `preserve_receiver` is true only where a cascade may follow
/// within this machine (roots); subexpression contexts pass false.
fn push_eval_unary(stack: &mut Vec<Task>, preserve_receiver: bool) {
    stack.push(Task::UnaryAfterPrimary { preserve_receiver });
    stack.push(Task::EvalPrimary);
}

pub(crate) struct Parser<'a> {
    lexer: Lexer<'a>,
    current: Token,
    recursion_depth: usize,
    max_recursion: usize,
    max_depth: usize,
    max_elements: usize,
    elements: usize,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(
        mut lexer: Lexer<'a>,
        options: ParseOptions,
        initial_elements: usize,
    ) -> Result<Self> {
        let current = lexer.next_token()?;
        Ok(Parser {
            lexer,
            current,
            recursion_depth: 0,
            max_recursion: options
                .max_depth
                .saturating_add(192)
                .max(HARD_RECURSION_DEPTH),
            max_depth: options.max_depth,
            max_elements: options.max_elements,
            elements: initial_elements,
        })
    }

    pub(crate) fn elements(&self) -> usize {
        self.elements
    }

    fn peek(&self) -> &Token {
        &self.current
    }

    fn peek_binop(&self) -> Option<(BinOp, usize)> {
        match &self.peek().kind {
            TokKind::BinOp(op) => Some((*op, self.peek().pos)),
            _ => None,
        }
    }

    fn next(&mut self) -> Result<Token> {
        // Move the current token out (replacing it with the following
        // one) instead of cloning it: cloning allocated a fresh
        // `String` for every Str/Ident/Keyword/Symbol token only to
        // discard the original on the next line. On lexer error the
        // current token is left untouched and the error propagates.
        let next_tok = self.lexer.next_token()?;
        Ok(core::mem::replace(&mut self.current, next_tok))
    }

    fn enter_recursion(&mut self) -> Result<()> {
        self.recursion_depth += 1;
        if self.recursion_depth > self.max_recursion {
            return Err(StoreStringError::at(
                format!(
                    "Maximum syntactic nesting depth ({}) exceeded",
                    self.max_recursion
                ),
                self.peek().pos,
            ));
        }
        Ok(())
    }

    fn leave_recursion(&mut self) {
        self.recursion_depth -= 1;
    }

    fn check_depth(&self, depth: usize, pos: usize) -> Result<()> {
        if depth > self.max_depth {
            return Err(StoreStringError::at(
                format!("Maximum nesting depth ({}) exceeded", self.max_depth),
                pos,
            ));
        }
        Ok(())
    }

    fn charge_elements(&mut self, n: usize, pos: usize) -> Result<()> {
        self.elements = self
            .elements
            .checked_add(n)
            .ok_or_else(|| StoreStringError::at("Maximum element count exceeded", pos))?;
        if self.elements > self.max_elements {
            return Err(StoreStringError::at(
                format!("Maximum element count ({}) exceeded", self.max_elements),
                pos,
            ));
        }
        Ok(())
    }

    pub(crate) fn parse_document(&mut self) -> Result<Value> {
        let val = self.parse_machine()?;
        if !matches!(self.peek().kind, TokKind::Eof) {
            let tok = self.peek();
            return Err(StoreStringError::at(
                format!("Unexpected token '{}'", tok.label()),
                tok.pos,
            ));
        }
        val.into_value()
    }

    /// Explicit-stack expression evaluator: a CEK-style loop over
    /// continuation `Task`s with a single result register. Replaces
    /// the mutually recursive cascade/keyword/binary/unary descent,
    /// so nesting depth is bounded by the `max_recursion`/`max_depth`
    /// counters (heap frames), not by the OS call stack. Send
    /// semantics, charging, depth checks, and error offsets are
    /// exactly those of the recursive formulation.
    fn parse_machine(&mut self) -> Result<Obj> {
        // Reserve for a typical expression's task depth up front:
        // growing from zero reallocates (and copies) several times
        // even for shallow inputs, and this stack is allocated per
        // chunk body/header in chunk streams. Tasks are large
        // (keyword/cascade continuations carry `Obj`s), so the
        // reserve is kept modest; deeper inputs still grow
        // amortized beyond it.
        let mut stack: Vec<Task> = Vec::with_capacity(16);
        // Execution order: EvalPrimary, UnaryAfterPrimary, BinaryEnter,
        // KeywordTail, CascadeEnter (push in reverse).
        stack.push(Task::CascadeEnter);
        stack.push(Task::KeywordTail);
        stack.push(Task::BinaryEnter {
            preserve_receiver: true,
        });
        push_eval_unary(&mut stack, true);
        let mut reg: Option<Reg> = None;

        while let Some(task) = stack.pop() {
            match task {
                Task::EvalPrimary => {
                    // Dispatch on a copy-only tag, then move owned
                    // payloads (String/Vec) out via `next()` instead
                    // of cloning: this previously cloned the token
                    // and its kind (plus the clone inside `next()`),
                    // allocating up to three Strings per primary that
                    // were then discarded.
                    #[derive(Clone, Copy)]
                    enum Primary {
                        Int(i64),
                        Float(f64),
                        Char(char),
                        Owned,
                        HashLParen,
                        LParen,
                        Other,
                    }
                    let primary = match &self.peek().kind {
                        TokKind::Int(v) => Primary::Int(*v),
                        TokKind::Float(v) => Primary::Float(*v),
                        TokKind::Char(c) => Primary::Char(*c),
                        TokKind::Str(_)
                        | TokKind::Bytes(_)
                        | TokKind::Symbol(_)
                        | TokKind::Ident(_) => Primary::Owned,
                        TokKind::HashLParen => Primary::HashLParen,
                        TokKind::LParen => Primary::LParen,
                        _ => Primary::Other,
                    };
                    match primary {
                        Primary::Int(v) => {
                            self.next()?;
                            reg = Some(Reg::Obj(Obj::leaf(Value::Int(v))));
                        }
                        Primary::Float(v) => {
                            self.next()?;
                            reg = Some(Reg::Obj(Obj::leaf(Value::Float(v))));
                        }
                        Primary::Char(c) => {
                            self.next()?;
                            reg = Some(Reg::Obj(Obj::leaf(Value::Char(c))));
                        }
                        Primary::Owned => {
                            let tok = self.next()?;
                            let pos = tok.pos;
                            let obj = match tok.kind {
                                TokKind::Str(v) => Obj::leaf(Value::String(v)),
                                TokKind::Bytes(v) => Obj::leaf(Value::Bytes(v)),
                                TokKind::Symbol(s) => Obj::leaf(Value::Symbol(s)),
                                TokKind::Ident(word) => match word.as_str() {
                                    "nil" => Obj::leaf(Value::Nil),
                                    "true" => Obj::leaf(Value::Bool(true)),
                                    "false" => Obj::leaf(Value::Bool(false)),
                                    _ if word
                                        .chars()
                                        .next()
                                        .map(|c| c.is_ascii_uppercase())
                                        .unwrap_or(false) =>
                                    {
                                        Obj::class_ref(word, pos)
                                    }
                                    _ => {
                                        return Err(StoreStringError::at(
                                            format!("Unknown identifier '{word}'"),
                                            pos,
                                        ));
                                    }
                                },
                                _ => {
                                    unreachable!("Primary::Owned guarantees an owned payload")
                                }
                            };
                            reg = Some(Reg::Obj(obj));
                        }
                        Primary::HashLParen => {
                            self.next()?;
                            let (items, depth) = self.parse_literal_array()?;
                            reg = Some(Reg::Obj(Obj::wrapped(Value::Array(items), depth)));
                        }
                        Primary::LParen => {
                            // Consume the run of grouping parens, then
                            // schedule: innermost cascade, then for each
                            // outer level a CloseParen followed by that
                            // level's unary/binary/keyword/cascade
                            // continuations. All frames are heap tasks.
                            let mut opened = 0usize;
                            while matches!(self.peek().kind, TokKind::LParen) {
                                self.enter_recursion()?;
                                self.next()?;
                                opened += 1;
                            }
                            // Exact task count: one CloseParen per
                            // level, plus four continuation tasks for
                            // every level but the innermost.
                            let mut seq: Vec<Task> =
                                Vec::with_capacity(opened.saturating_mul(5).saturating_sub(4));
                            for i in 0..opened {
                                seq.push(Task::CloseParen);
                                if i + 1 < opened {
                                    seq.push(Task::UnaryAfterPrimary {
                                        preserve_receiver: true,
                                    });
                                    seq.push(Task::BinaryEnter {
                                        preserve_receiver: true,
                                    });
                                    seq.push(Task::KeywordTail);
                                    seq.push(Task::CascadeEnter);
                                }
                            }
                            for t in seq.into_iter().rev() {
                                stack.push(t);
                            }
                            stack.push(Task::CascadeEnter);
                            stack.push(Task::KeywordTail);
                            stack.push(Task::BinaryEnter {
                                preserve_receiver: true,
                            });
                            push_eval_unary(&mut stack, true);
                        }
                        Primary::Other => {
                            let tok = self.peek();
                            return Err(StoreStringError::at(
                                format!("Unexpected token '{}'", tok.label()),
                                tok.pos,
                            ));
                        }
                    }
                }
                Task::UnaryAfterPrimary { preserve_receiver } => {
                    let mut value = take_obj(&mut reg);
                    if !matches!(self.peek().kind, TokKind::Ident(_)) {
                        reg = Some(Reg::Eval(EvalResult {
                            receiver: None,
                            value,
                            has_message: false,
                        }));
                    } else {
                        let mut receiver: Option<Obj> = None;
                        while matches!(self.peek().kind, TokKind::Ident(_)) {
                            let sel = self.next()?;
                            let pos = sel.pos;
                            let name = match sel.kind {
                                TokKind::Ident(name) => name,
                                _ => unreachable!(),
                            };
                            if name == "yourself" {
                                if preserve_receiver && matches!(self.peek().kind, TokKind::Semi) {
                                    // Cascade root with a segment
                                    // following: park the value itself
                                    // as the cascade receiver and leave
                                    // a dummy `nil` result, which
                                    // `CascadeLoop` drops unread when
                                    // the next segment overwrites it
                                    // (mirrors non-terminal cascade
                                    // `yourself` below). Moving instead
                                    // of cloning charges only the send
                                    // itself — no false rejection of
                                    // large leaves.
                                    self.charge_elements(1, pos)?;
                                    receiver = Some(value);
                                    value = Obj::leaf(Value::Nil);
                                } else {
                                    // No cascade follows in this
                                    // context (subexpression consumers
                                    // drop the receiver unread), or no
                                    // `;` follows this send (another
                                    // unary send may): pass the value
                                    // through by move for the usual
                                    // 1-element charge — no clone, no
                                    // weight charge.
                                    self.charge_elements(1, pos)?;
                                    receiver = None;
                                }
                                continue;
                            }
                            receiver = Some(value);
                            value = self.send_unary(
                                receiver.as_ref().expect("unary receiver"),
                                &name,
                                pos,
                            )?;
                        }
                        reg = Some(Reg::Eval(EvalResult {
                            receiver,
                            value,
                            has_message: true,
                        }));
                    }
                }
                Task::BinaryEnter { preserve_receiver } => {
                    let ev = take_eval(&mut reg);
                    if self.peek_binop().is_none() {
                        reg = Some(Reg::Eval(ev));
                    } else {
                        stack.push(Task::BinaryLoop {
                            receiver: None,
                            value: ev.value,
                            preserve_receiver,
                        });
                    }
                }
                Task::BinaryLoop {
                    receiver,
                    value,
                    preserve_receiver,
                } => {
                    if let Some((op, pos)) = self.peek_binop() {
                        self.next()?;
                        stack.push(Task::BinarySend {
                            receiver,
                            lhs: value,
                            op,
                            pos,
                            preserve_receiver,
                        });
                        push_eval_unary(&mut stack, false);
                    } else {
                        reg = Some(Reg::Eval(EvalResult {
                            receiver,
                            value,
                            has_message: true,
                        }));
                    }
                }
                Task::BinarySend {
                    receiver: _prior_receiver,
                    lhs,
                    op,
                    pos,
                    preserve_receiver,
                } => {
                    let rhs = take_eval(&mut reg).value;
                    // Preserve the pre-send LHS as cascade receiver only
                    // when a `;` follows the whole binary chain.
                    let preserve = preserve_receiver && matches!(self.peek().kind, TokKind::Semi);
                    let (new_value, kept) = self.send_binary_moved(lhs, op, rhs, pos, preserve)?;
                    stack.push(Task::BinaryLoop {
                        receiver: kept,
                        value: new_value,
                        preserve_receiver,
                    });
                }
                Task::KeywordTail => {
                    let ev = take_eval(&mut reg);
                    if matches!(self.peek().kind, TokKind::Keyword(_)) {
                        stack.push(Task::KeywordArgs {
                            receiver: ev.value,
                            selector: String::new(),
                            pos: 0,
                            args: Vec::new(),
                            expecting_arg: false,
                            completion: KwCompletion::First,
                        });
                    } else {
                        reg = Some(Reg::Eval(ev));
                    }
                }
                Task::KeywordArgs {
                    mut receiver,
                    mut selector,
                    mut pos,
                    mut args,
                    expecting_arg,
                    completion,
                } => {
                    if expecting_arg {
                        let ev = take_eval(&mut reg);
                        args.push(ev.value);
                    }
                    if matches!(self.peek().kind, TokKind::Keyword(_)) {
                        let tok = self.next()?;
                        if selector.is_empty() {
                            pos = tok.pos;
                        }
                        match tok.kind {
                            // Move the first segment's allocation
                            // into the selector instead of copying
                            // it into a freshly grown String.
                            TokKind::Keyword(kw) => {
                                if selector.is_empty() {
                                    selector = kw;
                                } else {
                                    selector.push_str(&kw);
                                }
                            }
                            _ => unreachable!("peek guaranteed a Keyword token"),
                        }
                        stack.push(Task::KeywordArgs {
                            receiver,
                            selector,
                            pos,
                            args,
                            expecting_arg: true,
                            completion,
                        });
                        // Evaluate the argument as a binary-level
                        // subexpression (receiver discarded).
                        stack.push(Task::BinaryEnter {
                            preserve_receiver: false,
                        });
                        push_eval_unary(&mut stack, false);
                    } else {
                        let need_result = !matches!(self.peek().kind, TokKind::Semi);
                        let result =
                            self.send_keyword(&mut receiver, &selector, args, pos, need_result)?;
                        match completion {
                            KwCompletion::First => {
                                reg = Some(Reg::Eval(EvalResult {
                                    receiver: Some(receiver),
                                    value: result,
                                    has_message: true,
                                }));
                            }
                            KwCompletion::CascadeSegment => {
                                stack.push(Task::CascadeLoop {
                                    receiver: Some(receiver),
                                    value: result,
                                    has_message: true,
                                });
                            }
                        }
                    }
                }
                Task::CascadeEnter => {
                    let ev = take_eval(&mut reg);
                    if !matches!(self.peek().kind, TokKind::Semi) {
                        reg = Some(Reg::Obj(ev.value));
                    } else if !ev.has_message {
                        return Err(StoreStringError::at(
                            "Cascade requires an initial message send",
                            self.peek().pos,
                        ));
                    } else {
                        stack.push(Task::CascadeLoop {
                            receiver: ev.receiver,
                            value: ev.value,
                            has_message: ev.has_message,
                        });
                    }
                }
                Task::CascadeLoop {
                    receiver,
                    value,
                    has_message,
                } => {
                    if !matches!(self.peek().kind, TokKind::Semi) {
                        reg = Some(Reg::Obj(value));
                    } else {
                        if !has_message {
                            return Err(StoreStringError::at(
                                "Cascade requires an initial message send",
                                self.peek().pos,
                            ));
                        }
                        self.next()?;
                        // Dispatch without cloning the peeked token:
                        // `BinOp` is Copy, and Keyword/Ident payloads
                        // are taken by value via `next()` where needed.
                        if matches!(self.peek().kind, TokKind::Keyword(_)) {
                            stack.push(Task::KeywordArgs {
                                receiver: receiver.expect("cascade receiver"),
                                selector: String::new(),
                                pos: 0,
                                args: Vec::new(),
                                expecting_arg: false,
                                completion: KwCompletion::CascadeSegment,
                            });
                        } else if let Some((op, _)) = self.peek_binop() {
                            let op_tok = self.next()?;
                            stack.push(Task::CascadeSegBinarySend {
                                receiver: receiver.expect("cascade receiver"),
                                op,
                                pos: op_tok.pos,
                            });
                            push_eval_unary(&mut stack, false);
                        } else if matches!(self.peek().kind, TokKind::Ident(_)) {
                            let sel = self.next()?;
                            let pos = sel.pos;
                            if let TokKind::Ident(name) = sel.kind {
                                if name == "yourself" && !matches!(self.peek().kind, TokKind::Semi)
                                {
                                    // Terminal `yourself`: move the
                                    // receiver out (no clone).
                                    reg = Some(Reg::Obj(receiver.expect("cascade receiver")));
                                } else if name == "yourself" {
                                    // Non-terminal `yourself`: result
                                    // is discarded by the next segment;
                                    // charge 1, park a placeholder.
                                    self.charge_elements(1, pos)?;
                                    stack.push(Task::CascadeLoop {
                                        receiver,
                                        value: Obj::leaf(Value::Nil),
                                        has_message: true,
                                    });
                                } else {
                                    let result = {
                                        let recv = receiver.as_ref().expect("cascade receiver");
                                        self.send_unary(recv, &name, pos)?
                                    };
                                    stack.push(Task::CascadeLoop {
                                        receiver,
                                        value: result,
                                        has_message: true,
                                    });
                                }
                            }
                        } else {
                            return Err(StoreStringError::at(
                                "Expected message after cascade ;",
                                self.peek().pos,
                            ));
                        }
                    }
                }
                Task::CascadeSegBinarySend { receiver, op, pos } => {
                    let rhs = take_eval(&mut reg).value;
                    let result = self.send_binary(&receiver, op, rhs, pos)?;
                    stack.push(Task::CascadeLoop {
                        receiver: Some(receiver),
                        value: result,
                        has_message: true,
                    });
                }
                Task::CloseParen => {
                    if !matches!(self.peek().kind, TokKind::RParen) {
                        return Err(StoreStringError::at("Expected ')'", self.peek().pos));
                    }
                    self.next()?;
                    self.leave_recursion();
                }
            }
        }
        match reg {
            Some(Reg::Obj(obj)) => Ok(obj),
            Some(Reg::Eval(ev)) => Ok(ev.value),
            None => Err(StoreStringError::at(
                "Unexpected end of input",
                self.peek().pos,
            )),
        }
    }

    fn parse_literal_array(&mut self) -> Result<(Vec<Value>, usize)> {
        // Explicit heap stack of in-progress arrays instead of one
        // call frame per nesting level, so `#(#(#(...)))` depth is
        // bounded by `max_recursion`/`max_depth` counters, not by the
        // OS thread stack. Charge/error behavior is unchanged.
        struct Frame {
            items: Vec<Value>,
            max_elem_depth: usize,
        }
        self.enter_recursion()?;
        let mut stack: Vec<Frame> = Vec::new();
        stack.push(Frame {
            items: Vec::new(),
            max_elem_depth: 0,
        });
        loop {
            let pos = self.peek().pos;
            // Owned payloads are moved out via `next()` instead of
            // cloning the peeked token (see `Task::EvalPrimary`).
            if matches!(
                self.peek().kind,
                TokKind::Str(_) | TokKind::Bytes(_) | TokKind::Symbol(_) | TokKind::Ident(_)
            ) {
                let tok = self.next()?;
                self.charge_elements(1, pos)?;
                let value = match tok.kind {
                    TokKind::Str(v) => Value::String(v),
                    TokKind::Bytes(v) => Value::Bytes(v),
                    TokKind::Symbol(s) => Value::Symbol(s),
                    TokKind::Ident(word) => match word.as_str() {
                        "nil" => Value::Nil,
                        "true" => Value::Bool(true),
                        "false" => Value::Bool(false),
                        _ => Value::Symbol(word),
                    },
                    _ => unreachable!("peek guaranteed an owned payload"),
                };
                stack
                    .last_mut()
                    .expect("literal array frame")
                    .items
                    .push(value);
                continue;
            }
            match &self.peek().kind {
                TokKind::RParen => {
                    self.next()?;
                    let frame = stack.pop().expect("literal array frame");
                    let depth = frame.max_elem_depth + 1;
                    self.check_depth(depth, pos)?;
                    self.leave_recursion();
                    match stack.last_mut() {
                        None => return Ok((frame.items, depth)),
                        Some(parent) => {
                            parent.max_elem_depth = parent.max_elem_depth.max(depth);
                            parent.items.push(Value::Array(frame.items));
                        }
                    }
                }
                TokKind::Eof => {
                    return Err(StoreStringError::at(
                        "Unterminated literal array #(...)",
                        pos,
                    ));
                }
                TokKind::LParen | TokKind::HashLParen => {
                    self.next()?;
                    self.charge_elements(1, pos)?;
                    self.enter_recursion()?;
                    stack.push(Frame {
                        items: Vec::new(),
                        max_elem_depth: 0,
                    });
                }
                TokKind::Int(v) => {
                    let v = *v;
                    self.next()?;
                    self.charge_elements(1, pos)?;
                    stack
                        .last_mut()
                        .expect("literal array frame")
                        .items
                        .push(Value::Int(v));
                }
                TokKind::Float(v) => {
                    let v = *v;
                    self.next()?;
                    self.charge_elements(1, pos)?;
                    stack
                        .last_mut()
                        .expect("literal array frame")
                        .items
                        .push(Value::Float(v));
                }
                TokKind::Char(c) => {
                    let c = *c;
                    self.next()?;
                    self.charge_elements(1, pos)?;
                    stack
                        .last_mut()
                        .expect("literal array frame")
                        .items
                        .push(Value::Char(c));
                }
                _ => {
                    return Err(StoreStringError::at(
                        format!(
                            "Unexpected token '{}' inside literal array",
                            self.peek().label()
                        ),
                        pos,
                    ));
                }
            }
        }
    }

    fn send_unary(&mut self, receiver: &Obj, selector: &str, pos: usize) -> Result<Obj> {
        if selector == "yourself" {
            // Cloning the receiver allocates a copy of its whole
            // subtree (and index); charge its weight, not just 1, so
            // repeated `yourself` sends stay proportional to the
            // element budget. (Cascade `yourself` never reaches here:
            // terminal moves the receiver, non-terminal parks a
            // placeholder and clones nothing.)
            let charge = match &receiver.kind {
                ObjKind::Value(v) => subtree_weight(v),
                ObjKind::ClassRef(..) => 1,
            };
            self.charge_elements(charge, pos)?;
            return Ok(receiver.clone());
        }
        if let ObjKind::ClassRef(name, _) = &receiver.kind {
            if selector == "new" {
                self.charge_elements(1, pos)?;
                let (value, index) = match name.as_str() {
                    "Dictionary" | "IdentityDictionary" => (
                        Value::Dict(Vec::new()),
                        Some(CollectionIndex::Dict(AvlIndex::default())),
                    ),
                    "OrderedCollection" | "Array" => (Value::Array(Vec::new()), None),
                    "Set" => (
                        Value::Set(Vec::new()),
                        Some(CollectionIndex::Set(AvlIndex::default())),
                    ),
                    _ => (
                        Value::Record(StoreRecord::new(name.clone())),
                        Some(CollectionIndex::Record(BTreeMap::new())),
                    ),
                };
                self.check_depth(1, pos)?;
                return Ok(Obj::wrapped_with_index(value, 1, index));
            }
        }
        Err(StoreStringError::at(
            format!("Disallowed unary message '{selector}'"),
            pos,
        ))
    }

    fn make_binary(
        &mut self,
        left: Value,
        left_depth: usize,
        op: BinOp,
        rhs: Obj,
        pos: usize,
    ) -> Result<Obj> {
        let rhs_depth = rhs.depth;
        let right = rhs.into_value()?;
        // Each binary send allocates a new Point/Association node. Without
        // charging, a balanced tree `(1 @ 1) @ (1 @ 1) ...` of depth d
        // allocates 2^d nodes while charging nothing (`max_depth` bounds
        // only the longest path, not the node count).
        self.charge_elements(1, pos)?;
        let depth = 1 + left_depth.max(rhs_depth);
        self.check_depth(depth, pos)?;
        let value = match op {
            BinOp::Arrow => Value::association(left, right),
            BinOp::At => Value::point(left, right),
        };
        Ok(Obj::wrapped(value, depth))
    }

    /// Binary send whose left operand must be cloned because the
    /// receiver is retained afterwards (a cascade segment). The clone
    /// is charged at the subtree's full weight first, so a cascade of
    /// `@` segments on a multi-megabyte receiver exhausts the element
    /// budget instead of copying the subtree per segment for free.
    fn send_binary(&mut self, receiver: &Obj, op: BinOp, rhs: Obj, pos: usize) -> Result<Obj> {
        let left_depth = receiver.depth;
        let left = match &receiver.kind {
            ObjKind::Value(v) => {
                self.charge_elements(subtree_weight(v), pos)?;
                v.clone()
            }
            ObjKind::ClassRef(..) => receiver.as_value()?,
        };
        self.make_binary(left, left_depth, op, rhs, pos)
    }

    /// Binary send taking ownership of the left-hand side. When
    /// `preserve` is set (a cascade `;` follows), the left-hand side is
    /// cloned at full weight and also returned as the retained
    /// receiver; otherwise it is moved into the new node with no
    /// subtree clone at all.
    fn send_binary_moved(
        &mut self,
        lhs: Obj,
        op: BinOp,
        rhs: Obj,
        pos: usize,
        preserve: bool,
    ) -> Result<(Obj, Option<Obj>)> {
        let left_depth = lhs.depth;
        let (left, kept) = if preserve {
            let left = match &lhs.kind {
                ObjKind::Value(v) => {
                    self.charge_elements(subtree_weight(v), pos)?;
                    v.clone()
                }
                ObjKind::ClassRef(..) => lhs.as_value()?,
            };
            (left, Some(lhs))
        } else {
            (lhs.into_value()?, None)
        };
        Ok((self.make_binary(left, left_depth, op, rhs, pos)?, kept))
    }

    /// `need_result` is false when a cascade `;` segment follows, so
    /// the caller discards this return value and keeps the receiver:
    /// arguments are moved into the receiver and a dummy `nil` result
    /// is returned. When `need_result` is true the caller drops the
    /// receiver instead, so (after the same validation/charging) the
    /// argument is returned by move without touching the receiver.
    #[allow(clippy::too_many_arguments)]
    fn send_keyword(
        &mut self,
        receiver: &mut Obj,
        selector: &str,
        args: Vec<Obj>,
        pos: usize,
        need_result: bool,
    ) -> Result<Obj> {
        // Class receivers: with: constructors, or tagged-record constructors.
        if matches!(receiver.kind, ObjKind::ClassRef(..)) {
            // Move the class name out when `need_result` (no `;`
            // follows, so the caller drops this receiver unused) —
            // cloning it per record header was a measurable malloc
            // in chunk-stream parsing. When a cascade segment
            // follows, the receiver is retained for it, so clone.
            let name = if need_result {
                let ObjKind::ClassRef(name, _) =
                    core::mem::replace(&mut receiver.kind, ObjKind::Value(Value::Nil))
                else {
                    unreachable!("matches! above guarantees ClassRef")
                };
                name
            } else {
                match &receiver.kind {
                    ObjKind::ClassRef(class_name, _) => class_name.clone(),
                    _ => unreachable!("matches! above guarantees ClassRef"),
                }
            };
            match name.as_str() {
                "OrderedCollection" | "Array" => {
                    if is_with_selector(selector) {
                        let (values, _, max_depth) = convert_args(args)?;
                        self.charge_elements(values.len(), pos)?;
                        let depth = max_depth + 1;
                        self.check_depth(depth, pos)?;
                        return Ok(Obj::wrapped(Value::Array(values), depth));
                    }
                    return Err(StoreStringError::at(
                        format!("Disallowed class message '{selector}' on {name}"),
                        pos,
                    ));
                }
                "Set" => {
                    if is_with_selector(selector) {
                        let (values, _, max_depth) = convert_args(args)?;
                        self.charge_elements(values.len(), pos)?;
                        let depth = max_depth + 1;
                        self.check_depth(depth, pos)?;
                        let items = dedup_owned(values);
                        return Ok(Obj::wrapped(Value::Set(items), depth));
                    }
                    return Err(StoreStringError::at(
                        format!("Disallowed class message '{selector}' on {name}"),
                        pos,
                    ));
                }
                "Dictionary" | "IdentityDictionary" => {
                    return Err(StoreStringError::at(
                        format!("Disallowed class message '{selector}' on {name}"),
                        pos,
                    ));
                }
                _ => {
                    let (values, _, max_depth) = convert_args(args)?;
                    self.charge_elements(values.len(), pos)?;
                    let depth = max_depth + 1;
                    self.check_depth(depth, pos)?;
                    let mut record = StoreRecord::new(name);
                    // Index fields as they are inserted so a record with
                    // many fields in one constructor is O(N log N), not
                    // a linear `set_field` scan per field.
                    let mut field_index: BTreeMap<String, usize> = BTreeMap::new();
                    for (field, value) in selector_keys(selector).into_iter().zip(values) {
                        if let Some(&idx) = field_index.get(field) {
                            record.fields[idx].1 = value;
                        } else {
                            field_index.insert(field.to_owned(), record.fields.len());
                            record.fields.push((field.to_owned(), value));
                        }
                    }
                    return Ok(Obj::wrapped_with_index(
                        Value::Record(record),
                        depth,
                        Some(CollectionIndex::Record(field_index)),
                    ));
                }
            }
        }

        let base_depth = receiver.depth;
        let (args, arg_depths, _) = convert_args(args)?;
        if need_result {
            // The caller drops `receiver` immediately when no `;`
            // follows (a cascade returns only the send result), so
            // inserting a clone into it would be pure waste — e.g. 250
            // nested `add:` wraps over an 8 MiB buffer cloned it 250
            // times. Validate selector/arity/types, charge, and
            // depth-check exactly as the insertion path does, then
            // return the argument by move.
            let returned: Obj = match &receiver.kind {
                ObjKind::Value(Value::Dict(_)) if selector == "at:put:" && args.len() == 2 => {
                    self.charge_elements(1, pos)?;
                    let new_depth = base_depth.max(1 + arg_depths[0].max(arg_depths[1]));
                    self.check_depth(new_depth, pos)?;
                    let mut iter = args.into_iter();
                    let _key = iter.next().expect("at:put: arity");
                    let inserted = iter.next().expect("at:put: arity");
                    Obj::wrapped(inserted, arg_depths[1])
                }
                ObjKind::Value(Value::Array(_)) if selector == "add:" && args.len() == 1 => {
                    self.charge_elements(1, pos)?;
                    let new_depth = base_depth.max(1 + arg_depths[0]);
                    self.check_depth(new_depth, pos)?;
                    let v = args.into_iter().next().expect("add: arity");
                    Obj::wrapped(v, arg_depths[0])
                }
                ObjKind::Value(Value::Array(_)) if selector == "addAll:" && args.len() == 1 => {
                    let count = match &args[0] {
                        Value::Array(more) => more.len(),
                        _ => {
                            return Err(StoreStringError::at(
                                format!("Disallowed keyword message '{selector}'"),
                                pos,
                            ));
                        }
                    };
                    self.charge_elements(count, pos)?;
                    let new_depth = base_depth.max(arg_depths[0]);
                    self.check_depth(new_depth, pos)?;
                    let v = args.into_iter().next().expect("addAll: arity");
                    Obj::wrapped(v, arg_depths[0])
                }
                ObjKind::Value(Value::Set(_)) if selector == "add:" && args.len() == 1 => {
                    self.charge_elements(1, pos)?;
                    let new_depth = base_depth.max(1 + arg_depths[0]);
                    self.check_depth(new_depth, pos)?;
                    let v = args.into_iter().next().expect("add: arity");
                    Obj::wrapped(v, arg_depths[0])
                }
                ObjKind::Value(Value::Set(_)) if selector == "addAll:" && args.len() == 1 => {
                    let count = match &args[0] {
                        Value::Array(more) | Value::Set(more) => more.len(),
                        _ => {
                            return Err(StoreStringError::at(
                                format!("Disallowed keyword message '{selector}'"),
                                pos,
                            ));
                        }
                    };
                    self.charge_elements(count, pos)?;
                    let new_depth = base_depth.max(arg_depths[0]);
                    self.check_depth(new_depth, pos)?;
                    let v = args.into_iter().next().expect("addAll: arity");
                    Obj::wrapped(v, arg_depths[0])
                }
                ObjKind::Value(Value::Record(_)) => {
                    let keys = selector_keys(selector);
                    if keys.len() == 1 && args.len() == 1 {
                        self.charge_elements(1, pos)?;
                        let new_depth = base_depth.max(1 + arg_depths[0]);
                        self.check_depth(new_depth, pos)?;
                        let v = args.into_iter().next().expect("setter arity");
                        Obj::wrapped(v, arg_depths[0])
                    } else {
                        return Err(StoreStringError::at(
                            format!("Disallowed keyword message '{selector}'"),
                            pos,
                        ));
                    }
                }
                _ => {
                    return Err(StoreStringError::at(
                        format!("Disallowed keyword message '{selector}'"),
                        pos,
                    ));
                }
            };
            return Ok(returned);
        }
        // Take the collection index out while mutating the receiver's
        // value below (the match borrows `receiver.kind`), then put it
        // back. Early error returns drop it, which is fine: a failed
        // parse discards the receiver.
        receiver.ensure_collection_index();
        let mut index = receiver.index.take();
        // Assigned on every non-error match arm below.
        let new_depth: usize;
        let result_depth: usize;

        let value = match &mut receiver.kind {
            ObjKind::Value(val) => match val {
                Value::Dict(entries) if selector == "at:put:" && args.len() == 2 => {
                    self.charge_elements(1, pos)?;
                    new_depth = base_depth.max(1 + arg_depths[0].max(arg_depths[1]));
                    self.check_depth(new_depth, pos)?;
                    result_depth = arg_depths[1];
                    let mut iter = args.into_iter();
                    let key = iter.next().expect("at:put: arity");
                    let inserted = iter.next().expect("at:put: arity");
                    // AVL lookup by CanonRef order, verified by
                    // `PartialEq` (falling back to a linear scan only
                    // if there is somehow no index). `need_result` is
                    // guaranteed false here (see the short-circuit
                    // above), so the result is a dummy: move `inserted`.
                    let existing = match &index {
                        Some(CollectionIndex::Dict(tree)) => tree
                            .find(&|i: usize| CanonRef(&key).cmp(&CanonRef(&entries[i].0)))
                            .filter(|&i| entries[i].0 == key),
                        _ => entries.iter().position(|(k, _)| *k == key),
                    };
                    match existing {
                        Some(idx) => entries[idx].1 = inserted,
                        None => {
                            if let Some(CollectionIndex::Dict(tree)) = &mut index {
                                tree.insert(entries.len(), &|i: usize| {
                                    CanonRef(&key).cmp(&CanonRef(&entries[i].0))
                                });
                            }
                            entries.push((key, inserted));
                        }
                    }
                    Value::Nil
                }
                Value::Array(items) if selector == "add:" && args.len() == 1 => {
                    self.charge_elements(1, pos)?;
                    new_depth = base_depth.max(1 + arg_depths[0]);
                    self.check_depth(new_depth, pos)?;
                    result_depth = arg_depths[0];
                    let v = args.into_iter().next().expect("add: arity");
                    items.push(v);
                    Value::Nil
                }
                Value::Array(items) if selector == "addAll:" && args.len() == 1 => {
                    let mut arg = args.into_iter().next().expect("addAll: arity");
                    let count = match &arg {
                        Value::Array(more) => more.len(),
                        _ => {
                            return Err(StoreStringError::at(
                                format!("Disallowed keyword message '{selector}'"),
                                pos,
                            ));
                        }
                    };
                    self.charge_elements(count, pos)?;
                    new_depth = base_depth.max(arg_depths[0]);
                    self.check_depth(new_depth, pos)?;
                    result_depth = arg_depths[0];
                    // Discarded result: move the elements out of the
                    // argument instead of cloning each one.
                    match &mut arg {
                        Value::Array(more) => {
                            let owned = core::mem::take(more);
                            for el in owned {
                                items.push(el);
                            }
                            Value::Nil
                        }
                        _ => unreachable!("counted above"),
                    }
                }
                Value::Set(items) if selector == "add:" && args.len() == 1 => {
                    self.charge_elements(1, pos)?;
                    new_depth = base_depth.max(1 + arg_depths[0]);
                    self.check_depth(new_depth, pos)?;
                    result_depth = arg_depths[0];
                    let v = args.into_iter().next().expect("add: arity");
                    let present = match &index {
                        Some(CollectionIndex::Set(tree)) => tree
                            .find(&|i: usize| CanonRef(&v).cmp(&CanonRef(&items[i])))
                            .is_some_and(|i| items[i] == v),
                        _ => items.contains(&v),
                    };
                    if !present {
                        if let Some(CollectionIndex::Set(tree)) = &mut index {
                            tree.insert(items.len(), &|i: usize| {
                                CanonRef(&v).cmp(&CanonRef(&items[i]))
                            });
                        }
                        items.push(v);
                    }
                    Value::Nil
                }
                Value::Set(items) if selector == "addAll:" && args.len() == 1 => {
                    let mut arg = args.into_iter().next().expect("addAll: arity");
                    let count = match &arg {
                        Value::Array(more) | Value::Set(more) => more.len(),
                        _ => {
                            return Err(StoreStringError::at(
                                format!("Disallowed keyword message '{selector}'"),
                                pos,
                            ));
                        }
                    };
                    self.charge_elements(count, pos)?;
                    new_depth = base_depth.max(arg_depths[0]);
                    self.check_depth(new_depth, pos)?;
                    result_depth = arg_depths[0];
                    // Discarded result: move elements out of the
                    // argument instead of cloning each one.
                    match &mut arg {
                        Value::Array(more) | Value::Set(more) => {
                            let owned = core::mem::take(more);
                            for el in owned {
                                let present = match &index {
                                    Some(CollectionIndex::Set(tree)) => tree
                                        .find(&|i: usize| CanonRef(&el).cmp(&CanonRef(&items[i])))
                                        .is_some_and(|i| items[i] == el),
                                    _ => items.contains(&el),
                                };
                                if !present {
                                    if let Some(CollectionIndex::Set(tree)) = &mut index {
                                        tree.insert(items.len(), &|i: usize| {
                                            CanonRef(&el).cmp(&CanonRef(&items[i]))
                                        });
                                    }
                                    items.push(el);
                                }
                            }
                            Value::Nil
                        }
                        _ => unreachable!("counted above"),
                    }
                }
                Value::Record(record) => {
                    let keys = selector_keys(selector);
                    if keys.len() == 1 && args.len() == 1 {
                        self.charge_elements(1, pos)?;
                        new_depth = base_depth.max(1 + arg_depths[0]);
                        self.check_depth(new_depth, pos)?;
                        result_depth = arg_depths[0];
                        let inserted = args.into_iter().next().expect("setter arity");
                        let field_name = keys[0].to_owned();
                        let existing = match &index {
                            Some(CollectionIndex::Record(map)) => map.get(&field_name).copied(),
                            _ => record.fields.iter().position(|(n, _)| *n == field_name),
                        };
                        match existing {
                            Some(idx) => record.fields[idx].1 = inserted,
                            None => {
                                if let Some(CollectionIndex::Record(map)) = &mut index {
                                    map.insert(field_name.clone(), record.fields.len());
                                }
                                record.fields.push((field_name, inserted));
                            }
                        }
                        Value::Nil
                    } else {
                        return Err(StoreStringError::at(
                            format!("Disallowed keyword message '{selector}'"),
                            pos,
                        ));
                    }
                }
                _ => {
                    return Err(StoreStringError::at(
                        format!("Disallowed keyword message '{selector}'"),
                        pos,
                    ));
                }
            },
            ObjKind::ClassRef(..) => unreachable!("class receivers handled above"),
        };

        receiver.index = index;
        receiver.depth = new_depth;
        Ok(Obj::wrapped(value, result_depth))
    }
}

/// Converts argument `Obj`s to values, returning them plus the
/// first two argument depths (padded with 0) and the max depth.
/// Callers only ever consume depths `[0]`/`[1]` (in arity-checked
/// match arms below) or the max (class constructors), so a fixed
/// array avoids a second `Vec` allocation per keyword send.
fn convert_args(args: Vec<Obj>) -> Result<(Vec<Value>, [usize; 2], usize)> {
    let mut values = Vec::with_capacity(args.len());
    let mut first_two = [0usize; 2];
    let mut max_depth = 0usize;
    for (i, arg) in args.into_iter().enumerate() {
        if i < 2 {
            first_two[i] = arg.depth;
        }
        max_depth = max_depth.max(arg.depth);
        values.push(arg.into_value()?);
    }
    Ok((values, first_two, max_depth))
}

fn dedup_owned(values: Vec<Value>) -> Vec<Value> {
    let mut tree = AvlIndex::default();
    let mut out: Vec<Value> = Vec::with_capacity(values.len());
    for value in values {
        // Order-based dedup: `PartialEq` verification decides (so
        // `NaN`-bearing values, never equal, are always kept).
        let present = tree
            .find(&|i: usize| CanonRef(&value).cmp(&CanonRef(&out[i])))
            .is_some_and(|i| out[i] == value);
        if !present {
            tree.insert(out.len(), &|i: usize| {
                CanonRef(&value).cmp(&CanonRef(&out[i]))
            });
            out.push(value);
        }
    }
    out
}
