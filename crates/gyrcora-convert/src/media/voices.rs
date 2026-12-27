//! Custom voices designed from a prompt. Replicating a recording cannot be
//! converted: OpenAI takes the ID of a consent it has recorded earlier, Gemini
//! takes the recording of the consent itself.
use super::{Result, form, report_unknown, time};
use crate::{
    Applied, Reply,
    family::{collect, error, json_request, json_response, parse},
    state::Turn,
};
use gyrcora_protocol::{
    Dialect::Gemini, Operation, gemini::voices as g, openai::voices as o, transport::Request,
};

pub(super) async fn create(
    source: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply)> {
    if source.dialect() == Gemini {
        gemini_to_openai(source, request, turn)
    } else {
        openai_to_gemini(source, request, turn)
    }
}

fn openai_to_gemini(source: Operation, request: Request, turn: Turn) -> Result<(Request, Reply)> {
    if form::is_multipart(&request) {
        let reason = "Gemini needs the recording of the consent, not its OpenAI ID";
        return Err(error("consent", reason));
    }
    let report = &turn.applied;
    let body: o::CreatePromptVoiceRequestBody = parse(&request.body)?;
    report_unknown(&body.rest, report);
    if body.script_hint.is_some() {
        report.loss("script_hint", "Gemini writes the sample text itself");
    }
    let prompt = body.prompt.clone();
    let name = body.name.clone();
    let input = g::CreateVoiceRequestBody {
        // An OpenAI voice is always stored. Others have no ID.
        store: Some(true),
        voice: voice(body.name, body.prompt, turn.model.clone()),
        ..
    };
    let request = json_request("/v1beta/voices", &input)?;
    let reply = Reply::new(source, move |response| async move {
        let response = collect(response, turn.limit).await?;
        let voice: g::Voice = parse(&response.body)?;
        let report = &turn.applied;
        report_unknown(&voice.rest, report);
        report.defaulted("created_at", "Gemini does not state the creation time");
        if voice.expire_time.is_some() {
            report.loss("expire_time", "OpenAI voices do not state an expiry");
        }
        if voice.sample_audio.is_some() {
            report.loss("sample_audio", "OpenAI does not return a sample");
        }
        if voice.usage.is_some() {
            report.loss("usage", "OpenAI voices do not state their usage");
        }
        let body = o::Voice {
            id: voice.id.ok_or_else(|| error("id", "the voice has no ID"))?,
            created_at: time::now().unsigned_abs(),
            name: voice.display_name.unwrap_or(name),
            object: "audio.voice".into(),
            type_: o::VoiceSource::Prompt,
            prompt: Some(prompt),
            ..
        };
        json_response(response, &body)
    });
    Ok((request, reply))
}

fn gemini_to_openai(source: Operation, request: Request, turn: Turn) -> Result<(Request, Reply)> {
    let report = &turn.applied;
    let body: g::CreateVoiceRequestBody = parse(&request.body)?;
    report_unknown(&body.rest, report);
    report_unknown(&body.voice.rest, report);
    if body.store == Some(false) {
        return Err(error("store", "OpenAI stores every voice"));
    }
    if body.voice.type_ != g::VoiceType::Prompted {
        let reason = "OpenAI needs the ID of a recorded consent, not its recording";
        return Err(error("voice.type", reason));
    }
    descriptors(&body.voice, report);
    let prompted = body.voice.prompted;
    let prompted = prompted.ok_or_else(|| error("voice.prompted", "missing prompt"))?;
    report_unknown(&prompted.rest, report);
    if prompted.base_voice.is_some() {
        let reason = "OpenAI cannot change an existing voice";
        return Err(error("voice.prompted.base_voice", reason));
    }
    let name = body.voice.display_name.unwrap_or_else(|| {
        report.defaulted("voice.display_name", "OpenAI requires a name");
        "Custom voice".into()
    });
    let prompt = prompted.input.clone();
    let input = o::CreatePromptVoiceRequestBody {
        type_: o::PromptVoiceType::Prompt,
        name,
        prompt: prompted.input,
        model: turn.model.clone(),
        ..
    };
    let request = json_request("/v1/audio/voices", &input)?;
    let reply = Reply::new(source, move |response| async move {
        let response = collect(response, turn.limit).await?;
        let created: o::Voice = parse(&response.body)?;
        report_unknown(&created.rest, &turn.applied);
        let model = turn.client_model.or(turn.model);
        let body = g::Voice {
            id: Some(created.id),
            ..voice(created.name, created.prompt.unwrap_or(prompt), model)
        };
        json_response(response, &body)
    });
    Ok((request, reply))
}

fn voice(name: String, prompt: String, model: Option<String>) -> g::Voice {
    g::Voice {
        type_: g::VoiceType::Prompted,
        display_name: Some(name),
        prompted: Some(g::PromptedVoice { input: prompt, .. }),
        model,
        ..
    }
}

fn descriptors(voice: &g::Voice, report: &Applied) {
    let described = [
        &voice.accent,
        &voice.context,
        &voice.description,
        &voice.gender,
        &voice.language_code,
        &voice.persona,
        &voice.region_code,
    ];
    if voice.pitch.is_some() || described.into_iter().any(Option::is_some) {
        report.loss("voice", "OpenAI describes a voice only by its prompt");
    }
}
