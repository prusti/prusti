use prusti_contracts::*;

// A pledge on a result with borrows that expire separately is not supported.
// It is reported at the pledge and left out: the function is still encoded
// and verified without it.

#[after_expiry(true)] //~ERROR: pledges on a function whose result contains borrows that expire separately are not supported
pub fn two<'a, 'b>(x: &'a mut u32, y: &'b mut u32) -> (&'a mut u32, &'b mut u32) {
    prusti_assert!(false); //~ERROR: the asserted expression might not hold
    (x, y)
}

// The pledge would not hold, but it is left out, so only the unsupported
// feature is reported.
#[after_expiry(false)] //~ERROR: pledges on a function whose result contains borrows that expire separately are not supported
pub fn two_false<'a, 'b>(x: &'a mut u32, y: &'b mut u32) -> (&'a mut u32, &'b mut u32) {
    (x, y)
}

// Calls of a trait method go through the trait, which does not establish an
// expiry obligation, so the pledges with one are left out of them and reported
// where they are left out.
pub trait T {
    #[assert_on_expiry(*result >= 0, *x == before_expiry(*result))] //~ERROR: expiry obligations (`assert_on_expiry`) on a method of a trait or of a trait impl are not supported
    fn get<'a>(&self, x: &'a mut i32) -> &'a mut i32;
}

pub fn t_client<X: T>(t: &X, x: &mut i32) {
    let r = t.get(x);
    *r = -1;
}

pub trait U {
    fn get<'a>(&self, x: &'a mut i32) -> &'a mut i32;
}

pub struct S;

#[refine_trait_spec]
impl U for S {
    #[assert_on_expiry(*result >= 0, *x == before_expiry(*result))] //~ERROR: expiry obligations (`assert_on_expiry`) on a method of a trait or of a trait impl are not supported
    fn get<'a>(&self, x: &'a mut i32) -> &'a mut i32 {
        x
    }
}

pub fn u_client(s: &S, x: &mut i32) {
    let r = s.get(x);
    *r = -1;
}

// So are those of an extern spec of a trait. Without the error, a caller that
// violates the obligation would verify.
#[extern_spec]
trait AsMut<T: ?Sized> {
    #[trusted]
    #[assert_on_expiry(false, true)] //~ERROR: expiry obligations (`assert_on_expiry`) on a method of a trait or of a trait impl are not supported
    fn as_mut(&mut self) -> &mut T;
}

pub fn as_mut_client<X: AsMut<i32>>(x: &mut X) {
    let r = x.as_mut();
    *r = -1;
}
