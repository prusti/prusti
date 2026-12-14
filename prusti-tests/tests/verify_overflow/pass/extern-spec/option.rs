use prusti_contracts::*;

#[extern_spec]
impl<T> std::option::Option<T> {
    #[trusted]
    #[requires(self.is_some())]
    pub fn unwrap(self) -> T;

    #[trusted]
    pub fn unwrap_or(self, default: T) -> T;

    #[trusted]
    pub fn unwrap_or_else<F>(self, f: F) -> T
        where F: FnOnce() -> T;

    #[trusted]
    #[requires(self.is_some())]
    pub fn expect(self, msg: &str) -> T;

    #[trusted]
    pub fn as_ref(&self) -> Option<&T>;

    #[trusted]
    pub fn as_mut(&mut self) -> Option<&mut T>;
}

fn main() {
    let mut x = Some(3);
    assert!(x.is_some());
    x = None;
    assert!(x.is_none());
}
