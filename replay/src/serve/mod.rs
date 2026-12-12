//! **The loopback doubles**: a recording served back as the provider sent
//! it, to a client that speaks to a provider: the gRPC stream's sessions
//! and frames, and the JSON-RPC calls' answers. They serve the records as
//! the recorder wrote them, raw, and decode nothing; a fault is a
//! recording that has it (a session that ends with an error, an answer
//! that is a 429, a frame that comes late at a recorded pace).

pub mod grpc;
pub mod rpc;

pub use grpc::GrpcDouble;
pub use rpc::RpcDouble;

/// The answers recorded to one request, in their order, and how many were
/// given: the n-th asking gets the n-th, and none once they are spent.
#[derive(Debug)]
pub(crate) struct Answers<T> {
    given: usize,
    all: Vec<T>,
}

impl<T: Clone> Answers<T> {
    pub(crate) fn new() -> Answers<T> {
        Answers {
            given: 0,
            all: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, answer: T) {
        self.all.push(answer);
    }

    /// The next answer; `None` once every recorded one was given.
    pub(crate) fn next(&mut self) -> Option<T> {
        let answer = self.all.get(self.given)?.clone();
        self.given += 1;
        Some(answer)
    }
}
