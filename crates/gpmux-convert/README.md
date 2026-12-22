# Conversion contracts

![HTTP and duplex conversion paths, including target selection and scoped state](ir.svg)

The diagram shows interface boundaries. No provider mappings, policy evaluator or state backend are implemented here.

1. A [typed mapping](src/codec.rs) preserves source semantics and unresolved references. [Generation](../gpmux-ir/src/generation/mod.rs) illustrates one IR family. A native path can bypass conversion.
2. [Converter::assess](src/lib.rs) borrows input. An unsupported path can be excluded before selection. A conversion error ends the entire request. Neither assessment nor scheduling consumes an upload.
3. The [scheduler](../gpmux-scheduler/src/lib.rs) sees eligible candidates and metrics. Presets and user configurations use the same [policy types](../gpmux-scheduler/src/policy.rs). The engine checks ownership, permits and replay safety.
4. The selected converter owns its input. Ordinary async functions can resolve history, upload media and issue a generation call. The plan describes those steps for review. No step interpreter is involved.
5. [State](src/state.rs) associates each key with a value type and scope. For example, a converter that needs portable history can require `C: Context + State<HistoryKey>`. A native continuation can skip the read. Confirmed uploads retain their actual owner. Pending completion effects are discarded on failure.
6. [SessionConverter](src/lib.rs) keeps connection state across turns. Session codecs handle client and server events independently. A connection may use an upstream socket or multiple HTTP calls.

The engine owns the attempt deadline, call budget and side effects. Reports refer to the same mapping definitions used during assessment. Only eligible upstream failures can trigger a new decision.


## Named exchanges

Each physical call in an attempt has a step name. The engine runs [standard upstream rewrites](../gpmux-rewrite/README.md) on the request and normalized response. It publishes the step's rewrite state only after successful completion. The converter determines when dependent calls start. This state lasts for one attempt and is distinct from durable history and externally confirmed resource ownership.
