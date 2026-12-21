use prusti_contracts::*;

// A pure function's argument has a deep snapshot, holding the value behind its
// mutable reference.
#[pure]
fn get(x: &mut i32) -> i32 {
    *x
}

// A tuple is encoded over its element types as type parameters, whose
// snapshots are shallow, so a mutable reference read out of it lacks the value
// behind it.
#[pure]
fn deref_elem(t: (&mut i32, i32)) -> i32 {
    let (a, _) = t;
    *a //~ ERROR: dereference of the mutable reference `&mut i32` in pure code, whose snapshot does not hold the value behind it
}

trait Tr {
    #[ensures({ let r = s.0; result == old(*r) })] //~ ERROR: dereference of the mutable reference `&mut i32` in pure code, whose snapshot does not hold the value behind it
    fn get<'a>(&self, s: (&'a mut i32, i32)) -> i32;
}

// Impure code reads the value from the heap.
fn impure(t: (&mut i32, i32)) {
    *t.0 = 5;
    let v = get(t.0);
    prusti_assert!(v == 5);
}

fn impure_wrong(t: (&mut i32, i32)) {
    *t.0 = 5;
    let v = get(t.0);
    prusti_assert!(v == 4); //~ ERROR: the asserted expression might not hold
}

// So do the specifications of an impure function.
#[requires(*t.0 == 0)]
#[ensures({ let r = t.0; *r == 5 })]
fn set_elem(t: (&mut i32, i32)) {
    *t.0 = 5;
}

#[requires(*t.0 == 0)]
#[ensures({ let r = t.0; *r == 0 })] //~ ERROR: postcondition might not hold
fn set_elem_wrong(t: (&mut i32, i32)) {
    *t.0 = 5;
}

fn client<X: Tr>(t: &X, x: &mut i32) {
    // The specs of `Tr::get` are skipped, so its precondition is unknown.
    let _ = t.get((&mut *x, 0)); //~ ERROR: precondition might not hold
}

// A call through a trait gives an implementation for a mutable reference type
// only the shallow snapshot of `Self`, so its specification cannot be stated
// there, and a call through the trait assumes nothing about it.
pub trait Set {
    fn set(self, v: i32);
}

#[refine_trait_spec]
impl Set for &mut i32 {
    #[ensures(*self == v)]
    fn set(self, v: i32) { //~ ERROR: a call through the trait to this implementation of `Set::set`
        *self = v
    }
}

fn set_client(x: &mut i32) {
    x.set(5);
    prusti_assert!(*x == 5); //~ ERROR: the asserted expression might not hold
}

trait Key {
    #[pure]
    fn key(self) -> u32;
}

impl Key for &mut i32 {
    fn key(self) -> u32 { //~ ERROR: a call through the trait to this implementation of `Key::key`
        3
    }
}

fn key_client(x: &mut i32) {
    let v = x.key();
    prusti_assert!(v == 3); //~ ERROR: the asserted expression might not hold
}

fn main() {}
