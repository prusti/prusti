use prusti_contracts::*;

// The impl's parameters in a different order than the target's.
#[extern_spec]
impl<E, T> Result<T, E> {
    #[trusted]
    fn ok(self) -> Option<T>; //~ ERROR: Invalid external specification
}

// The spec would apply to `Option<T>::as_slice` for every `T`, not only for
// vectors.
#[extern_spec]
impl<T> Option<Vec<T>> {
    #[pure]
    #[trusted]
    fn as_slice(&self) -> &[Vec<T>]; //~ ERROR: Invalid external specification
}

// The same for a type without parameters.
#[extern_spec]
impl Option<i32> {
    #[trusted]
    fn iter(&self) -> std::option::Iter<'_, i32>; //~ ERROR: Invalid external specification
}

// One parameter for both of the target's.
#[extern_spec]
impl<T> Result<T, T> {
    #[trusted]
    fn err(self) -> Option<T>; //~ ERROR: Invalid external specification
}
