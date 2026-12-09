use prusti_contracts::*;

trait SomeTrait {
    fn foo(x: &mut i32) -> &mut i32;
}
struct SomeStruct;
#[refine_trait_spec]
impl SomeTrait for SomeStruct {
    #[ensures(*result == old(*x))]
    #[after_expiry(before_expiry(*result) == *x)]
    fn foo(x: &mut i32) -> &mut i32 {
        x
    }
}

// The trait has no pledges, so a call that resolves to the impl gets the
// impl's own.
fn client() {
    let mut a = 1;
    let r = SomeStruct::foo(&mut a);
    *r = 7;
    prusti_assert!(a == 7);
}
