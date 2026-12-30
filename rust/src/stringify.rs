use alloc::{collections::BTreeSet, format, string::String, vec::Vec};

use crate::error::{Result, StoreStringError};
use crate::lexer::{is_valid_ident, is_valid_ident_symbol};
use crate::value::{has_nan, CanonRef, StoreRecord, Value};

/// Serializes a value into canonical StoreString syntax (SPEC section 6).
///
/// Two linear iterative passes over the tree: (1) index every
/// non-empty `Array` and compute its literal purity bottom-up (each
/// node visited once), then (2) emit tokens directly into one shared
/// output `String` via an explicit frame stack. No per-node
/// intermediate strings, no `join`, no call-stack recursion — total
/// work and allocation are proportional to the output size, at any
/// nesting depth.
pub fn stringify(value: &Value) -> Result<String> {
    stringify_value(value)
}

/// Computes literal purity for every non-empty `Array` in the tree
/// in a single postorder walk. Returns a `slice_ptr -> pure` index
/// sorted by ptr, for binary-search lookups during emission. (A
/// `BTreeMap` here allocated tree nodes as arrays were inserted;
/// the sorted vec needs one allocation total, and lookups are
/// cache-friendly.)
///
/// Each open container carries a purity accumulator on `accums`
/// (parallel to the stack's exit entries): it starts `true` and is
/// AND-ed with each container child's contribution as that child
/// exits — a child array contributes its own purity, any other
/// container contributes `false`. Scalar leaves (and empty arrays)
/// always contribute `true` by definition, so they are never
/// visited; empty `Set`/`Dict`/`Record` children are impure but
/// likewise unvisited, so an `Array`'s accumulator folds them in
/// directly at first visit (see below). Only
/// containers are pushed onto the stack, which keeps stack work
/// proportional to container count rather than total node count
/// (e.g. a 10k-element literal array of ints pushes two frames,
/// not 10k). A scalar root short-circuits to an empty index.
fn compute_array_purity(root: &Value) -> Vec<(usize, bool)> {
    if !root.is_container() {
        return Vec::new();
    }

    fn push_children<'a>(node: &'a Value, stack: &mut Vec<(&'a Value, bool)>) {
        match node {
            Value::Array(items) | Value::Set(items) => {
                for item in items {
                    if item.is_container() {
                        stack.push((item, false));
                    }
                }
            }
            Value::Dict(entries) => {
                for (k, v) in entries {
                    if k.is_container() {
                        stack.push((k, false));
                    }
                    if v.is_container() {
                        stack.push((v, false));
                    }
                }
            }
            Value::Association(k, v) | Value::Point(k, v) => {
                if (**k).is_container() {
                    stack.push((k, false));
                }
                if (**v).is_container() {
                    stack.push((v, false));
                }
            }
            Value::Record(record) => {
                for (_, v) in &record.fields {
                    if v.is_container() {
                        stack.push((v, false));
                    }
                }
            }
            _ => {}
        }
    }

    let mut arrays: Vec<(usize, bool)> = Vec::new();
    let mut stack: Vec<(&Value, bool)> = Vec::new();
    // One accumulator per open container, in stack order: pushed
    // when a container's exit entry is pushed, popped (and folded
    // into the parent's accumulator) when that entry is reached.
    // Unvisited sibling entries above an exit entry have no
    // accumulator yet, so after popping the child's accumulator
    // the new top is always its parent's.
    let mut accums: Vec<bool> = Vec::new();
    stack.push((root, false));
    while let Some((node, visited)) = stack.pop() {
        if !visited {
            stack.push((node, true));
            accums.push(true);
            if let Value::Array(items) = node {
                // Empty `Set`/`Dict`/`Record` children are impure
                // as literal-array elements but are not pushed by
                // `push_children` (`is_container` is false when they
                // have no descendants to drain), so they would never
                // fold `false` in at exit. Fold every impure child
                // variant in here; non-empty ones fold again at
                // exit, which is harmless (AND is idempotent).
                if items.iter().any(|item| {
                    matches!(
                        item,
                        Value::Set(_)
                            | Value::Dict(_)
                            | Value::Record(_)
                            | Value::Association(..)
                            | Value::Point(..)
                    )
                }) {
                    *accums.last_mut().expect("accumulator just pushed") = false;
                }
            }
            push_children(node, &mut stack);
        } else {
            let pure = accums.pop().expect("accumulator per open container");
            let contrib = match node {
                Value::Array(items) if !items.is_empty() => {
                    arrays.push((items.as_ptr() as usize, pure));
                    pure
                }
                _ => false,
            };
            if let Some(parent) = accums.last_mut() {
                *parent &= contrib;
            }
        }
    }
    arrays.sort_unstable_by_key(|e| e.0);
    arrays
}

/// Appends a signed decimal integer directly, bypassing the `fmt`
/// machinery (`write!` + `Formatter` padding dominated stringify
/// time for int-heavy values). `unsigned_abs` handles `i64::MIN`.
fn push_int(out: &mut String, n: i64) {
    if n < 0 {
        out.push('-');
    }
    push_decimal(out, n.unsigned_abs());
}

/// Appends an unsigned decimal integer: digits are generated
/// backwards into a fixed 20-byte scratch buffer (`u64::MAX` needs
/// at most 20 digits), then copied out in one slice append.
fn push_decimal(out: &mut String, mut value: u64) {
    let mut buf = [b'0'; 20];
    let mut i = buf.len();
    // Two digits per division: the u64 divide is the expensive
    // part, and the per-pair split is u32 division by a constant
    // (a multiply-shift sequence, no divide instruction).
    while value >= 100 {
        let pair = (value % 100) as u32;
        value /= 100;
        i -= 1;
        buf[i] = b'0' + (pair % 10) as u8;
        i -= 1;
        buf[i] = b'0' + (pair / 10) as u8;
    }
    let tail = value as u32;
    if tail >= 10 {
        i -= 1;
        buf[i] = b'0' + (tail % 10) as u8;
        i -= 1;
        buf[i] = b'0' + (tail / 10) as u8;
    } else {
        i -= 1;
        buf[i] = b'0' + tail as u8;
    }
    // Per-char push: digits are ASCII, so each push takes the
    // one-byte fast path in `String::push` — cheaper than a
    // validated slice copy + `memmove` call for ≤20 digits.
    for &b in &buf[i..] {
        out.push(b as char);
    }
}

fn push_quoted(out: &mut String, s: &str) {
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
}

enum SFrame<'a> {
    Array {
        items: &'a [Value],
        idx: usize,
        pure: bool,
    },
    Set {
        items: &'a [Value],
        idx: usize,
        child_start: usize,
        seen: BTreeSet<CanonRef<'a>>,
    },
    Dict {
        entries: &'a [(Value, Value)],
        idx: usize,
        value_stage: bool,
        child_start: usize,
        seen: BTreeSet<CanonRef<'a>>,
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

enum Absorb<'a> {
    /// Next child to emit, plus whether it sits inside a pure array.
    Next(&'a Value, bool),
    Finished,
}

/// A child subtree just finished emitting into `out` (its text is
/// `out[..]` up to the current end). Emits the next separator/token
/// and returns the next child, or finishes the frame.
fn absorb<'a>(frame: &mut SFrame<'a>, out: &mut String) -> Result<Absorb<'a>> {
    match frame {
        SFrame::Array { items, idx, pure } => {
            let items_ref = *items;
            let pure_flag = *pure;
            *idx += 1;
            if *idx < items_ref.len() {
                if pure_flag {
                    out.push(' ');
                } else {
                    out.push_str("; add: ");
                }
                Ok(Absorb::Next(&items_ref[*idx], pure_flag))
            } else {
                if pure_flag {
                    out.push(')');
                } else {
                    out.push_str("; yourself)");
                }
                Ok(Absorb::Finished)
            }
        }
        SFrame::Set {
            items,
            idx,
            child_start,
            seen,
        } => {
            let items_ref = *items;
            let child = &items_ref[*idx];
            // Duplicate detection under `PartialEq` semantics via one
            // borrowed `CanonRef` set. The child's encoded text is the
            // slice of `out` since `child_start`. `has_nan` children
            // are unreachable here (encoding rejects non-finite
            // floats); the fallback scan keeps semantics exact.
            let duplicate = if has_nan(child) {
                items_ref[..*idx].contains(child)
            } else {
                !seen.insert(CanonRef(child))
            };
            if duplicate {
                return Err(StoreStringError::new(
                    format!("Duplicate element in Set value: {}", &out[*child_start..]),
                    None,
                ));
            }
            *idx += 1;
            if *idx < items_ref.len() {
                out.push_str("; add: ");
                *child_start = out.len();
                Ok(Absorb::Next(&items_ref[*idx], false))
            } else {
                out.push_str("; yourself)");
                Ok(Absorb::Finished)
            }
        }
        SFrame::Dict {
            entries,
            idx,
            value_stage,
            child_start,
            seen,
        } => {
            let entries_ref = *entries;
            if !*value_stage {
                let key = &entries_ref[*idx].0;
                let duplicate = if has_nan(key) {
                    entries_ref[..*idx].iter().any(|(prior, _)| prior == key)
                } else {
                    !seen.insert(CanonRef(key))
                };
                if duplicate {
                    return Err(StoreStringError::new(
                        format!(
                            "Duplicate key in Dictionary value: {}",
                            &out[*child_start..]
                        ),
                        None,
                    ));
                }
                out.push_str(" put: ");
                *child_start = out.len();
                *value_stage = true;
                Ok(Absorb::Next(&entries_ref[*idx].1, false))
            } else {
                *idx += 1;
                *value_stage = false;
                if *idx < entries_ref.len() {
                    out.push_str("; at: ");
                    *child_start = out.len();
                    Ok(Absorb::Next(&entries_ref[*idx].0, false))
                } else {
                    out.push_str("; yourself)");
                    Ok(Absorb::Finished)
                }
            }
        }
        SFrame::Association { value, value_stage } => {
            if !*value_stage {
                out.push_str(" -> ");
                *value_stage = true;
                Ok(Absorb::Next(value, false))
            } else {
                out.push(')');
                Ok(Absorb::Finished)
            }
        }
        SFrame::Point { y, value_stage } => {
            if !*value_stage {
                out.push_str(" @ ");
                *value_stage = true;
                Ok(Absorb::Next(y, false))
            } else {
                out.push(')');
                Ok(Absorb::Finished)
            }
        }
        SFrame::Record { record, idx } => {
            let record_ref = *record;
            *idx += 1;
            if *idx < record_ref.fields.len() {
                out.push(' ');
                out.push_str(&record_ref.fields[*idx].0);
                out.push_str(": ");
                Ok(Absorb::Next(&record_ref.fields[*idx].1, false))
            } else {
                out.push(')');
                Ok(Absorb::Finished)
            }
        }
    }
}

pub(crate) fn stringify_value(v: &Value) -> Result<String> {
    use alloc::fmt::Write as _;

    let arrays = compute_array_purity(v);
    let mut out = String::new();
    let mut stack: Vec<SFrame<'_>> = Vec::new();
    let mut node: &Value = v;
    let mut nested_pure = false;
    let mut completed = false;
    loop {
        if completed {
            completed = false;
            let Some(frame) = stack.last_mut() else {
                return Ok(out);
            };
            match absorb(frame, &mut out)? {
                Absorb::Next(next, next_nested_pure) => {
                    node = next;
                    nested_pure = next_nested_pure;
                }
                Absorb::Finished => {
                    stack.pop();
                    completed = true;
                }
            }
            continue;
        }
        match node {
            Value::Nil => {
                out.push_str("nil");
                completed = true;
            }
            Value::Bool(b) => {
                out.push_str(if *b { "true" } else { "false" });
                completed = true;
            }
            Value::Int(n) => {
                push_int(&mut out, *n);
                completed = true;
            }
            Value::Float(f) => {
                if !f.is_finite() {
                    return Err(StoreStringError::new(
                        "Non-finite numbers are not supported",
                        None,
                    ));
                }
                // Debug formatting always emits a decimal point or
                // exponent for f64 (e.g. "200.0", "1e21"), so the
                // result re-parses as a float rather than an integer.
                write!(out, "{f:?}").expect("writing to a String cannot fail");
                completed = true;
            }
            Value::String(s) => {
                push_quoted(&mut out, s);
                completed = true;
            }
            Value::Char(c) => {
                out.push('$');
                out.push(*c);
                completed = true;
            }
            Value::Symbol(name) => {
                out.push('#');
                if is_valid_ident_symbol(name) {
                    out.push_str(name);
                } else {
                    push_quoted(&mut out, name);
                }
                completed = true;
            }
            Value::Bytes(data) => {
                out.push_str("#[");
                for (i, byte) in data.iter().enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    push_decimal(&mut out, u64::from(*byte));
                }
                out.push(']');
                completed = true;
            }
            Value::Array(items) => {
                if items.is_empty() {
                    // Inside a pure literal array the leading `#` is
                    // omitted, empty or not: `#(())`, not `#(#())`.
                    out.push_str(if nested_pure { "()" } else { "#()" });
                    completed = true;
                } else {
                    let pure = arrays[arrays
                        .binary_search_by_key(&(items.as_ptr() as usize), |e| e.0)
                        .expect("array was collected by compute_array_purity")]
                    .1;
                    if pure {
                        if nested_pure {
                            out.push('(');
                        } else {
                            out.push_str("#(");
                        }
                    } else {
                        out.push_str("(OrderedCollection new add: ");
                    }
                    stack.push(SFrame::Array {
                        items,
                        idx: 0,
                        pure,
                    });
                    node = &items[0];
                    nested_pure = pure;
                }
            }
            Value::Set(items) => {
                if items.is_empty() {
                    out.push_str("(Set new)");
                    completed = true;
                } else {
                    out.push_str("(Set new add: ");
                    stack.push(SFrame::Set {
                        items,
                        idx: 0,
                        child_start: out.len(),
                        seen: BTreeSet::new(),
                    });
                    node = &items[0];
                    nested_pure = false;
                }
            }
            Value::Dict(entries) => {
                if entries.is_empty() {
                    out.push_str("(Dictionary new)");
                    completed = true;
                } else {
                    out.push_str("(Dictionary new at: ");
                    stack.push(SFrame::Dict {
                        entries,
                        idx: 0,
                        value_stage: false,
                        child_start: out.len(),
                        seen: BTreeSet::new(),
                    });
                    node = &entries[0].0;
                    nested_pure = false;
                }
            }
            Value::Association(key, value) => {
                out.push('(');
                stack.push(SFrame::Association {
                    value,
                    value_stage: false,
                });
                node = key;
                nested_pure = false;
            }
            Value::Point(x, y) => {
                out.push('(');
                stack.push(SFrame::Point {
                    y,
                    value_stage: false,
                });
                node = x;
                nested_pure = false;
            }
            Value::Record(record) => {
                validate_record(record)?;
                out.push('(');
                out.push_str(&record.class_name);
                if record.fields.is_empty() {
                    out.push_str(" new)");
                    completed = true;
                } else {
                    out.push(' ');
                    out.push_str(&record.fields[0].0);
                    out.push_str(": ");
                    stack.push(SFrame::Record { record, idx: 0 });
                    node = &record.fields[0].1;
                    nested_pure = false;
                }
            }
        }
    }
}

/// Records built by hand (the fields are public) must still serialize to
/// syntax that reparses as the same record: the class name must be a
/// valid uppercase identifier and not a built-in collection class (those
/// reparse as `Dict`/`Array`/`Set` values, or reject keyword messages),
/// and field names must be valid identifiers with no duplicates.
fn validate_record(record: &StoreRecord) -> Result<()> {
    const RESERVED: &[&str] = &[
        "Dictionary",
        "IdentityDictionary",
        "OrderedCollection",
        "Array",
        "Set",
    ];

    let name = &record.class_name;
    let mut bytes = name.bytes();
    let valid_name = match bytes.next() {
        Some(first) if first.is_ascii_uppercase() => {
            bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        }
        _ => false,
    };
    if !valid_name {
        return Err(StoreStringError::new(
            format!("Invalid record class name '{name}'"),
            None,
        ));
    }
    if RESERVED.contains(&name.as_str()) {
        return Err(StoreStringError::new(
            format!("Record class name '{name}' is a reserved built-in collection class"),
            None,
        ));
    }

    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for (field, _) in &record.fields {
        if field == "_" || !is_valid_ident(field) {
            return Err(StoreStringError::new(
                format!("Invalid record field name '{field}'"),
                None,
            ));
        }
        if !seen.insert(field.as_str()) {
            return Err(StoreStringError::new(
                format!("Duplicate record field '{field}'"),
                None,
            ));
        }
    }
    Ok(())
}
