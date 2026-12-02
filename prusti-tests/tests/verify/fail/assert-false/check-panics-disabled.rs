//@ compile-flags: -Pcheck_panics=false
use prusti_contracts::*;

fn f(b: bool) {
    if b {
        panic!()
    }
    prusti_assert!(false); //~ ERROR: the asserted expression might not hold
}

fn main() {}
