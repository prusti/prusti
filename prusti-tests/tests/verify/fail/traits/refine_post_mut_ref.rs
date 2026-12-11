use prusti_contracts::*;

// The refinement check compares the postconditions over the states before and
// after the call, so `old` in them is not the current value.
trait T {
    #[ensures(*x == old(*x) + 2)]
    fn bump(&self, x: &mut i32);
}

struct S;

#[refine_trait_spec]
impl T for S {
    #[ensures(*x == old(*x) + 1)] //~ ERROR: the implementation's postcondition may be weaker than the trait method's
    fn bump(&self, x: &mut i32) {
        *x += 1;
    }
}

// The same through a struct that holds a mutable reference, whose referent's
// predicate is nested in the struct's.
pub struct W<'a> {
    pub r: &'a mut i32,
}

trait U {
    #[ensures(*w.r == old(*w.r) + 2)]
    fn bump(&self, w: &mut W<'_>);

    #[ensures(*w.r == old(*w.r))]
    fn keep(&self, w: &mut W<'_>);
}

#[refine_trait_spec]
impl U for S {
    #[ensures(*w.r == old(*w.r) + 1)] //~ ERROR: the implementation's postcondition may be weaker than the trait method's
    fn bump(&self, w: &mut W<'_>) {
        *w.r += 1;
    }

    fn keep(&self, w: &mut W<'_>) {}
}
