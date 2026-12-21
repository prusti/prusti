#![feature(allocator_api)]

use prusti_contracts::*;

#[extern_spec]
impl<T, A: std::alloc::Allocator> Vec<T, A> {
    #[trusted]
    #[ensures(self.len() == old(self.len()))]
    fn shrink_to_fit(&mut self);
}

#[extern_spec]
impl<T, A: std::alloc::Allocator> Vec<T, A> {
    #[trusted]
    #[ensures(self.len() == old(self.len()))]
    fn shrink_to_fit(&mut self); //~ ERROR: duplicate specification for std::vec::Vec::<T, A>::shrink_to_fit
}
