use prusti_contracts::*;

#[pure]
#[ensures(*x == 5)]
fn g(x: &mut i32) -> i32 {
    *x = 5;
    0
}

fn client_g() {
    let mut a = 0;
    g(&mut a);
    assert!(a == 7); //~ ERROR: assignment to a part of a `&mut i32` in pure code: only fields and boxed values can be assigned to
}

fn main() {}
