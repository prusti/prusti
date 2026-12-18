use crate::*;

#[extern_spec]
impl<T> Option<T> {
    #[trusted]
    #[pure]
    #[ensures(result == matches!(*self, Some(_)))]
    fn is_some(&self) -> bool;

    #[trusted]
    #[pure]
    #[ensures(result == !self.is_some())]
    fn is_none(&self) -> bool;
}
