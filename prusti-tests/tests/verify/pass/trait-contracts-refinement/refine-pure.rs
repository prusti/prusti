//! A `#[refine_trait_spec]` implementation may strengthen the trait method's
//! specification. Here the impl keeps the method `#[pure]` (as required to
//! refine a pure trait method) and adds a postcondition, which callers can then
//! rely on.

use prusti_contracts::*;

trait Trait {
    #[pure]
    fn foo(&self) -> i32;
}

struct Struct(i32);

#[refine_trait_spec]
impl Trait for Struct {
    #[pure]
    #[ensures(result == self.0)]
    fn foo(&self) -> i32 {
        self.0
    }
}

fn client(s: &Struct) {
    // Relies on the refined postcondition of `foo`.
    assert!(s.foo() == s.0);
}

// A call through the trait sees an implementation for a type holding a mutable
// reference through the type parameter `Self`, and so only its shallow
// snapshot, which is all the refined postconditions read here.
pub struct S<'a> {
    pub r: &'a mut i32,
    pub k: u32,
}

trait Tr {
    fn get(self) -> u32;
    fn same(self) -> u32;
}

#[refine_trait_spec]
impl Tr for S<'_> {
    #[ensures(result == 7)]
    fn get(self) -> u32 {
        7
    }

    #[ensures(result == self.k)]
    fn same(self) -> u32 {
        self.k
    }
}

fn s_client(x: &mut i32, y: &mut i32) {
    let v = S { r: x, k: 1 }.get();
    prusti_assert!(v == 7);
    let w = S { r: y, k: 3 }.same();
    prusti_assert!(w == 3);
}
