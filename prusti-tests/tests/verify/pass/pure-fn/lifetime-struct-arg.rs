use prusti_contracts::*;

// A struct with a lifetime parameter but no mutable reference can be passed to
// a pure function from any place, e.g. a local built in the impure code.
#[derive(Clone, Copy)]
pub struct W<'a> {
    pub r: &'a i32,
}

#[pure]
fn get_w(w: W<'_>) -> i32 {
    *w.r
}

#[pure]
#[ensures(result == *x)]
fn wrap_get(x: &i32) -> i32 {
    get_w(W { r: x })
}

fn client() {
    let x = 5;
    let w = W { r: &x };
    prusti_assert!(get_w(w) == 5);
    let y = wrap_get(&x);
    prusti_assert!(y == 5);
}

// A struct whose mutable references are not all fields of their own with one
// of its lifetimes, e.g. one with `'static` or one inside another type, has
// no deep snapshot, and using it must not need one.
pub struct H<'a> {
    pub r: &'static mut i32,
    pub s: &'a i32,
}

fn read_h(h: H) -> i32 {
    *h.s
}

pub struct Inner<'b> {
    m: &'b mut i32,
}

pub struct S<'a> {
    inner: Inner<'static>,
    x: &'a i32,
}

pub fn take_s(_s: S<'_>) -> i32 {
    1
}

pub struct K<'a> {
    pub r: &'static mut i32,
    pub s: &'a mut i32,
}

fn write_k(k: K) {
    *k.s = 1;
    prusti_assert!(*k.s == 1);
}

// A recursive struct holds a mutable reference inside another type.
pub struct L<'a> {
    pub v: &'a mut i32,
    pub next: Option<Box<L<'a>>>,
}

pub fn write_l(x: &mut i32) {
    let l = L { v: x, next: None };
    *l.v = 4;
    prusti_assert!(*l.v == 4);
}
