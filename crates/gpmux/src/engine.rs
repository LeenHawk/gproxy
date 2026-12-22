//! The engine keeps the full target and conversion plan behind a scheduling ID.
pub use crate::channel::Target;
use crate::{
    Error, Route,
    convert::Plan,
    scheduler::{CandidateId, DecisionView, Scheduler, policy::Policy},
};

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

    /// Select a fixed rule snapshot for a request or WebSocket turn.
    fn rewrites(&self, route: &Route) -> crate::rewrite::Rules;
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
