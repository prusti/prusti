use prusti_contracts::*;

// Through a trait, the postconditions see the arguments after the call and
// the pledges see them once the borrow of the result expires.
trait T {
    #[ensures(*x == old(*x) + 1)]
    fn bump(&self, x: &mut i32);

    #[ensures(*result == old(*x))]
    #[after_expiry(*x == before_expiry(*result))]
    fn get<'a>(&self, x: &'a mut i32) -> &'a mut i32;
}

fn client<X: T>(t: &X, x: &mut i32) {
    *x = 0;
    t.bump(x);
    assert!(*x == 1);
    let r = t.get(x);
    assert!(*r == 1);
    *r = 7;
    assert!(*x == 7);
}

// In a by-value argument with a mutable reference, only the referent changes;
// the other fields keep their values.
pub struct S<'a> {
    pub r: &'a mut i32,
    pub k: u32,
}

trait F {
    #[ensures(result == s.k)]
    fn f(&self, s: S<'_>) -> u32;
}

struct I;

impl F for I {
    fn f(&self, s: S<'_>) -> u32 {
        s.k
    }
}

fn by_value(r: &mut i32) {
    let v = I.f(S { r, k: 3 });
    assert!(v == 3);
}

fn by_value_generic<X: F>(t: &X, r: &mut i32) {
    let v = t.f(S { r, k: 3 });
    assert!(v == 3);
}

// The wand of `get` gives back only the lifetime `'a` of `p`, so the pledge
// of a call through the trait does not read the referent of `p.y`.
pub struct P<'a, 'b> {
    pub x: &'a mut i32,
    pub y: &'b mut i32,
}

trait Part {
    fn get<'a, 'b>(&self, p: P<'a, 'b>) -> &'a mut i32;
}

fn partly_given_back<X: Part>(t: &X) {
    let mut a = 1;
    let mut b = 2;
    let r = t.get(P { x: &mut a, y: &mut b });
    *r = 5;
}
