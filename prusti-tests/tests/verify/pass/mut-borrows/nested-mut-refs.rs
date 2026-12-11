// Nested mutable references: the indirect predicates of every nested
// lifetime projection (e.g. `x|'b` for `x: &'a mut &'b mut i32`) must be
// part of the function contract.
use prusti_contracts::*;

#[requires(**x >= 0)]
#[ensures(**x == 5)]
fn write_inner<'a, 'b>(x: &'a mut &'b mut i32) {
    **x = 5;
}

#[requires(**x > 0)]
fn chained<'a, 'b>(x: &'a mut &'b mut i32) {
    write_inner(x);
    write_inner(x);
    **x = 7;
    assert!(**x == 7);
}

fn triple<'a, 'b, 'c>(x: &'a mut &'b mut &'c mut i32) {
    ***x = 9;
}

struct Holder<'b> {
    r: &'b mut i32,
}

fn through_struct<'a, 'b>(h: &'a mut Holder<'b>) {
    *h.r = 3;
}

// A shared borrow of a mutable reference whose referent is reborrowed: the
// shared reference holds only the shallow snapshot of the mutable reference,
// which does not need the referent's predicate.
fn peek_ref(_x: &&mut i32) -> i32 {
    0
}

fn shared_borrow_while_reborrowed(r: &mut i32) {
    *r = 5;
    let q = &*r;
    let _ = peek_ref(&r);
    assert!(*q == 5);
}

fn peek_slice(_x: &&mut [i32]) -> i32 {
    0
}

#[requires(r.len() == 1)]
fn shared_borrow_slice_while_reborrowed(r: &mut [i32]) {
    let q = &*r;
    let _ = peek_slice(&r);
    assert!(q.len() == 1);
}

fn peek_vec(_v: &&mut Vec<i32>) -> usize {
    0
}

#[requires(v.len() == 1)]
fn shared_borrow_vec_while_reborrowed(v: &mut Vec<i32>) {
    let first = &v[0];
    let _ = peek_vec(&v);
    let _ = *first;
    assert!(v.len() == 1);
}

// The predicate of an inner referent is located through the snapshot of the
// outer one, so the outer one comes first, whatever the order of the lifetime
// parameters.
pub struct Rev<'b, 'a> {
    pub r: &'a mut &'b mut i32,
}

fn rev_local(x: &mut &mut i32) {
    **x = 3;
    let s = Rev { r: x };
    **s.r = 4;
    assert!(**s.r == 4);
}

#[requires(**s.r == 1)]
#[ensures(**s.r == 2)]
fn rev_arg(s: Rev) {
    **s.r = 2;
}

fn rev_arg_client(x: &mut &mut i32) {
    **x = 1;
    rev_arg(Rev { r: x });
    assert!(**x == 2);
}

pub enum RevEnum<'b, 'a> {
    Some(&'a mut &'b mut i32),
    None,
}

#[requires(match e { RevEnum::Some(r) => **r == 1, RevEnum::None => true })]
fn rev_enum_arg(e: RevEnum) {
    if let RevEnum::Some(r) = e {
        **r = 2;
    }
}

fn rev_enum_client(x: &mut &mut i32) {
    **x = 1;
    rev_enum_arg(RevEnum::Some(x));
}
