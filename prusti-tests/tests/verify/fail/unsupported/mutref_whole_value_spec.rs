use prusti_contracts::*;

// A postcondition or pledge of an impure function is given the arguments as
// their snapshots before the call, and a pledge the result as its snapshot
// when the function returns. Their values behind mutable references are then
// stale, so a whole mutable reference can only be read from an argument
// inside `old`. A dereference of the argument itself reads the current value.
// In the trait axioms, encoded in pure code, the tuple's element is shallow,
// so its dereference is not supported there either.

#[requires(*t.0 == 0)]
#[ensures({ let r = t.0; *r == 5 })] //~ERROR: read from an argument in a postcondition outside of `old`
fn set(t: (&mut i32, i32)) {
    *t.0 = 5;
}

#[requires(*x == 0)]
#[ensures(old(*x) == 0)]
#[ensures(*x == 5)]
fn set_deref(x: &mut i32) {
    *x = 5;
}

trait Tr {
    #[requires(*t.0 == 0)] //~ERROR: dereference of the mutable reference `&mut i32` in pure code
    #[ensures({ let r = t.0; *r == 5 })] //~ERROR: read from an argument in a postcondition outside of `old`
    //~^ERROR: dereference of the mutable reference `&mut i32` in pure code
    fn m(&self, t: (&mut i32, i32));

    #[after_expiry({ let r = t.0; *r == 0 })] //~ERROR: read from an argument in a pledge outside of `old`
    //~^ERROR: dereference of the mutable reference `&mut i32` in pure code
    fn pledge_arg<'a>(&self, t: (&'a mut i32, i32)) -> &'a mut i32;

    #[requires(*x == 0)]
    #[after_expiry({ let r = result.0; *r == 0 })] //~ERROR: read from the result in a pledge
    //~^ERROR: dereference of the mutable reference `&mut i32` in pure code
    fn pledge_result<'a>(&self, x: &'a mut i32) -> (&'a mut i32, i32);
}

// The specifications of a trait method are encoded for its implementations.
struct I;
impl Tr for I {
    fn m(&self, t: (&mut i32, i32)) {
        *t.0 = 5;
    }

    fn pledge_arg<'a>(&self, t: (&'a mut i32, i32)) -> &'a mut i32 {
        t.0
    }

    fn pledge_result<'a>(&self, x: &'a mut i32) -> (&'a mut i32, i32) {
        (x, 0)
    }
}

fn main() {}
