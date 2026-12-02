//@ compile-flags: -Pcheck_panics=false
// Without checking panics, only the paths through a panic are assumed to be
// unreachable: `false` cannot be proved on the other paths.
use prusti_contracts::*;

fn after_panicking_branch(b: bool) {
    if b {
        unimplemented!()
    }
    prusti_assert!(false); //~ ERROR: the asserted expression might not hold
}

fn in_other_branch(b: bool) {
    if b {
        panic!()
    } else {
        prusti_assert!(false); //~ ERROR: the asserted expression might not hold
    }
}

fn only_panicking_path_is_cut(x: u32) {
    if x == 0 {
        todo!()
    }
    prusti_assert!(x != 0);
    prusti_assert!(x == 1); //~ ERROR: the asserted expression might not hold
}

fn after_unreachable_arm(o: Option<u32>) -> u32 {
    let v = match o {
        Some(v) => v,
        None => unreachable!(),
    };
    prusti_assert!(false); //~ ERROR: the asserted expression might not hold
    v
}

fn after_loop_with_panic(n: u32) {
    let mut i = 0;
    while i < n {
        body_invariant!(i < n);
        if i == 5 {
            unreachable!()
        }
        i += 1;
    }
    prusti_assert!(false); //~ ERROR: the asserted expression might not hold
}

fn with_live_borrow(v: &mut Vec<i32>, b: bool) {
    let r = &mut *v;
    if b {
        panic!()
    }
    r.push(1);
    prusti_assert!(false); //~ ERROR: the asserted expression might not hold
}

fn after_failing_assert(x: u32) {
    assert!(x > 5);
    prusti_assert!(x > 5);
    prusti_assert!(x > 6); //~ ERROR: the asserted expression might not hold
}

fn after_index(v: &[u32], i: usize) -> u32 {
    let r = v[i];
    prusti_assert!(false); //~ ERROR: the asserted expression might not hold
    r
}

fn stub() -> u32 {
    unimplemented!()
}

fn calls_stub() {
    let _x = stub();
    prusti_assert!(false); //~ ERROR: the asserted expression might not hold
}

fn diverge() -> ! {
    panic!()
}

fn after_diverging_call(b: bool) {
    if b {
        diverge()
    }
    prusti_assert!(false); //~ ERROR: the asserted expression might not hold
}

fn main() {}
