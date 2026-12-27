//! Embeddings between OpenAI and Gemini. One client request can need several upstream
//! calls. All but the last are sent ahead, and the vectors keep the client's order.
use super::{GEMINI_BATCH, Result, bare, exchange, native_model, unknown};
use crate::{
    Applied, Context, Reply,
    family::{collect, error, json_request, json_response, parse, segment},
    state::Turn,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use gyrcora_protocol::{
    Dialect, Operation, OperationKind, Rest,
    gemini::{Content, Part, embeddings as g},
    openai::embeddings as o,
    transport::{Request, Response},
};
use serde_json::Number;

/// The most inputs Gemini accepts in a batch.
const BATCH: usize = 100;

/// One upstream call and the client positions of its inputs.
struct Call {
    request: Request,
    at: Vec<usize>,
}

type Vector = Vec<Number>;

struct Vectors {
    slots: Vec<Vector>,
    tokens: Option<i64>,
}

pub(super) async fn prepare<C: Context>(
    cx: &mut C,
    source: Operation,
    target: Operation,
    request: Request,
) -> Result<(Request, Reply), C::Error> {
    let turn = cx.turn();
    let (mut calls, form) = match (source.dialect(), source.kind()) {
        (Dialect::OpenAi, _) => from_openai(target, &request, &turn)?,
        (_, OperationKind::BatchEmbedContents) => {
            let body: g::BatchEmbedContentsRequestBody = parse(&request.body)?;
            (from_gemini(body.requests, &turn)?, Form::Batch)
        }
        _ => {
            let body: g::EmbedContentRequestBody = parse(&request.body)?;
            let single = g::BatchEmbedContentRequest {
                model: requested(&request.path),
                content: body.content,
                task_type: body.task_type,
                title: body.title,
                output_dimensionality: body.output_dimensionality,
                embed_content_config: body.embed_content_config,
                rest: body.rest,
            };
            (from_gemini(vec![single], &turn)?, Form::Single)
        }
    };
    let last = calls
        .pop()
        .ok_or_else(|| error("input", "at least one input is required"))?;
    let count = last.at.len() + calls.iter().map(|call| call.at.len()).sum::<usize>();
    let mut vectors = Vectors {
        slots: vec![Vec::new(); count],
        tokens: Some(0),
    };
    for call in calls {
        let response = exchange(cx, "embedding", target, call.request).await?;
        let response = collect(response, turn.limit).await?;
        vectors.add(target, &call.at, &response)?;
    }
    let at = last.at;
    let reply = Reply::new(source, move |response| async move {
        let response = collect(response, turn.limit).await?;
        vectors.add(target, &at, &response)?;
        form.write(response, vectors, &turn.applied)
    });
    Ok((last.request, reply))
}

fn from_openai(target: Operation, request: &Request, turn: &Turn) -> Result<(Vec<Call>, Form)> {
    let body: o::CreateEmbeddingRequestBody = parse(&request.body)?;
    let report = &turn.applied;
    let texts = match body.input {
        o::EmbeddingInput::Text(text) => vec![text],
        o::EmbeddingInput::Texts(texts) => texts,
        o::EmbeddingInput::Tokens(_) | o::EmbeddingInput::TokenArrays(_) => {
            return Err(error(
                "input",
                "token IDs belong to a vocabulary the target does not have",
            ));
        }
    };
    if body.user.is_some() {
        report.ignored("user", "does not affect the vectors");
    }
    unknown(&body.rest, report);
    let model = native_model(turn, Some(body.model.clone()))?;
    let model = bare(&model);
    let batch = target == GEMINI_BATCH;
    let path = |action| format!("/v1beta/models/{}:{action}", segment(model));
    let mut calls = Vec::new();
    let mut next = 0;
    for texts in texts.chunks(if batch { BATCH } else { 1 }) {
        let mut contents = texts.iter().map(|text| Content {
            parts: Some(vec![Part {
                text: Some(text.clone()),
                ..
            }]),
            ..
        });
        let request = if batch {
            let requests = contents.map(|content| g::BatchEmbedContentRequest {
                model: format!("models/{model}"),
                content,
                output_dimensionality: body.dimensions,
                ..
            });
            let requests = g::BatchEmbedContentsRequestBody {
                requests: requests.collect(),
                rest: Rest::new(),
            };
            json_request(path("batchEmbedContents"), &requests)?
        } else {
            let single = g::EmbedContentRequestBody {
                content: contents.next().unwrap_or(Content { .. }),
                output_dimensionality: body.dimensions,
                ..
            };
            json_request(path("embedContent"), &single)?
        };
        calls.push(Call {
            request,
            at: (next..next + texts.len()).collect(),
        });
        next += texts.len();
    }
    let form = Form::OpenAi {
        model: turn.client_model.clone().unwrap_or(body.model),
        base64: body.encoding_format == Some(o::EmbeddingEncodingFormat::Base64),
    };
    Ok((calls, form))
}

/// OpenAI has one vector size per request, so each size needs a call of its own.
fn from_gemini(requests: Vec<g::BatchEmbedContentRequest>, turn: &Turn) -> Result<Vec<Call>> {
    struct Group {
        dimensions: Option<i64>,
        texts: Vec<String>,
        at: Vec<usize>,
    }
    let report = &turn.applied;
    let named = requests.first().map(|request| request.model.clone());
    if requests
        .iter()
        .any(|request| Some(&request.model) != named.as_ref())
    {
        return Err(error("requests.model", "a batch has a single model"));
    }
    let named = named.map(|model| bare(&model).to_owned());
    let model = native_model(turn, named)?;
    let mut groups: Vec<Group> = Vec::new();
    for (index, request) in requests.into_iter().enumerate() {
        let mut dimensions = request.output_dimensionality;
        let mut purpose = request.task_type.is_some() || request.title.is_some();
        if let Some(config) = request.embed_content_config {
            dimensions = dimensions.or(config.output_dimensionality);
            purpose |= config.task_type.is_some() || config.title.is_some();
            if config.document_ocr.is_some()
                || config.audio_track_extraction.is_some()
                || config.auto_truncate.is_some()
            {
                report.loss("embedContentConfig", "the target only embeds whole texts");
            }
        }
        if purpose {
            report.loss("taskType", "the target has one kind of vector");
        }
        unknown(&request.rest, report);
        let text = text(request.content)?;
        let group = match groups
            .iter_mut()
            .find(|group| group.dimensions == dimensions)
        {
            Some(group) => group,
            None => groups.push_mut(Group {
                dimensions,
                texts: Vec::new(),
                at: Vec::new(),
            }),
        };
        group.texts.push(text);
        group.at.push(index);
    }
    let call = |group: Group| {
        let body = o::CreateEmbeddingRequestBody {
            input: o::EmbeddingInput::Texts(group.texts),
            model: model.clone(),
            dimensions: group.dimensions,
            ..
        };
        Ok(Call {
            request: json_request("/v1/embeddings", &body)?,
            at: group.at,
        })
    };
    groups.into_iter().map(call).collect()
}

/// A vector of only the text would silently stand for the media as well.
fn text(content: Content) -> Result<String> {
    let mut text = String::new();
    for part in content.parts.unwrap_or_default() {
        match part.text {
            Some(part) => text.push_str(&part),
            None => return Err(error("content.parts", "the target only embeds text")),
        }
    }
    if text.is_empty() {
        return Err(error("content.parts", "there is no text to embed"));
    }
    Ok(text)
}

fn requested(path: &str) -> String {
    let id = path.rsplit_once("/models/").map_or("", |(_, id)| id);
    let id = id.rsplit_once(':').map_or(id, |(id, _)| id);
    percent_encoding::percent_decode_str(id)
        .decode_utf8_lossy()
        .into_owned()
}

impl Vectors {
    fn add(&mut self, target: Operation, at: &[usize], response: &Response) -> Result<()> {
        let (vectors, tokens) = if target.dialect() == Dialect::OpenAi {
            let mut body: o::CreateEmbeddingResponseBody = parse(&response.body)?;
            body.data.sort_by_key(|item| item.index);
            let vectors = body.data.into_iter().map(|item| match item.embedding {
                o::EmbeddingVector::Floats(values) => Ok(values),
                o::EmbeddingVector::Base64(data) => from_base64(&data),
            });
            (
                vectors.collect::<Result<Vec<_>>>()?,
                Some(body.usage.prompt_tokens),
            )
        } else if target == GEMINI_BATCH {
            let body: g::BatchEmbedContentsResponseBody = parse(&response.body)?;
            (
                values(body.embeddings.unwrap_or_default()),
                used(body.usage_metadata),
            )
        } else {
            let body: g::EmbedContentResponseBody = parse(&response.body)?;
            (values(body.embedding), used(body.usage_metadata))
        };
        if vectors.len() != at.len() || vectors.iter().any(Vec::is_empty) {
            return Err(error(
                "embeddings",
                "the upstream did not return a vector for every input",
            ));
        }
        for (index, vector) in at.iter().zip(vectors) {
            self.slots[*index] = vector;
        }
        self.tokens = self.tokens.zip(tokens).map(|(all, tokens)| all + tokens);
        Ok(())
    }
}

fn values(embeddings: impl IntoIterator<Item = g::ContentEmbedding>) -> Vec<Vector> {
    let embeddings = embeddings.into_iter();
    embeddings
        .map(|embedding| embedding.values.unwrap_or_default())
        .collect()
}

fn used(usage: Option<g::EmbeddingUsageMetadata>) -> Option<i64> {
    usage?.prompt_token_count
}

/// The shape of the client's reply.
enum Form {
    OpenAi { model: String, base64: bool },
    Single,
    Batch,
}

impl Form {
    fn write(self, response: Response, vectors: Vectors, report: &Applied) -> Result<Response> {
        let embedding = |values: Vector| g::ContentEmbedding {
            shape: Some(vec![values.len() as i64]),
            values: Some(values),
            rest: Rest::new(),
        };
        let usage = vectors.tokens.map(|tokens| g::EmbeddingUsageMetadata {
            prompt_token_count: Some(tokens),
            ..
        });
        let mut slots = vectors.slots.into_iter();
        match self {
            Self::Single => json_response(
                response,
                &g::EmbedContentResponseBody {
                    embedding: slots.next().map(embedding),
                    usage_metadata: usage,
                    rest: Rest::new(),
                },
            ),
            Self::Batch => json_response(
                response,
                &g::BatchEmbedContentsResponseBody {
                    embeddings: Some(slots.map(embedding).collect()),
                    usage_metadata: usage,
                    rest: Rest::new(),
                },
            ),
            Self::OpenAi { model, base64 } => {
                let item = |(index, values): (usize, Vector)| {
                    Ok(o::OpenAiEmbedding {
                        embedding: match base64 {
                            true => o::EmbeddingVector::Base64(to_base64(&values)?),
                            false => o::EmbeddingVector::Floats(values),
                        },
                        index: index as i64,
                        object_: o::EmbeddingObject::Embedding,
                        rest: Rest::new(),
                    })
                };
                if vectors.tokens.is_none() {
                    report.defaulted("usage", "the upstream did not report any, shown as zero");
                }
                let tokens = vectors.tokens.unwrap_or(0);
                let body = o::CreateEmbeddingResponseBody {
                    data: slots.enumerate().map(item).collect::<Result<_>>()?,
                    model,
                    object_: o::EmbeddingListObject::List,
                    usage: o::EmbeddingUsage {
                        prompt_tokens: tokens,
                        total_tokens: tokens,
                        rest: Rest::new(),
                    },
                    rest: Rest::new(),
                };
                json_response(response, &body)
            }
        }
    }
}

/// OpenAI packs a vector as little-endian 32-bit floats.
fn from_base64(data: &str) -> Result<Vector> {
    let invalid = || error("embedding", "invalid base64 vector");
    let bytes = STANDARD.decode(data).map_err(|_| invalid())?;
    let (values, rest) = bytes.as_chunks::<4>();
    if !rest.is_empty() {
        return Err(invalid());
    }
    let number = |bytes: &[u8; 4]| Number::from_f64(f32::from_le_bytes(*bytes).into());
    let values: Option<Vector> = values.iter().map(number).collect();
    values.ok_or_else(invalid)
}

fn to_base64(values: &[Number]) -> Result<String> {
    let mut bytes = Vec::with_capacity(values.len() * 4);
    for value in values {
        let value = value.as_f64().map(|value| value as f32);
        let value = value
            .filter(|value| value.is_finite())
            .ok_or_else(|| error("embedding", "the vector has a value out of range"))?;
        bytes.extend(value.to_le_bytes());
    }
    Ok(STANDARD.encode(bytes))
}
