use prusti_contracts::*;

pub struct S {
    v: i32,
}

// A pure function reads the current value behind a mutable reference argument.
#[pure]
fn get(s: &mut S) -> i32 {
    s.v
}

fn client(s: &mut S) {
    s.v = 3;
    let v1 = get(s);
    prusti_assert!(v1 == 3);
    s.v = 4;
    let v2 = get(s);
    prusti_assert!(v2 == 4);
}

// A call to a pure function, also through a trait, keeps the value behind a
// mutable reference argument.
fn client_unchanged(s: &mut S) {
    s.v = 3;
    let _ = get(s);
    prusti_assert!(s.v == 3);
}

trait T {
    #[pure]
    fn get_t(&self, x: &mut i32) -> i32;
}

fn client_trait<X: T>(t: &X, x: &mut i32) {
    *x = 3;
    let _ = t.get_t(x);
    prusti_assert!(*x == 3);
}
