use crate::{
    transform::{
        Converted, Report, TransformError,
        identity::{IdentityFlow, TargetIdPolicy},
    },
    wire::{DeclaredFields, gemini as g, openai::responses as r},
};

pub fn gemini_to_responses_request(
    input: g::GenerateContentRequestBody,
    target_model: impl Into<String>,
    flow: &mut IdentityFlow,
    policy: &TargetIdPolicy,
) -> Result<Converted<r::GenerateContentRequestBody>, TransformError> {
    let model = target_model.into();

    let input = input.into_declared();
    let mut ids = flow.clone();
    let mut report = Report::default();
    let mut out = r::GenerateContentRequestBody::builder().build();
    super::config::to_responses(&input, &mut out, &mut report)?;
    out.model = Some(model.clone());
    let validated = input
        .tool_config
        .as_ref()
        .and_then(|v| v.function_calling_config.as_ref())
        .and_then(|v| v.mode.as_ref())
        == Some(&g::FunctionCallingMode::Validated);
    out.tools = input
        .tools
        .map(|tools| super::tools::to_responses(tools, validated, &mut report))
        .map(crate::transform::optional)
        .transpose()?
        .flatten();
    out.tool_choice = input
        .tool_config
        .map(super::tools::choice_to_responses)
        .map(crate::transform::optional)
        .transpose()?
        .flatten()
        .flatten();
    let mut items = super::content::to_responses(input.contents, &mut ids, policy, &mut report)?;
    if let Some(system) = input.system_instruction {
        let mut text = String::new();
        for part in system.parts.unwrap_or_default() {
            text.push_str(part.text.as_deref().unwrap_or(""));
        }
        // Models starting with GPT-6.2 append top-level `instructions` after
        // `input`, past every cache breakpoint; a leading developer message
        // stays cacheable.
        items.insert(
            0,
            r::InputItem::Easy(
                r::EasyInputMessage::builder(
                    r::MessageContent::Text(text),
                    r::MessageRole::Developer,
                )
                .build(),
            ),
        );
    }
    out.input = Some(r::Input::Items(items));
    super::request_images::to_responses(
        input.generation_config.as_ref(),
        &mut out.tools,
        &mut out.tool_choice,
    )?;
    crate::transform::instructions::responses(
        &mut out.input,
        &mut out.instructions,
        &model,
        &mut report,
    );
    *flow = ids;
    crate::transform::generate::openai_controls::target_responses(&mut out, &mut report);
    Ok(Converted { value: out, report })
}

pub fn responses_to_gemini_request(
    input: r::GenerateContentRequestBody,
    target_model: impl Into<String>,
    _context: super::identity::GeminiReplayContext,
) -> Result<Converted<g::GenerateContentRequestBody>, TransformError> {
    let model = target_model.into();

    let mut input = input.into_declared();
    let mut out = g::GenerateContentRequestBody::builder(Vec::new()).build();
    let mut report = Report::default();
    crate::transform::generate::openai_controls::project_request(&mut input, &mut report)?;
    super::super::client_tools::Bindings::for_target(&input, crate::Dialect::Gemini)?
        .lower(&mut input, &mut report)?;
    super::config::to_gemini(&input, &mut out, &mut report)?;
    let mask = super::request_images::to_gemini(
        &mut input.tools,
        &mut input.tool_choice,
        &mut out.generation_config,
        &mut report,
    )?;
    let strict = if let Some(tools) = input.tools {
        let (tools, strict) = super::tools::to_gemini(tools)?;
        out.tools = Some(tools);
        strict
    } else {
        false
    };
    out.tool_config = super::tools::choice_to_gemini(input.tool_choice, strict)?;
    let (contents, mut system) = super::history::to_gemini(input.input, &model, &mut report)?;
    out.contents = contents;
    super::request_images::attach_mask(&mut out.contents, mask)?;
    if let Some(Some(text)) = input.instructions {
        system.insert(0, g::Part::builder().text(text).build());
    }
    if !system.is_empty() {
        out.system_instruction = Some(g::Content::builder().parts(system).build());
    }
    super::super::gemini_controls::for_model(&mut out, &model, &mut report);
    Ok(Converted { value: out, report })
}
