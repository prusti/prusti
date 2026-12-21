#![feature(allocator_api)]

use prusti_contracts::*;
use std::vec::Vec;
use std::option::Option;

#[extern_spec]
impl<T> Option<T> {
    #[trusted]
    #[requires(self.is_some())]
    pub fn unwrap(self) -> T;
}

#[extern_spec]
impl<T, A: std::alloc::Allocator> Vec<T, A> {
    #[trusted]
    #[ensures(old(self.len()) == 0 ==> result.is_none())]
    #[ensures(old(self.len()) > 0 ==> result.is_some())]
    #[ensures(old(self.len()) > 0 ==> self.len() == old(self.len()) - 1)]
    pub fn pop(&mut self) -> Option<T>;

    #[trusted]
    #[ensures(self.len() == old(self.len()) + other.len())]
    pub fn append(&mut self, other: &mut Vec<T, A>);
}

fn main() {
    let mut v = Vec::new();
    v.push(2);
    v.push(3);
    v.push(5);
    assert!(v.len() == 3);
    v.pop();
    assert!(v.len() == 2);
    v.pop();
    v.pop();
    assert!(v.pop().is_none());
}
