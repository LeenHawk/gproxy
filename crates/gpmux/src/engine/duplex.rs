//! Bill and authorize every turn of a native WebSocket. A connection only
//! carries its units: responses, transcriptions, decisions, Live turns or the
//! session clock. Each half handles one frame at a time, so either side can
//! hold back the other. Nothing but the open units is kept.
mod download;
mod unit;
mod upload;
mod wire;

use super::{Target, accounting::Accounting};
use crate::{
    Error,
    billing::policy::Ceiling,
    cache::Cache,
    metering::SocketMeter,
    protocol::{Dialect, Operation, OperationKind},
    store::{Store, identity::Caller},
    transport::{Close, Frame, Socket},
};
use download::{Download, Turn};
use futures_util::{SinkExt, TryStreamExt, stream};
use std::{
    collections::BTreeMap,
    future::ready,
    ops::Deref,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use tokio::sync::mpsc;
pub(super) use wire::describe;

/// The authorized target of one connection. It never changes, while the
/// caller is verified again for every unit.
pub(super) struct Duplex {
    /// Set once the configuration of this connection was replaced.
    pub retired: Arc<AtomicBool>,
    pub store: Store,
    pub cache: Arc<dyn Cache>,
    pub accounting: Arc<Accounting>,
    pub(crate) entrance: Arc<crate::engine::execution::Entrance>,
    pub(crate) ttl: std::time::Duration,
    pub(crate) edits: crate::rewrite::Rules,
    pub caller: Caller,
    pub grant: Option<Ceiling>,
    pub target: Target,
    pub source: Operation,
    pub channel: String,
    pub product: Option<String>,
    pub connection_id: String,
    pub bounds: BTreeMap<String, i64>,
}

/// What reaches the client side from elsewhere than the upstream.
enum Signal {
    /// Admitted, and about to be sent.
    Turn(Box<Turn>),
    /// A close frame ends the connection.
    Reply(Frame),
}

struct Context {
    duplex: Duplex,
    signals: mpsc::Sender<Signal>,
    /// Open units other than the session clock.
    running: AtomicUsize,
}

impl Deref for Context {
    type Target = Duplex;
    fn deref(&self) -> &Duplex {
        &self.duplex
    }
}

impl Duplex {
    /// Pass the normalized upstream socket before any client frame was sent.
    /// Sessions billed by the clock are admitted here.
    pub async fn wrap(self, socket: Socket) -> Result<Socket, Error> {
        let operation = self.target.operation;
        let meter = SocketMeter::new(operation).ok_or(Error::NoTarget)?;
        let (signals, receive) = mpsc::channel(8);
        let context = Arc::new(Context {
            duplex: self,
            signals,
            running: AtomicUsize::new(0),
        });
        let session = if timed(operation) {
            let unit = context.open(unit::Open::new("session")).await?;
            Some(context.turn(unit))
        } else {
            None
        };
        let download = Download::new(context.clone(), socket.incoming, receive, meter, session);
        let incoming = stream::unfold(download, |mut download| async move {
            let frame = download.next().await?;
            Some((frame, download))
        });
        let outgoing = socket.outgoing.with_flat_map(move |frame: Frame| {
            stream::once(upload::forward(context.clone(), frame))
                .try_filter_map(|frame| ready(Ok(frame)))
        });
        Ok(Socket {
            incoming: Box::pin(incoming),
            outgoing: Box::pin(outgoing),
        })
    }
}

fn timed(operation: Operation) -> bool {
    match operation.kind() {
        OperationKind::ConnectRealtimeTranslation => true,
        OperationKind::ConnectLive => operation.dialect() != Dialect::Gemini,
        _ => false,
    }
}

impl Context {
    fn retired(&self) -> bool {
        self.duplex.retired.load(Ordering::Acquire)
    }

    /// Replaced, and without a turn that may still finish.
    fn expired(&self) -> bool {
        self.retired() && self.running.load(Ordering::Acquire) == 0
    }

    /// Edit a request, if a client frame begins the exchange, and keep the
    /// state for its answers. None if no rule can match them.
    fn begin_edits(&self, request: Option<&mut Frame>) -> Option<crate::rewrite::Context> {
        use crate::rewrite::{Direction, Facts};
        if self.edits.is_empty() {
            return None;
        }
        let mut edits = self.edits.begin();
        let identity = &self.caller.identity;
        let groups = self.accounting.policy.groups();
        let provider = groups.provider(&self.target.provider, &self.channel);
        let users = groups.user(&identity.user_id);
        let model = self
            .product
            .as_deref()
            .map_or_else(Vec::new, |id| groups.public_model(id));
        let native = self.target.model.as_deref().map_or_else(Vec::new, |id| {
            groups.upstream_model(&self.target.provider, id)
        });
        let facts = Facts {
            user: Some(&identity.user_id),
            organization: identity.organization_id.as_deref(),
            provider: Some(&self.target.provider),
            channel: Some(&self.channel),
            credential_id: Some(&self.target.credential_id),
            model: self.target.model.as_deref(),
            streaming: Some(true),
            operation: Some(self.target.operation.kind().as_str()),
            dialect: Some(self.target.operation.dialect().as_str()),
            user_groups: &users,
            provider_groups: &provider,
            model_groups: &model,
            upstream_groups: &native,
            ..Default::default()
        };
        if let Some(frame) = request
            && let Some(changed) = edit_frame(frame, &mut edits, Direction::Request, &facts)
        {
            *frame = changed;
        }
        if !edits.needs_json(Direction::Response, &facts) {
            return None;
        }
        edits.retain(&facts);
        Some(edits)
    }
}

fn reconnect() -> Frame {
    Frame::Close(Some(Close {
        code: 1012,
        reason: "configuration changed, reconnect".into(),
    }))
}

fn edit_frame(
    frame: &Frame,
    edits: &mut crate::rewrite::Context,
    direction: crate::rewrite::Direction,
    facts: &crate::rewrite::Facts<'_>,
) -> Option<Frame> {
    use crate::{rewrite::Unit, transport::Message};
    if !edits.needs_json(direction, facts) {
        return None;
    }
    let mut value: serde_json::Value = serde_json::from_slice(wire::payload(frame)?).ok()?;
    let kind = value
        .get("type")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    if !edits.apply_with(
        direction,
        Unit::Json {
            value: &mut value,
            event: kind.as_deref(),
        },
        facts,
    ) {
        return None;
    }
    let data = value.to_string();
    Some(Frame::Data(match frame {
        Frame::Data(Message::Binary(_)) => Message::Binary(data.into()),
        _ => Message::Text(data),
    }))
}
