use prusti_contracts::*;

struct S {
    f: i32,
}

pub fn write_unpacked_node() {
    let mut s = S { f: 1 };
    let r = &mut s;
    let p = &raw mut (*r).f;
    *r = S { f: 2 };
    let y = unsafe { *p };
    prusti_assert!(y == 1); //~ ERROR: the asserted expression might not hold
}

pub fn write_unpacked_node_2() {
    let mut s = S { f: 1 };
    let r = &mut s;
    let p = &raw mut (*r).f;
    *r = S { f: 2 };
    let y = r.f;
    let _y2 = unsafe { *p };
    prusti_assert!(y == 1); //~ ERROR: the asserted expression might not hold
    prusti_assert!(y == 2); //~ ERROR: the asserted expression might not hold
    prusti_assert!(false); //~ ERROR: the asserted expression might not hold
}