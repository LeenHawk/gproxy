//! Contracts for composing conversions with ordinary async Rust functions.
//! A converter owns its local values. The engine owns I/O, commit timing and retries.
#![forbid(unsafe_code)]

pub mod codec;
pub mod mapping;
pub mod state;

pub use codec::Output;
use gpmux_ir::Ir;
pub use mapping::{Action, Conversion, ConversionError, Converted, Mapping};

use gpmux_channel::{Failure, Target};
use gpmux_protocol::{
    Operation,
    transport::{Handshake, Request, Response, Socket},
};
use gpmux_resource::Resources;
use state::{Commit, Scope, StateError};
use std::future::Future;

/// Candidate assessment is read-only. It cannot consume a stream or execute a step.
pub enum Assessment {
    Available(Plan),
    Unsupported(&'static str),
}

pub struct Plan {
    pub path: &'static str,
    pub fidelity: Fidelity,
    pub steps: Vec<Step>,
    pub estimated_calls: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fidelity {
    Exact,
    Equivalent,
    Lossy,
    Unknown,
}

/// Review metadata only. Rust control flow determines which steps actually run.
pub struct Step {
    pub name: &'static str,
    pub mappings: &'static [Mapping],
    pub reads: &'static [Read],
    pub writes: &'static [Write],
}

pub struct Read {
    pub name: &'static str,
    pub scope: Scope,
    pub when: &'static str,
    pub on_missing: &'static str,
}

pub struct Write {
    pub name: &'static str,
    pub scope: Scope,
    pub commit: Commit,
}

/// Reports refer to the same definitions used in the static mapping table.
/// Never include raw bodies, state values or credentials.
pub struct Report<'a> {
    pub step: &'a Step,
    pub applied: &'a [&'static Mapping],
    pub outcome: Outcome,
}

pub enum Outcome {
    Applied,
    Skipped(&'static str),
    Failed(&'static str),
}

/// All subcalls share the attempt's target, deadline and call budget.
/// Implement `State<K>` for the specific state keys a converter needs.
pub trait Context: Send + Sync {
    type Resources: Resources<Error = Error>;

    /// Bound to the caller and selected destination for this attempt.
    ///
    /// ```
    /// use gpmux_convert::{Context, Error};
    /// use gpmux_ir::media::Media;
    /// use gpmux_resource::{Delivered, Delivery, Native, Resources, Retention};
    /// use std::time::SystemTime;
    ///
    /// async fn video(cx: &impl Context, media: Media, fetch_by: SystemTime, retain_until: SystemTime) -> Result<Delivered, Error> {
    ///     let files = cx.resources();
    ///     let file = files.resolve(media, Retention::Until(retain_until)).await?;
    ///     let forms = [Delivery::Url, Delivery::Native(Native::FileId)];
    ///     files.deliver("video", &file, "input", &forms, fetch_by).await
    /// }
    /// ```
    fn resources(&self) -> &Self::Resources;
    fn target(&self) -> &Target;
    fn report(&self, report: Report<'_>);
    /// The step name identifies this exchange's outputs within the current attempt.
    /// The executor publishes them after success, never from partial or failed streams.
    fn exchange(
        &self,
        step: &str,
        operation: &Operation,
        request: Request,
    ) -> impl Future<Output = Result<Response, Error>> + Send;
    fn connect(
        &self,
        step: &str,
        operation: &Operation,
        handshake: Handshake,
    ) -> impl Future<Output = Result<Session, Error>> + Send;
}

/// A single source operation may need several distinct target operations.
/// The converter returns the source operation's IR for the client reply codec.
pub trait Converter<I: Ir, C: Context> {
    fn assess(&self, input: &I::Request, target: &Target) -> Result<Assessment, ConversionError>;
    /// The selected attempt takes ownership of the input. A retry needs a replayable source.
    fn convert(
        &self,
        context: C,
        plan: Plan,
        input: I::Request,
    ) -> impl Future<Output = Result<Output<I>, Error>> + Send;
}

/// A duplex conversion owns connection state across turns. It may issue HTTP subcalls
/// or connect to a native upstream socket through the same attempt context.
pub trait SessionConverter<C: Context> {
    fn assess(&self, handshake: &Handshake, target: &Target)
    -> Result<Assessment, ConversionError>;
    fn open(
        &self,
        context: C,
        plan: Plan,
        handshake: Handshake,
    ) -> impl Future<Output = Result<Session, Error>> + Send;
}

pub struct Session {
    pub subprotocol: Option<String>,
    pub socket: Socket,
}

/// Only an upstream failure can be considered for retry by the engine.
#[derive(Debug)]
pub enum Error {
    Conversion(ConversionError),
    State(StateError),
    Resource(gpmux_resource::Error),
    Upstream(Failure),
    Cancelled,
    Limit,
}

impl From<gpmux_resource::Error> for Error {
    fn from(error: gpmux_resource::Error) -> Self {
        Self::Resource(error)
    }
}
