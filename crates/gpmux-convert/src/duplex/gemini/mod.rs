//! A Gemini Live client on an OpenAI Realtime upstream.
//!
//! Realtime starts a response only on request and refuses a second one. New
//! content therefore cancels the active response, and the next request waits
//! until it is over. Gemini has no error message, so an invalid or refused
//! event closes the connection with its reason.
mod client;
mod server;
mod setup;

use super::{
    Models,
    link::Output,
    pcm::{Format, PCM_24K, Transcoder},
};
use crate::{ConversionError, family::id};
use serde_json::{Value, json};
use setup::Settings;
use std::collections::BTreeSet;
use web_time::Instant;

/// Prefixes of the event IDs that tell later errors apart.
const CREATE: &str = "create_";
const CANCEL: &str = "cancel_";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reply {
    Idle,
    /// `response.create` was sent.
    Requested,
    Active,
}

pub(super) struct Session {
    models: Models,
    /// None before the client's setup.
    settings: Option<Settings>,
    configured: bool,

    uplink: Option<Transcoder>,
    /// Samples since the current message began, as the upstream gets them.
    pending: u64,
    /// Between activityStart and activityEnd.
    activity: bool,
    /// The upstream hears speech.
    speaking: bool,

    reply: Reply,
    /// The client was told that the current response is interrupted.
    interrupted: bool,
    /// Calls that Gemini clients answer before the turn goes on.
    calls: BTreeSet<String>,
    /// When the audio sent so far has been played. Realtime generates faster
    /// than speech, so an interruption can come after the response.
    playback: Option<Instant>,
    /// The input item whose transcript arrives in pieces.
    transcribed: Option<String>,
}

impl Session {
    pub fn new(models: Models) -> Self {
        Self {
            models,
            settings: None,
            configured: false,
            uplink: None,
            pending: 0,
            activity: false,
            speaking: false,
            reply: Reply::Idle,
            interrupted: false,
            calls: BTreeSet::new(),
            playback: None,
            transcribed: None,
        }
    }

    fn request_response(&self, out: &mut Output) {
        out.send_permitted(json!({ "type": "response.create", "event_id": id(CREATE) }));
    }

    fn cancel_response(&self, out: &mut Output) {
        if self.reply != Reply::Idle {
            out.send(json!({ "type": "response.cancel", "event_id": id(CANCEL) }));
        }
    }

    fn create_item(out: &mut Output, item: Value) {
        out.send(json!({ "type": "conversation.item.create", "item": item }));
    }

    fn convert_audio(&mut self, from: Format, data: String) -> Result<String, ConversionError> {
        let uplink = match &mut self.uplink {
            Some(uplink) if uplink.source() == from => uplink,
            uplink => uplink.insert(Transcoder::new(from, PCM_24K)?),
        };
        uplink.convert(data)
    }
}

impl super::link::Session for Session {
    fn client(&mut self, event: &[u8], out: &mut Output) -> Result<(), ConversionError> {
        if let Err(error) = self.receive(event, out) {
            out.close(1007, &format!("{}: {}", error.field, error.reason));
        }
        Ok(())
    }

    fn server(&mut self, event: &[u8], out: &mut Output) -> Result<(), ConversionError> {
        self.deliver(event, out)
    }

    fn permit(&mut self) -> bool {
        let idle = self.reply == Reply::Idle;
        if idle {
            self.reply = Reply::Requested;
        }
        idle
    }
}
