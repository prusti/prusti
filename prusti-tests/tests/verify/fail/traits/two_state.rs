use prusti_contracts::*;

// A value after a call through a trait that the call cannot know is unknown,
// rather than the value before the call.
pub struct S<'a> {
    pub r: &'a mut i32,
}

trait T {
    // `x` is borrowed by the result, so it has no value after the call.
    #[ensures(*x == old(*x) + 1)]
    fn inc<'a>(&self, x: &'a mut i32) -> &'a mut i32;

    // The value behind a mutable reference inside an argument is the one
    // after the call, not the one before it.
    #[ensures(*s.r == 5)]
    fn set(&self, s: S<'_>);
}

fn blocked<X: T>(t: &X, x: &mut i32) {
    *x = 0;
    t.inc(x);
    prusti_assert!(false); //~ ERROR: the asserted expression might not hold
}

fn nested<X: T>(t: &X, r: &mut i32) {
    *r = 1;
    t.set(S { r: &mut *r });
    prusti_assert!(false); //~ ERROR: the asserted expression might not hold
}

// A trait's pledge is assumed for every impl, so each impl must satisfy it.
trait Pick {
    #[after_expiry(*x == before_expiry(*result))] //~ ERROR: pledge in the postcondition might not hold
    fn pick<'a>(&self, x: &'a mut i32, y: &'a mut i32) -> &'a mut i32;
}

struct Wrong;

impl Pick for Wrong {
    fn pick<'a>(&self, _x: &'a mut i32, y: &'a mut i32) -> &'a mut i32 {
        y
    }
}

// The pledge on the referent of a struct result gives back the value just
// before the borrow expires, not an arbitrary one.
pub struct R<'a> {
    r: &'a mut i32,
    k: i32,
}

pub trait Mk {
    #[ensures(*result.r == old(*x))]
    #[after_expiry(*x == before_expiry(*result.r))]
    fn mk<'a>(&self, x: &'a mut i32) -> R<'a>;
}

pub struct M;

impl Mk for M {
    fn mk<'a>(&self, x: &'a mut i32) -> R<'a> {
        R { r: x, k: 7 }
    }
}

pub fn struct_pledge() {
    let mut a = 4;
    {
        let s = M.mk(&mut a);
        *s.r = 5;
    }
    prusti_assert!(a == 4); //~ ERROR: the asserted expression might not hold
}

// The rebuilt struct with a field of generic type gives the value after the
// call, not an arbitrary one.
pub struct G<'a, T> {
    pub r: &'a mut i32,
    pub t: T,
}

pub enum E<'b> {
    A(&'b mut i32),
    B,
}

trait SetG {
    #[ensures(*s.r == 5)]
    fn set_g<'a, 'b>(&self, s: G<'a, E<'b>>);
}

fn generic_field<X: SetG>(t: &X) {
    let mut a = 1;
    let mut b = 2;
    t.set_g(G { r: &mut a, t: E::A(&mut b) });
    prusti_assert!(a == 1); //~ ERROR: the asserted expression might not hold
}
