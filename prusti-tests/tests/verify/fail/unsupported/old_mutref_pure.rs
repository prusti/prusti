use prusti_contracts::*;

// A trait's specification is also encoded in pure code. There the snapshot
// read in `old` holds the value behind `s.r` before the call, but `*old(s).r`
// is the value at the old address after it.

pub struct S<'a> {
    pub r: &'a mut i32,
}

trait Tr {
    #[ensures(result == *old(s).r)] //~ERROR: `old` of a value of type `S<'_>`, which holds a mutable reference
    fn g(&self, s: S) -> i32;
}

struct I;
impl Tr for I {
    fn g(&self, s: S) -> i32 {
        *s.r = 5;
        5
    }
}

// The specification is encoded for a call through the trait, which then
// cannot be made.
fn client(a: &mut i32) {
    *a = 1;
    let v = I.g(S { r: a }); //~ERROR: precondition might not hold
    assert!(v == 1);
}
