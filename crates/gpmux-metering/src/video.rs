//! A completed job is a snapshot keyed by the upstream job ID. Polling does
//! not create another video. The owner of the job handles durable deduplication.
use crate::{Meter, Metric::*, Observe, generation::wire_name};
use gpmux_protocol::{Dialect, gemini::video as google, openai::video::*};
use serde::{Deserialize, Deserializer, de::IgnoredAny};

#[derive(Deserialize)]
struct Video {
    id: String,
    model: Option<String>,
    status: NativeVideoStatus,
    size: Option<String>,
    seconds: Option<String>,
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
            self.usage.video_job_id = Some(v.id);
            self.usage.response_model = v.model;
            self.usage.actual_size = v.size;
            self.video_result(v.status, v.seconds.as_deref());
        }
        Ok(())
    }

    fn video_result(&mut self, status: NativeVideoStatus, seconds: Option<&str>) {
        if status == NativeVideoStatus::Completed {
            self.set(Videos, Some(1));
            if let Some(ms) = seconds
                .and_then(|v| v.parse::<u64>().ok())
                .and_then(|n| n.checked_mul(1000))
            {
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
        m.video_result(self.status, Some(&self.seconds));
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
