//! What the variables of a suspended body refer to, for the collector.
//!
//! Nothing can look into a Rust future. So each `await` that can last has references to the
//! variables around it, in a [`Keeping`]. To find out what a body refers to, the collector polls
//! it with a [`Tracer`] in its coroutine: every [`Keeping`] that the body waits in then reports its
//! variables, and nothing else happens, as whatever suspends stays suspended.
//!
//! A variable of a type that isn't known here is left out, and so is what the code around an
//! `await` keeps without a variable. That only leaves a cycle in memory.

use std::{
    pin::Pin,
    task::{Context, Poll},
};

use crate::{
    Binding, Coroutine, Mixed, Nullable, Object, OwnCaptures, OwnedCall, Value,
    instance::{Cyclic, Instance, Links},
};

/// A variable of a body.
#[derive(Debug)]
pub struct Variable<'v, T>(pub &'v T);

/// Variables that own what they refer to. For others, method calls find [`ReportNothing`].
pub trait Report {
    /// Passes each counted reference to `links`.
    fn report(&self, links: &mut Links<'_, '_>);
}

/// Any variable, also one that borrows what another one owns.
pub trait ReportNothing {
    /// Does nothing.
    fn report(&self, _: &mut Links<'_, '_>) {}
}

impl<T> ReportNothing for &Variable<'_, T> {}

impl Report for Variable<'_, Value> {
    fn report(&self, links: &mut Links<'_, '_>) {
        links.any(self.0);
    }
}

impl Report for Variable<'_, Object> {
    fn report(&self, links: &mut Links<'_, '_>) {
        links.object(self.0);
    }
}

impl Report for Variable<'_, Binding> {
    fn report(&self, links: &mut Links<'_, '_>) {
        links.binding(self.0);
    }
}

impl Report for Variable<'_, OwnedCall> {
    fn report(&self, links: &mut Links<'_, '_>) {
        self.0.report(links);
    }
}

impl Report for Variable<'_, crate::Iterator> {
    fn report(&self, links: &mut Links<'_, '_>) {
        self.0.report(links);
    }
}

impl<const N: usize, const M: usize, const K: usize> Report for Variable<'_, OwnCaptures<N, M, K>> {
    fn report(&self, links: &mut Links<'_, '_>) {
        self.0.report(links);
    }
}

impl<T: Cyclic> Report for Variable<'_, Instance<T>> {
    fn report(&self, links: &mut Links<'_, '_>) {
        links.instance(self.0.as_nullable());
    }
}

impl<T: Cyclic> Report for Variable<'_, Nullable<T>> {
    fn report(&self, links: &mut Links<'_, '_>) {
        links.instance(self.0);
    }
}

impl<T: Cyclic> Report for Variable<'_, Mixed<T>> {
    fn report(&self, links: &mut Links<'_, '_>) {
        links.mixed(self.0);
    }
}

/// `future`, which the code around it awaits, with what reports the variables there.
///
/// It is no `async fn` for the reason that [`Coroutine::call`] is none.
pub fn keeping<F: Future>(
    coroutine: &Coroutine,
    future: F,
    report: impl Fn(&mut Links<'_, '_>),
) -> impl Future<Output = F::Output> {
    Keeping {
        coroutine,
        future,
        report,
    }
}

struct Keeping<'c, F, R> {
    coroutine: &'c Coroutine,
    future: F,
    report: R,
}

impl<F: Future, R: Fn(&mut Links<'_, '_>)> Future for Keeping<'_, F, R> {
    type Output = F::Output;

    #[inline]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        // SAFETY: nothing moves the future, which stays pinned with this.
        let (coroutine, future, report) = unsafe {
            let this = self.get_unchecked_mut();
            (
                this.coroutine,
                Pin::new_unchecked(&mut this.future),
                &this.report,
            )
        };
        coroutine.report(report);
        future.poll(cx)
    }
}

/// `variables![a, b]`: what reports these variables, for [`keeping`](crate::keeping()).
#[macro_export]
macro_rules! variables {
    [$($name:ident),*] => {
        |links: &mut $crate::Links<'_, '_>| {
            #[allow(unused_imports)]
            use $crate::{Report as _, ReportNothing as _};
            $((&$crate::Variable(&$name)).report(links);)*
        }
    };
}

/// `reports!(T)`: what reports the references of a `T`, for [`Task::tracing`](crate::Task::tracing).
#[macro_export]
macro_rules! reports {
    ($ty:ty) => {
        |it: &$ty, links: &mut $crate::Links<'_, '_>| {
            #[allow(unused_imports)]
            use $crate::{Report as _, ReportNothing as _};
            (&$crate::Variable(it)).report(links);
        }
    };
}
