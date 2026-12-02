//@ compile-flags: -Pcheck_panics=false

fn f(x: u32) {
    assert!(x > 5);
    unimplemented!()
}

fn main() {}
