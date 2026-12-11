use prusti_contracts::*;

pub struct S<'a> {
    pub r: &'a mut i32,
}

// A pure function's argument has a deep snapshot, holding the value behind its
// mutable reference.
#[pure]
fn get_s(s: S<'_>) -> i32 {
    *s.r
}

// A tuple is encoded over its element types as type parameters, whose
// snapshots are shallow, so a value read out of it lacks the values behind its
// mutable references, also when it is copied.
#[pure]
fn f(t: (S<'_>, i32)) -> i32 {
    get_s(t.0) //~ ERROR: passing `S<'_>` to a pure function from a place that does not hold the values behind its mutable references
}

// The result of a pure function has a deep snapshot too.
#[pure]
fn first(t: (S<'_>, i32)) -> S<'_> {
    t.0 //~ ERROR: returning `S<'_>` from a place that does not hold the values behind its mutable references
}

pub struct K<'a> {
    pub r: &'a mut i32,
    pub k: i32,
}

// A local that some branch leaves with a shallow snapshot is shallow after the
// join, which only uses that need the values behind its mutable references
// cannot handle.
#[pure]
fn join_k(b: bool, t: (K<'_>, i32), s: K<'_>) -> i32 {
    let x = if b { t.0 } else { s };
    x.k
}

#[pure]
#[requires(t.0.k == 3 && s.k == 4)]
#[ensures(result == 3)]
fn join_k_client(t: (K<'_>, i32), s: K<'_>) -> i32 {
    join_k(true, t, s)
}

#[pure]
#[requires(t.0.k == 3 && s.k == 4)]
#[ensures(result == 3)] //~ ERROR: postcondition might not hold
fn join_k_client_wrong(t: (K<'_>, i32), s: K<'_>) -> i32 {
    join_k(false, t, s)
}

#[pure]
fn join_deref(b: bool, t: (K<'_>, i32), s: K<'_>) -> i32 {
    let x = if b { t.0 } else { s };
    *x.r //~ ERROR: dereference of the mutable reference `&mut i32` in pure code, whose snapshot does not hold the value behind it
}

#[pure]
fn join_result<'a>(b: bool, t: (S<'a>, i32), s: S<'a>) -> S<'a> {
    if b { t.0 } else { s } //~ ERROR: returning `S<'_>` from a place that does not hold the values behind its mutable references
}

#[requires(get_s(t.0) == 1)] //~ ERROR: passing `S<'_>` to a pure function from a place that does not hold the values behind its mutable references
fn in_spec(t: (S<'_>, i32)) {}

trait Tr {
    #[ensures({ let r = s.0; result == old(*r) })] //~ ERROR: dereference of the mutable reference `&mut i32` in pure code, whose snapshot does not hold the value behind it
    //~^ ERROR: read from an argument in a postcondition outside of `old`
    fn get<'a>(&self, s: (&'a mut i32, i32)) -> i32;
}

// Impure code reads the value from the heap.
fn impure(t: (S<'_>, i32)) {
    *t.0.r = 5;
    let v = get_s(t.0);
    prusti_assert!(v == 5);
}

fn client<X: Tr>(t: &X, x: &mut i32) {
    let _ = f((S { r: &mut *x }, 0));
    // The specs of `Tr::get` are skipped, so its precondition is unknown.
    let _ = t.get((&mut *x, 0)); //~ ERROR: precondition might not hold
}

// A call through a trait gives an implementation for a type holding a mutable
// reference only the shallow snapshot of `Self`, so its specification cannot
// read the value behind the reference there.
pub trait Set {
    fn set(self, v: i32);
}

#[refine_trait_spec]
impl Set for &mut i32 {
    #[ensures(*self == v)] //~ ERROR: dereference of the mutable reference `&mut i32` in pure code, whose snapshot does not hold the value behind it
    fn set(self, v: i32) {
        *self = v
    }
}

fn set_client(x: &mut i32) {
    x.set(5);
    prusti_assert!(*x == 7); //~ ERROR: the asserted expression might not hold
}

// Nor can the result of a pure implementation, which takes the deep snapshot,
// be stated there.
trait Key {
    #[pure]
    fn key(self) -> u32;
}

impl Key for S<'_> {
    fn key(self) -> u32 { //~ ERROR: a call through the trait to this pure implementation of `Key::key`
        3
    }
}

fn key_client(x: &mut i32) {
    let v = S { r: x }.key();
    prusti_assert!(v == 3); //~ ERROR: the asserted expression might not hold
}
