//! Associate interleaved responses with their requests. Payloads remain on the
//! connection. A completed turn stores only its own times and byte counts.
use crate::observability::{
    Direction, ErrorInfo, ErrorKind, Exchange, Outcome, Record, Signal, Stage, Timing, Traffic,
};

#[derive(Default)]
pub(super) struct Turns {
    ordinal: u64,
    // Usually just one. Order matters when the server assigns IDs in FIFO order.
    open: Vec<Turn>,
}

#[derive(Default)]
struct Turn {
    ordinal: u64,
    stream: Option<String>,
    response: Option<String>,
    started: i64,
    first_byte: Option<i64>,
    timing: Timing,
    traffic: Traffic,
    interrupted: bool,
}

impl Turn {
    fn finish(self, parent: &Record, now: i64, outcome: Outcome) -> Record {
        let mut record = Record::new(
            format!("turn:{}:{}", parent.id, self.ordinal),
            parent.side,
            parent.identity.clone(),
            Exchange::Turn {
                connection_id: parent.id.clone(),
                ordinal: self.ordinal,
            },
            self.started,
        );
        record.operation.clone_from(&parent.operation);
        record.model.clone_from(&parent.model);
        record.provider.clone_from(&parent.provider);
        record.credential_id.clone_from(&parent.credential_id);
        record.attempt.clone_from(&parent.attempt);
        record.timing = self.timing;
        record.traffic = self.traffic;
        record.first_byte_at_ms = self.first_byte;
        if outcome == Outcome::Failed {
            record.error = Some(ErrorInfo {
                stage: Some(Stage::WebSocket),
                kind: ErrorKind::Upstream,
                message: Default::default(),
            });
        }
        record.finish(outcome, now);
        record
    }
}

impl Turns {
    fn begin(&mut self, stream: Option<String>, now: i64) -> usize {
        self.ordinal += 1;
        self.open.push(Turn {
            ordinal: self.ordinal,
            stream,
            started: now,
            ..Default::default()
        });
        self.open.len() - 1
    }
    pub fn idle(&self) -> bool {
        self.open.is_empty()
    }

    fn locate(&self, s: &Signal) -> Option<usize> {
        if s.rejected_request {
            return self
                .open
                .iter()
                .rposition(|t| t.stream == s.stream && t.first_byte.is_none());
        }
        if let Some(id) = &s.response
            && let Some(i) = self
                .open
                .iter()
                .position(|t| t.response.as_ref() == Some(id))
        {
            return Some(i);
        }
        if !s.start
            && s.response.is_none()
            && let Some(i) = self
                .open
                .iter()
                .position(|t| t.stream == s.stream && t.first_byte.is_some())
        {
            // A new client turn can arrive while Gemini is still ending the prior one.
            return Some(i);
        }
        self.open
            .iter()
            .position(|t| t.stream == s.stream && t.first_byte.is_none())
    }
    pub fn observe(
        &mut self,
        parent: &Record,
        dir: Direction,
        s: Signal,
        len: u64,
        now: i64,
    ) -> (Option<u64>, Option<Record>) {
        if dir == Direction::Request {
            if !s.request {
                return (None, None);
            }
            let i = self.begin(s.stream, now);
            let turn = &mut self.open[i];
            turn.timing.sent_at_ms = Some(now);
            turn.traffic.request_bytes = len;
            return (Some(turn.ordinal), None);
        }
        // Session-level errors can be recoverable and do not terminate a live response.
        if s.error
            && !s.rejected_request
            && s.stream.is_none()
            && s.response.is_none()
            && self.open.iter().any(|t| t.first_byte.is_some())
        {
            return (None, None);
        }
        if !(s.start
            || s.output
            || s.end
            || s.interrupted
            || s.generation_end
            || s.response.is_some()
            || s.stream.is_some())
        {
            return (None, None);
        }
        let i = match self.locate(&s) {
            Some(i) => i,
            None if s.start || s.output => self.begin(s.stream, now),
            None => return (None, None),
        };
        let turn = &mut self.open[i];
        let ordinal = Some(turn.ordinal);
        if turn.response.is_none() {
            turn.response = s.response;
        }
        turn.traffic.response_bytes += len;
        turn.first_byte.get_or_insert(now);
        if s.output {
            turn.timing.output(now);
        }
        turn.interrupted |= s.interrupted;
        if !s.end {
            return (ordinal, None);
        }
        let outcome = if s.error {
            Outcome::Failed
        } else if turn.interrupted {
            Outcome::Cancelled
        } else {
            Outcome::Succeeded
        };
        (
            ordinal,
            Some(self.open.remove(i).finish(parent, now, outcome)),
        )
    }

    pub fn finish(self, parent: &Record, now: i64, failed: bool) -> impl Iterator<Item = Record> {
        let outcome = if failed {
            Outcome::Failed
        } else {
            Outcome::Cancelled
        };
        self.open
            .into_iter()
            .map(move |t| t.finish(parent, now, outcome))
    }
}
