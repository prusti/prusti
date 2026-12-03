use prusti_contracts::*;

fn main() {
    let mut x = [1, 2, 3, 4];
    let sl_x = &mut x;
    let v_x: Vec<i32> = sl_x.to_vec();
    prusti_assert!(v_x.len() == 4);
    prusti_assert!(v_x[0] == 1);
    prusti_assert!(v_x[1] == 2);
    prusti_assert!(v_x[2] == 3);
    prusti_assert!(v_x[3] == 4);
}
