use super::{Effort, MediaKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub owner: Option<String>,
    pub created_at: Option<i64>,
    pub context_tokens: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub inputs: Option<Vec<MediaKind>>,
    pub efforts: Option<Vec<Effort>>,
}
