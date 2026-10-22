use crate::*;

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
    // TODO: Convert to quantifier once custom triggers are supported
    #[ensures(slice_index_touches(&self, 0) == (self == 0))]
    #[ensures(slice_index_touches(&self, 1) == (self == 1))]
    #[ensures(slice_index_touches(&self, 2) == (self == 2))]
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
