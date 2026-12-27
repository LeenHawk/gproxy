//! Client directories. A required value the upstream does not know gets the neutral
//! value of the client's protocol, and the report says so.
use super::{super::time, Listing, Model};
use crate::Applied;
use gyrcora_protocol::{Rest, claude::models as c, gemini::models as g, openai::models as o};

pub(super) fn openai_list(
    listing: Listing,
    paged: bool,
    report: &Applied,
) -> o::ListModelsResponseBody {
    let paged = paged || listing.next.is_some();
    let ids = listing.models.first().zip(listing.models.last());
    let (first, last) = ids
        .map(|(first, last)| (first.id.clone(), last.id.clone()))
        .unzip();
    let models = listing.models.into_iter();
    o::ListModelsResponseBody {
        data: models.map(|model| openai(model, report)).collect(),
        object: o::ListObject::List,
        first_id: paged.then_some(first),
        has_more: paged.then_some(listing.next.is_some()),
        // The next request repeats this ID as its cursor.
        last_id: paged.then_some(listing.next.or(last)),
        ..
    }
}

pub(super) fn openai(model: Model, report: &Applied) -> o::Model {
    if model.created.is_none() {
        report.defaulted("model.created", "the upstream does not date its models");
    }
    let limit = |tokens: Option<i64>| tokens.and_then(|tokens| u64::try_from(tokens).ok());
    let mut out = o::Model {
        id: model.id,
        created: Some(model.created.unwrap_or(0)),
        object: Some(o::ModelObject::Model),
        owned_by: model.owner,
        display_name: model.name,
        description: model.description,
        context_window: limit(model.input_limit),
        max_output_tokens: limit(model.output_limit),
        thinking_supported: model.thinking,
        generation_methods: model.methods,
        ..
    };
    out.shutdown_date = model.retires.map(|date| Some(time::date(date)));
    out.input_modalities = model.images.map(|images| {
        let image = images.then(|| "image".to_owned());
        ["text".to_owned()].into_iter().chain(image).collect()
    });
    out.supported_reasoning_levels = model.efforts.map(|efforts| {
        let level = |effort| o::ModelReasoningLevel {
            effort,
            description: String::new(),
        };
        efforts.into_iter().map(level).collect()
    });
    out
}

pub(super) fn claude_list(listing: Listing, report: &Applied) -> c::ListModelsResponseBody {
    let first_id = listing.models.first().map(|model| model.id.clone());
    let last_id = listing.models.last().map(|model| model.id.clone());
    let models = listing.models.into_iter();
    c::ListModelsResponseBody {
        data: models.map(|model| claude(model, report)).collect(),
        first_id,
        has_more: listing.next.is_some(),
        // The next request repeats this ID as its cursor.
        last_id: listing.next.or(last_id),
        rest: Rest::new(),
    }
}

pub(super) fn claude(model: Model, report: &Applied) -> c::ModelInfo {
    if model.created.is_none() {
        report.defaulted("model.created_at", "the epoch stands for an unknown date");
    }
    // Partial knowledge cannot fill the object without denying the other capabilities.
    report.loss(
        "model.capabilities",
        "the upstream reports only a part of them",
    );
    c::ModelInfo {
        display_name: model.name.unwrap_or_else(|| model.id.clone()),
        id: model.id,
        allowed_fallback_models: None,
        capabilities: None,
        created_at: time::timestamp(model.created.unwrap_or(0)),
        max_input_tokens: model.input_limit,
        max_tokens: model.output_limit,
        retires_at: model.retires.map(|date| Some(time::timestamp(date))),
        type_: c::ModelType::Model,
        ..
    }
}

pub(super) fn gemini_list(listing: Listing, report: &Applied) -> g::ListModelsResponseBody {
    let models = listing.models.into_iter();
    g::ListModelsResponseBody {
        models: Some(models.map(|model| gemini(model, report)).collect()),
        next_page_token: listing.next,
        rest: Rest::new(),
    }
}

pub(super) fn gemini(model: Model, report: &Applied) -> g::Model {
    if model.version.is_empty() {
        report.loss("model.version", "the upstream does not version its models");
    }
    g::Model {
        name: format!("models/{}", model.id),
        base_model_id: model.base,
        version: model.version,
        display_name: model.name,
        description: model.description,
        input_token_limit: model.input_limit,
        output_token_limit: model.output_limit,
        supported_generation_methods: model.methods,
        thinking: model.thinking,
        ..
    }
}
