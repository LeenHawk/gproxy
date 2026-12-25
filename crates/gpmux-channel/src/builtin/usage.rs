//! Read vendor counters beside the standard usage. Never rewrite a user's
//! response or count a manufacturer's reported price as another token quantity.
use super::{Provider, operations};
use gpmux_metering::{Metric, Part, Supplement, Usage};
use gpmux_protocol::Operation;
use gproxy_channel::channel::{NormalizedUsage, UsageSource};
use http::HeaderMap;
use serde_json::Value;
use std::sync::Arc;

impl Provider {
    pub fn usage_supplement(self: &Arc<Self>) -> Option<Arc<dyn Supplement>> {
        self.channel
            .usage_extras()
            .map(|_| self.clone() as Arc<dyn Supplement>)
    }
}

impl Supplement for Provider {
    fn read(
        &self,
        operation: Operation,
        part: Part,
        headers: &HeaderMap,
        root: &Value,
        usage: &mut Usage,
    ) {
        let Some(key) = operations::key(operation, matches!(part, Part::Event)) else {
            return;
        };
        let Some(reader) = self.channel.usage_extras() else {
            return;
        };
        let mut extra = NormalizedUsage::default();
        let counts = &mut usage.quantities;
        let input = counts.get(&Metric::InputTokens).copied();
        extra.tokens.input_tokens = input;
        extra.tokens.output_tokens = counts.get(&Metric::OutputTokens).copied();
        reader.read(
            UsageSource {
                operation: key,
                headers,
                root,
            },
            &mut extra,
        );
        if let (Some(hit), Some(total)) = (extra.tokens.cached_input_tokens, input)
            && !counts.contains_key(&Metric::CacheReadTokens)
            && hit <= total
        {
            counts.insert(Metric::CacheReadTokens, hit);
            counts.insert(Metric::InputTokens, total - hit);
        }
        if let Some(n) = extra.tokens.input_tokens {
            counts.entry(Metric::InputTokens).or_insert(n);
        }
        if let Some(n) = extra.tokens.output_tokens {
            counts.entry(Metric::OutputTokens).or_insert(n);
        }
        if usage.actual_service_tier.is_none() {
            usage.actual_service_tier = extra.actual_service_tier;
        }
        if let Some(model) = extra.dimensions.get("actual_model") {
            usage.response_model = Some(model.clone());
        }
        if let Some(size) = extra.dimensions.get("size") {
            usage
                .actual_size
                .get_or_insert_with(|| size.replace('*', "x"));
        }
        for (name, amount) in extra.metrics {
            let value = amount.to_string();
            if name == "cache_creation_tokens"
                && let Ok(n) = value.parse()
            {
                counts.entry(Metric::CacheWriteTokens).or_insert(n);
            } else {
                usage.reported.insert(name, value);
            }
        }
        usage.reported.extend(extra.dimensions);
    }
}
