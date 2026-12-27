//! Reverse mappings own only the state of this exchange.
use crate::{
    ConversionError,
    generation::{self, CandidateJob},
};
use futures_util::future::BoxFuture;
use gyrcora_protocol::{Operation, transport::Response};
use std::future::Future;

type Mapping =
    Box<dyn FnOnce(Response) -> BoxFuture<'static, Result<Response, ConversionError>> + Send>;

pub enum Reply {
    Generation(Box<generation::Reply>),
    Operation { source: Operation, map: Mapping },
}

impl Reply {
    pub(crate) fn new<F>(
        source: Operation,
        map: impl FnOnce(Response) -> F + Send + 'static,
    ) -> Self
    where
        F: Future<Output = Result<Response, ConversionError>> + Send + 'static,
    {
        Self::Operation {
            source,
            map: Box::new(move |reply| Box::pin(map(reply))),
        }
    }

    pub fn calls(&self) -> u32 {
        match self {
            Self::Generation(reply) => reply.calls(),
            Self::Operation { .. } => 1,
        }
    }

    pub async fn translate(self, response: Response) -> Result<Response, ConversionError> {
        match self {
            Self::Generation(reply) => reply.translate(response).await,
            Self::Operation { source, map } => {
                if response.status.is_success() {
                    map(response).await
                } else {
                    Ok(generation::failure(source.dialect(), response))
                }
            }
        }
    }

    pub async fn translate_many(
        self,
        jobs: impl Iterator<Item = CandidateJob> + Send + 'static,
        width: usize,
    ) -> Result<Response, ConversionError> {
        match self {
            Self::Generation(reply) => reply.translate_many(jobs, width).await,
            Self::Operation { .. } => Err(generation::error(
                "candidates",
                "operation has a single reply",
            )),
        }
    }
}

impl From<generation::Reply> for Reply {
    fn from(reply: generation::Reply) -> Self {
        Self::Generation(Box::new(reply))
    }
}
