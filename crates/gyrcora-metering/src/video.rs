//! A completed job is a snapshot keyed by the upstream job ID. Polling does
//! not create another video. The owner of the job handles durable deduplication.
use crate::{Meter, Metric::*, Observe, generation::wire_name};
use gyrcora_protocol::{Dialect, gemini::video as google, openai::video::*};
use serde::{Deserialize, Deserializer, de::IgnoredAny};

#[derive(Deserialize)]
struct Video {
    id: Option<String>,
    request_id: Option<String>,
    task_id: Option<String>,
    model: Option<String>,
    status: Option<String>,
    size: Option<String>,
    seconds: Option<Seconds>,
    duration: Option<Seconds>,
    video: Option<Clip>,
}

#[derive(Deserialize)]
struct Clip {
    duration: Option<Seconds>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Seconds {
    Text(String),
    Number(serde_json::Number),
}

impl Seconds {
    fn milliseconds(&self) -> Option<u64> {
        match self {
            Self::Text(n) => milliseconds(n),
            Self::Number(n) => milliseconds(&n.to_string()),
        }
    }
}

/// Of decimal seconds.
pub fn milliseconds(seconds: &str) -> Option<u64> {
    let (whole, part) = seconds.split_once('.').unwrap_or((seconds, ""));
    let part = format!("{part:0<3}");
    let whole: u64 = whole.parse().ok()?;
    let part: u64 = part.get(..3)?.parse().ok()?;
    whole.checked_mul(1000)?.checked_add(part)
}

#[derive(Deserialize)]
struct Operation {
    name: Option<String>,
    done: Option<bool>,
    error: Option<IgnoredAny>,
    response: Option<Response>,
}
#[derive(Deserialize)]
struct Response {
    #[serde(rename = "generateVideoResponse")]
    result: Option<ResultBody>,
}
#[derive(Deserialize)]
struct ResultBody {
    #[serde(rename = "generatedSamples")]
    samples: Option<Vec<Sample>>,
}
#[derive(Deserialize)]
struct Sample {
    video: Option<IgnoredAny>,
}

impl Meter {
    pub(crate) fn video<'de, D: Deserializer<'de>>(&mut self, de: D) -> Result<(), D::Error> {
        if self.operation.dialect() == Dialect::Gemini {
            let op = Operation::deserialize(de)?;
            self.usage.video_job_id = op.name;
            if op.done == Some(true)
                && op.error.is_none()
                && let Some(samples) = op.response.and_then(|r| r.result).and_then(|r| r.samples)
            {
                self.set(
                    Videos,
                    Some(samples.iter().filter(|s| s.video.is_some()).count() as i64),
                );
            }
        } else {
            let v = Video::deserialize(de)?;
            if let Some(id) = v.id.or(v.request_id).or(v.task_id) {
                self.usage.video_job_id = Some(id);
            }
            self.usage.response_model = v.model;
            self.usage.actual_size = v.size;
            let done = matches!(v.status.as_deref(), Some("completed" | "done"));
            let seconds = v.seconds.or(v.duration).or_else(|| v.video?.duration);
            self.video_result(done, seconds.and_then(|s| s.milliseconds()));
        }
        Ok(())
    }

    fn video_result(&mut self, done: bool, milliseconds: Option<u64>) {
        if done {
            self.set(Videos, Some(1));
            if let Some(ms) = milliseconds {
                self.usage.quantities.insert(VideoMilliseconds, ms);
            }
        }
    }
}

impl Observe for NativeVideo {
    fn observe(&self, m: &mut Meter) {
        m.usage.video_job_id = Some(self.id.clone());
        m.model(Some(&self.model));
        m.usage.actual_size = wire_name(&self.size);
        m.video_result(
            self.status == NativeVideoStatus::Completed,
            milliseconds(&self.seconds),
        );
    }
}

impl Observe for google::VideoOperation {
    fn observe(&self, m: &mut Meter) {
        m.usage.video_job_id = self.name.clone();
        if self.done == Some(true)
            && self.error.is_none()
            && let Some(samples) = self
                .response
                .as_ref()
                .and_then(|r| r.generate_video_response.as_ref())
                .and_then(|r| r.generated_samples.as_ref())
        {
            m.set(
                Videos,
                Some(samples.iter().filter(|s| s.video.is_some()).count() as i64),
            );
        }
    }
}
