# Conversion contracts

![HTTP and duplex conversion paths, including target selection and scoped state](ir.svg)

The diagram shows interface boundaries. No provider mappings, policy evaluator or state backend are implemented here.

1. A [protocol codec](../gpmux-protocol/src/lib.rs) preserves source semantics and unresolved references. [Generation](../gpmux-protocol/src/generation/mod.rs) illustrates one IR family. A native path can bypass conversion.
2. [Converter::assess](src/lib.rs) borrows input. An unsupported path can be excluded before selection. A conversion error ends the entire request. Neither assessment nor scheduling consumes an upload.
3. The [scheduler](../gpmux-scheduler/src/lib.rs) sees eligible candidates and metrics. Presets and user configurations use the same [policy types](../gpmux-scheduler/src/policy.rs). The engine checks ownership, permits and replay safety.
4. The selected converter owns its input. Ordinary async functions can resolve history, upload media and issue a generation call. The plan describes those steps for review. No step interpreter is involved.
5. [State](src/state.rs) associates each key with a value type and scope. For example, a converter that needs portable history can require `C: Context + State<HistoryKey>`. A native continuation can skip the read. Confirmed uploads retain their actual owner. Pending completion effects are discarded on failure.
6. [SessionConverter](src/lib.rs) keeps connection state across turns. Session codecs handle client and server events independently. A connection may use an upstream socket or multiple HTTP calls.

The engine owns the attempt deadline, call budget and side effects. Reports refer to the same mapping definitions used during assessment. Only eligible upstream failures can trigger a new decision.
