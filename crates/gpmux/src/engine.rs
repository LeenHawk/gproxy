//! The engine keeps the full target and conversion plan behind a scheduling ID.
pub mod access;
#[cfg(not(target_arch = "wasm32"))]
pub mod accounting;
mod capture;
#[cfg(not(target_arch = "wasm32"))]
pub mod duplex;
#[cfg(not(target_arch = "wasm32"))]
pub mod events;
#[cfg(not(target_arch = "wasm32"))]
pub mod execution;
#[cfg(not(target_arch = "wasm32"))]
mod log_writer;
#[cfg(not(target_arch = "wasm32"))]
mod maintenance;
#[cfg(not(target_arch = "wasm32"))]
pub mod routing;
#[cfg(not(target_arch = "wasm32"))]
pub mod settlement;
#[cfg(not(target_arch = "wasm32"))]
pub use maintenance::Maintenance;
pub mod limits;
mod metering;
mod pool;
mod socket;
mod turns;
#[cfg(not(target_arch = "wasm32"))]
mod usage_writer;
#[cfg(not(target_arch = "wasm32"))]
pub use usage_writer::{UsageFailure, UsageWriter};
mod upstream;
pub use crate::channel::Target;
use crate::{
    Error, Route,
    convert::Plan,
    scheduler::{CandidateId, DecisionView, Scheduler, policy::Policy},
};
pub use capture::{Capture, Captured};
#[cfg(not(target_arch = "wasm32"))]
pub use log_writer::{LogWriter, WriterStats};
pub use metering::Metering;
pub use pool::{Upstream, UpstreamConfig, UpstreamPool};
pub use socket::meter_socket;
pub use upstream::{UpstreamReply, prepare, prepare_connection, prepare_with};

pub struct Candidate {
    pub id: CandidateId,
    pub target: Target,
    pub path: Path,
}

pub enum Path {
    Native,
    Convert(Plan),
}

/// A snapshot is scoped to one decision. Eligibility already includes ownership and access checks.
pub trait Candidates {
    fn view(&self) -> DecisionView<'_>;
    /// Consume this snapshot to prevent using a stale ID after replanning.
    fn select(self, id: CandidateId) -> Option<Candidate>;
}

pub trait Engine {
    type Scheduler: Scheduler;
    type Candidates: Candidates;

    /// Bind rules to the actual target of each call, including conversion subcalls.
    /// Use a separate rewrite attempt for each retry or provider switch.
    fn rewrites(&self, target: &Target) -> &crate::rewrite::Rules;
    fn begin_exchange(
        &self,
        attempt: &crate::rewrite::Attempt,
        target: &Target,
    ) -> crate::rewrite::Context {
        attempt.begin(self.rewrites(target))
    }
    fn scheduler(&self) -> &Self::Scheduler;
    fn policy(&self) -> &Policy;
    /// Assess each authorized path against the decoded input before projecting it to the scheduler.
    /// An unsupported path is an exclusion. A conversion error terminates the request.
    fn candidates(&self, route: &Route, paths: Vec<Candidate>) -> Result<Self::Candidates, Error>;
}

/// Settle once on completion, failure or cancellation, even across multiple physical calls.
pub trait Lifecycle {
    fn finish(self, outcome: Outcome<'_>);
}

pub enum Outcome<'a> {
    Completed,
    Failed(&'a crate::Error),
    Cancelled,
}
