use crate::*;

use alloc::vec::Vec;
use core::slice::SliceIndex;

#[extern_spec]
impl<T> [T] {
    #[trusted]
    #[pure]
    #[ensures(result == core::intrinsics::ptr_metadata(self))]
    fn len(&self) -> usize;

    #[trusted]
    #[pure]
    #[ensures(result == (self.len() == 0))]
    fn is_empty(&self) -> bool;

    #[trusted]
    #[requires(mid <= self.len())]
    #[ensures(result.0.len() == mid)]
    #[ensures(result.1.len() == old(self.len()) - mid)]
    #[ensures(forall(|x: usize| x < mid ==> old(&self[x]) === &(result.0)[x]))]
    #[ensures(forall(|x: usize| x < old(self.len()) - mid ==> old(&self[x + mid]) === &(result.1)[x]))]
    #[after_expiry(self.len() == old(self.len()))]
    #[after_expiry(forall(|x: usize| x < mid ==> &self[x] === before_expiry(&(result.0)[x])))]
    #[after_expiry(forall(|x: usize| x < old(self.len()) - mid ==> &self[x + mid] === before_expiry(&(result.1)[x])))]
    fn split_at_mut(&mut self, mid: usize) -> (&mut [T], &mut [T]);

    #[trusted]
    #[ensures(result.len() == self.len())]
    #[ensures(forall(|x: usize| x < old(self.len()) ==> result[x] === self[x], triggers=[(core::ops::Index::index(&result, x),)]))]
    fn to_vec(&self) -> Vec<T>
    where
        T: Clone;
}

/// Whether the slice index `index` addresses position `pos`. Uninterpreted;
/// the spec of each `SliceIndex` impl defines it for its own index type
/// (as postconditions of `SliceIndex::index`), so generic specs (e.g. of
/// `IndexMut`) can frame the positions an index does not touch.
#[pure]
#[trusted]
pub fn slice_index_touches<I>(_index: &I, _pos: usize) -> bool {
    unimplemented!()
}

#[extern_spec]
impl<T> SliceIndex<[T]> for usize {
    #[trusted]
    #[pure]
    #[ensures(forall(|i: usize| slice_index_touches(&self, i) == (self == i), triggers=[(slice_index_touches(&self, i),)]))]
    fn index(self, slice: &[T]) -> &T;

    #[trusted]
    #[pure]
    #[ensures(self < slice.len() ==> result.is_some())]
    #[ensures(self >= slice.len() ==> result.is_none())]
    fn get(self, slice: &[T]) -> Option<&Self::Output>;
}

#[extern_spec]
pub unsafe trait SliceIndex<T>
where
    T: ?Sized,
{
    #[trusted]
    #[pure]
    #[requires(self.get(slice).is_some())]
    fn index(self, slice: &T) -> &Self::Output
    where
        Self: Sized;

    #[trusted]
    #[pure]
    fn get(self, slice: &T) -> Option<&Self::Output>
    where
        Self: Sized;
}

#[extern_spec]
impl<T, I> core::ops::Index<I> for [T]
where
    I: SliceIndex<[T]>,
{
    #[trusted]
    #[pure]
    #[requires(index.get(self).is_some())]
    #[ensures(result === SliceIndex::index(index, self))]
    fn index(&self, index: I) -> &I::Output;
}
