//! How a provider serves each client operation. Keys come from
//! [`crate::standard::operation_key`].
use serde::{Deserialize, Serialize};

/// Applies to the operation the client calls. Without one the provider uses
/// its native operation, or else the converter's preferred target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum OperationRoute {
    Native,
    Disabled,
    /// The gateway answers. It can count tokens and list its models.
    Local,
    /// The key of the native operation to send instead.
    Convert(String),
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct OperationRouteRow {
    pub key: String,
    pub operation: String,
    pub dialect: String,
    pub transport: String,
    pub stream: bool,
    /// The gateway answers. This is the default of model lists, and of token
    /// counts that the provider has no operation for.
    pub local: bool,
    /// Whether the gateway answers without a route of its own.
    pub default_local: bool,
    /// The provider can serve the operation without a conversion.
    pub native: bool,
    /// Keys accepted by `convert`.
    pub targets: Vec<String>,
    /// Used without a route of its own.
    pub default_route: OperationRoute,
    /// `disabled` also if the configured route has no upstream for the model.
    pub effective: OperationRoute,
}
