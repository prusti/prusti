use prusti_contracts::*;

// A postcondition or pledge of an impure function is given the arguments as
// their snapshots before the call, and a pledge the result as its snapshot
// when the function returns. Their values behind mutable references are then
// stale, so a whole value holding a mutable reference can only be read from
// an argument inside `old`. A dereference reads the current value.

pub struct S<'a> {
    pub r: &'a mut i32,
}

#[pure]
fn get_s(s: S) -> i32 {
    *s.r
}

#[requires(*s.r == 0)]
#[ensures(get_s(s) == 0)] //~ERROR: read from an argument in a postcondition outside of `old`
fn set(s: S) {
    *s.r = 5;
}

#[requires(*s.r == 0)]
#[ensures(get_s(old(s)) == 0)]
#[ensures(*s.r == 5)]
fn set_old(s: S) {
    *s.r = 5;
}

// A pure function does not change its arguments.
#[pure]
#[ensures(result == get_s(s))]
fn get_s_pure(s: S) -> i32 {
    *s.r
}

trait Tr {
    #[requires(*s.r == 0)]
    #[ensures(get_s(s) == 0)] //~ERROR: read from an argument in a postcondition outside of `old`
    fn m(&self, s: S);

    #[after_expiry(get_s(s) == 0)] //~ERROR: read from an argument in a pledge outside of `old`
    fn pledge_arg<'a>(&self, s: S<'a>) -> &'a mut i32;

    #[requires(*x == 0)]
    #[after_expiry(get_s(result) == 0)] //~ERROR: read from the result in a pledge
    fn pledge_result<'a>(&self, x: &'a mut i32) -> S<'a>;
}

// The specifications of a trait method are encoded for its implementations.
struct I;
impl Tr for I {
    fn m(&self, s: S) {
        *s.r = 5;
    }

    fn pledge_arg<'a>(&self, s: S<'a>) -> &'a mut i32 {
        s.r
    }

    fn pledge_result<'a>(&self, x: &'a mut i32) -> S<'a> {
        S { r: x }
    }
}

// A trait spec that only the method contracts cannot encode is still in the
// trait axioms, with its preconditions, so a stronger precondition of an impl
// that has its own postconditions is still reported.
trait Weaker {
    #[ensures(get_s(s) == 0)] //~ERROR: read from an argument in a postcondition outside of `old`
    fn f(&self, s: S, y: i32);
}

#[refine_trait_spec]
impl Weaker for I {
    #[requires(y > 0)] //~ERROR: the implementation's precondition may be stronger than the trait method's
    #[ensures(true)]
    fn f(&self, s: S, y: i32) {}
}

fn weaker_client<X: Weaker>(x: &X, r: &mut i32) {
    x.f(S { r }, 0);
}

fn main() {}
