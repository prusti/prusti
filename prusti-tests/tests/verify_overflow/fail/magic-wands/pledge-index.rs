use prusti_contracts::*;

#[trusted]
#[after_expiry(a.len() > 1 ==> a[1] == 0)]
fn pledge_noquant<'a>(a: &'a mut [i32]) -> &'a mut [i32] {
    panic!()
}

fn pledge_index(a: &mut [i32]) {
    if a.len() == 2 {
        let x = a[0];
        let _r = pledge_noquant(a);
        prusti_assert!(x == x + 2); //~ ERROR: the asserted expression might not hold
    }
}
