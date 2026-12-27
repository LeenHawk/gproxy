//! Native directories to what they have in common.
use super::{super::time, Effort, Listing, Model, Result, Window, bare};
use crate::{Applied, family::error};
use gyrcora_protocol::{claude::models as c, gemini::models as g, openai::models as o};

pub(super) fn openai_list(
    body: o::ListModelsResponseBody,
    window: &Window,
    report: &Applied,
) -> Result<Listing> {
    // Codex catalogs use `models` instead of `data`.
    let native = match body.data {
        data if data.is_empty() => body.models.unwrap_or_default(),
        data => data,
    };
    let mut models = native
        .into_iter()
        .map(|model| openai(model, report))
        .collect::<Result<Vec<_>>>()?;
    let more = body.has_more.unwrap_or_else(|| {
        // Most compatible servers ignore the paging parameters and return everything.
        let after = window.after.as_deref();
        if let Some(index) = models.iter().position(|model| Some(&*model.id) == after) {
            models.drain(..=index);
        }
        let limit = window.limit.unwrap_or(models.len());
        let more = models.len() > limit;
        models.truncate(limit);
        more
    });
    let last = body.last_id.flatten();
    let next = last.or_else(|| models.last().map(|model| model.id.clone()));
    Ok(Listing {
        models,
        next: next.filter(|_| more),
    })
}

pub(super) fn openai(model: o::Model, report: &Applied) -> Result<Model> {
    let id = Some(model.id)
        .filter(|id| !id.is_empty())
        .or(model.slug)
        .ok_or_else(|| error("model.id", "the model has no ID"))?;
    if model.model_messages.is_some() || model.supported_parameters.is_some() {
        report.loss("model", "catalog details have no equivalent");
    }
    let efforts: Option<Vec<_>> = model
        .supported_reasoning_levels
        .map(|levels| levels.into_iter().map(|level| level.effort).collect());
    let reasons = |efforts: &Vec<Effort>| efforts.iter().any(|effort| *effort != Effort::None);
    let limit = |tokens: Option<u64>| tokens.and_then(|tokens| i64::try_from(tokens).ok());
    Ok(Model {
        id,
        name: model.display_name,
        description: model.description,
        created: model.created,
        owner: model.owned_by,
        input_limit: limit(model.context_window.or(model.max_context_window)),
        output_limit: limit(model.max_output_tokens),
        thinking: model
            .thinking_supported
            .or_else(|| efforts.as_ref().map(reasons)),
        efforts,
        images: model
            .input_modalities
            .map(|modalities| modalities.iter().any(|modality| modality == "image")),
        methods: model.generation_methods,
        retires: model
            .shutdown_date
            .flatten()
            .as_deref()
            .and_then(time::parse),
        ..Model::default()
    })
}

pub(super) fn claude_list(body: c::ListModelsResponseBody, report: &Applied) -> Listing {
    let models = body.data.into_iter().map(|model| claude(model, report));
    Listing {
        models: models.collect(),
        next: body.last_id.filter(|_| body.has_more),
    }
}

pub(super) fn claude(model: c::ModelInfo, report: &Applied) -> Model {
    report.loss(
        "model",
        "line, lifecycle, fallbacks and most capabilities have no equivalent",
    );
    let mut out = Model {
        id: model.id,
        name: Some(model.display_name),
        // The epoch stands for an unknown date.
        created: time::parse(&model.created_at).filter(|created| *created != 0),
        owner: Some("anthropic".into()),
        input_limit: model.max_input_tokens,
        output_limit: model.max_tokens,
        // Every model of this API serves both.
        methods: Some(vec!["generateContent".into(), "countTokens".into()]),
        retires: model.retires_at.flatten().as_deref().and_then(time::parse),
        ..Model::default()
    };
    if let Some(capabilities) = model.capabilities {
        let effort = capabilities.effort;
        let xhigh = effort.xhigh.is_some_and(|level| level.supported);
        let levels = [
            (Effort::Low, effort.low.supported),
            (Effort::Medium, effort.medium.supported),
            (Effort::High, effort.high.supported),
            (Effort::Xhigh, xhigh),
            (Effort::Max, effort.max.supported),
        ];
        let levels = levels
            .into_iter()
            .filter(|(_, supported)| effort.supported && *supported);
        out.efforts = Some(levels.map(|(level, _)| level).collect());
        out.thinking = Some(capabilities.thinking.supported);
        out.images = Some(capabilities.image_input.supported);
    }
    out
}

pub(super) fn gemini_list(body: g::ListModelsResponseBody, report: &Applied) -> Listing {
    let models = body.models.unwrap_or_default();
    Listing {
        models: models
            .into_iter()
            .map(|model| gemini(model, report))
            .collect(),
        next: body.next_page_token.filter(|token| !token.is_empty()),
    }
}

pub(super) fn gemini(model: g::Model, report: &Applied) -> Model {
    report.loss("model", "version and sampling defaults have no equivalent");
    Model {
        id: bare(&model.name).to_owned(),
        name: model.display_name,
        description: model.description,
        owner: Some("google".into()),
        input_limit: model.input_token_limit,
        output_limit: model.output_token_limit,
        thinking: model.thinking,
        methods: model.supported_generation_methods,
        base: model.base_model_id,
        version: model.version,
        ..Model::default()
    }
}
