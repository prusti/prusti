use prusti_contracts::*;

fn main() {
    let mut x = [1, 2, 3, 4];
    let sl_x = &mut x;
    let (sl_x_1, sl_x_2) = sl_x.split_at_mut(2);
    prusti_assert!(sl_x_1[0] == 1);
    prusti_assert!(sl_x_2[0] == 3);
    sl_x_1[0] = sl_x_2[0]; // we need sl_x_1 and sl_x_2 until here; even without the remaining assertions in this test case the access to sl_x_1 and sl_x_2 is thus necessary
    prusti_assert!(x[0] == x[2]);
}
