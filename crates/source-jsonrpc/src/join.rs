//! The calls of one fetch, out together: futures polled side by side,
//! their reads in their order once every one is done, or the first error
//! as soon as one fails. The others are dropped with it, and each gives
//! back what it took of the pacer and never sent.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

pub(crate) type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A fetch's part to come: its reads, or why it has none.
type Part<'a, T, E> = Boxed<'a, Result<Vec<T>, E>>;

pub(crate) struct All<'a, T, E> {
    pending: Vec<Option<Part<'a, T, E>>>,
    done: Vec<Option<Vec<T>>>,
}

/// Every future of `futures`, polled together.
pub(crate) fn all<'a, T, E>(futures: Vec<Part<'a, T, E>>) -> All<'a, T, E> {
    All {
        done: futures.iter().map(|_| None).collect(),
        pending: futures.into_iter().map(Some).collect(),
    }
}

impl<T: Unpin, E: Unpin> Future for All<'_, T, E> {
    type Output = Result<Vec<T>, E>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let mut left = false;
        for (slot, out) in this.pending.iter_mut().zip(this.done.iter_mut()) {
            if let Some(future) = slot {
                match future.as_mut().poll(cx) {
                    Poll::Ready(Ok(value)) => {
                        *out = Some(value);
                        *slot = None;
                    }
                    Poll::Ready(Err(e)) => {
                        this.pending.clear();
                        return Poll::Ready(Err(e));
                    }
                    Poll::Pending => left = true,
                }
            }
        }
        if left {
            return Poll::Pending;
        }
        Poll::Ready(Ok(this.done.drain(..).flatten().flatten().collect()))
    }
}
