use prusti_contracts::*;

// A trait's specification is also encoded in pure code. There the snapshot
// read in `old` holds the value behind `x` before the call, but `*old(x)` is
// the value at the old address after it.

trait Tr {
    #[ensures(result == *old(x))] //~ERROR: `old` of a value of type `&mut i32`, which holds a mutable reference
    //~^ERROR: mutable borrow of `i32` in a specification
    fn g(&self, x: &mut i32) -> i32;
}

struct I;
impl Tr for I {
    fn g(&self, x: &mut i32) -> i32 {
        *x = 5;
        5
    }
}

// The specification is encoded for a call through the trait, which then
// cannot be made.
fn client(a: &mut i32) {
    *a = 1;
    let v = I.g(a); //~ERROR: precondition might not hold
    assert!(v == 1);
}
