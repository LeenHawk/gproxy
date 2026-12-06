//! Serializable shapes the management, login and query families exchange.
//!
//! Every id is a `String` and every timestamp is Unix milliseconds, so a DTO
//! reads the same from Rust, from the console and from a `ts-rs` declaration.
//! Decimal amounts travel as decimal strings for the same reason: a price or a
//! budget must survive a JavaScript `Number` unchanged.
//!
//! Three shapes per family, deliberately distinct. `…Dto` is what a read
//! returns; `…Write` is a whole new row, so its required fields are required;
//! `…Patch` changes some columns of an existing row, so every field is
//! optional. A nullable column's patch field is `Option<Option<T>>`: absent
//! leaves the column alone, `null` clears it.
//!
//! No DTO ever carries `credentials.secret`. A credential reports whether it
//! has one; reading it back is a separate, auditable operation.

mod catalog;
mod common;
mod connectivity;
mod control;
mod endpoints;
mod login;
mod logs;
mod pricing;
mod profiles;
mod quota;
mod rewrite;
mod routing;
mod settings;
mod transfer;
mod usage;

/// The `ts-rs` declarations, and the check that the export list still covers
/// every `pub use` below. Tests only, and only where a filesystem exists.
#[cfg(all(test, feature = "ts"))]
mod export;

/// The channel catalogue, defined in `gproxy-channel` and re-exported here so
/// that everything a management call returns is one import and one TypeScript
/// export away. `manage().catalog().channels()` answers with these, and a
/// console renders a provider form from them.
pub use gproxy_channel::{ChannelCapabilities, ChannelDescriptor};
pub use gproxy_upstream::{ConfigKey, ConfigKeyKind, LoginMode, LoginVariant};

pub use catalog::{
    ApplyDefaultPricesReportDto, ApplyDefaultPricesRequest, ApplyRulePreset, CatalogProviderDto,
    DefaultModelCatalogDto, DefaultModelCatalogSourceDto, DefaultModelDto,
    DefaultModelPriceRateDto, DefaultModelPricingDto, DefaultModelTierDto, RulePresetCategory,
    RulePresetDto, TlsPresetDto,
};
pub use common::{BatchItem, BatchPatch, ListQuery, Page, double_option};
pub use connectivity::{
    ConnectivityProbeDto, ConnectivityResultDto, ConnectivityScope, ConnectivityTest,
    DiscoveredModelDto, ModelTest, ModelTestResultDto,
};
pub use control::{
    CredentialDto, CredentialPatch, CredentialSummaryDto, CredentialWrite, ModelDto, ModelPatch,
    ModelWrite, ProviderDto, ProviderModelDto, ProviderModelPatch, ProviderModelWrite,
    ProviderPatch, ProviderWrite,
};
pub use endpoints::{
    OperationEndpointDto, OperationEndpointPatch, OperationEndpointWrite, OperationRoutingDto,
    OperationRuleDto, OperationRulePatch, OperationRuleWrite, RoutingMappingDto,
    RoutingMappingWrite, RoutingTargetDto,
};
pub use login::{
    AuthCodeComplete, AuthCodeStart, AuthCodeStarted, CredentialCreated, CredentialOwner,
    DevicePollOutcome, DeviceStart, DeviceStarted,
};
pub use logs::{
    CaptureDetailDto, CaptureEventDto, CaptureRecordDto, HistoryDelete, HistoryDeleted, LogBodyDto,
    LogBodyEncoding, LogDetailDto, LogEntryDto, LogPageDto, LogQuery,
};
pub use pricing::{
    CacheCreationPriceDto, PriceRateDto, PriceRatePatch, PriceRateWrite, PriceRuleDto,
    PriceRulePatch, PriceRuleWrite, PriceTierDto, PriceTierPatch, PriceTierWrite,
};
pub use profiles::{ConnectionProfileDto, ConnectionProfilePatch, ConnectionProfileWrite};
pub use quota::{
    BudgetStatusDto, CountedWindowDto, CredentialBlockDto, CredentialCycleDto,
    CredentialLimitStatusDto, CredentialQuotaDto, CredentialUsageDto, CycleBalanceDto,
    CycleSampleDto, QuotaAllowanceDto, QuotaBalanceDto, QuotaBreakdownRowDto, QuotaDto,
    QuotaEntryDto, QuotaObservationDto, QuotaObservationQuery, QuotaPatch, QuotaProbeDto,
    QuotaResetCreditsDto, QuotaResetDto, QuotaResetOptionDto, QuotaResetWrite, QuotaSettlementDto,
    QuotaSnapshotDto, QuotaWindowDto, QuotaWindowQuery, QuotaWrite,
};
pub use rewrite::{
    ProviderRuleSetDto, ProviderRuleSetPatch, ProviderRuleSetWrite, RewriteRuleDto,
    RewriteRulePatch, RewriteRuleWrite, RuleSetDto, RuleSetPatch, RuleSetWrite,
};
pub use routing::{
    RouteDto, RouteMemberDto, RouteMemberPatch, RouteMemberWrite, RoutePatch, RouteWrite,
};
pub use settings::{
    InstanceSettingsDto, InstanceSettingsPatch, LoggingSettingsDto, LoggingSettingsPatch,
    SettingsDto, SettingsPatch,
};
pub use transfer::{
    CODEC_AES_GCM, CODEC_PLAINTEXT, CODEC_UNKNOWN, ConfigurationDataDto, ConfigurationExportDto,
    EXPORT_FORMAT_VERSION, ExportCredentialDto, ExportRequest, ImportMode, ImportReportDto,
    ImportRequest, SealedSecretDto,
};
pub use usage::{
    CacheCreationDto, UsageExchangeDto, UsageGroupBy, UsageGroupDto, UsageGroupQuery, UsageQuery,
    UsageRecordDto, UsageRecordPage, UsageRecordQuery, UsageSummaryDto, UsageTokensDto,
    UsageTrendPointDto, UsageTrendQuery,
};

// The tokenizer family's shapes are declared next to the operations that
// produce them, because they describe a download rather than a stored row.
// They are re-exported here so that `dto` really is every shape this crate
// exchanges — which is what `export.rs` checks its list against.
pub use crate::manage::{TokenizerAuthDto, TokenizerFetch, TokenizerProgressDto, VocabularyDto};
