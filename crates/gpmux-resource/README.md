# Resource delivery

A gateway resource ID identifies one immutable representation. The same resource can have several native file IDs or URIs, each scoped to an owner, provider, credential and upload purpose. A signed URL is a temporary read capability. Never use its query string as a cache key or record it in reports.

## Example

Two generation calls need the same 100 MiB video. Resolve the input once and retain it for as long as reuse is authorized. Both calls can use the same handle. An image resize or media transcode produces a distinct resource ID.

1. The engine authorizes the source and selects a target. It binds [Resources](src/lib.rs) to the caller, target and execution budget. Native references constrain the target. A managed resource can be delivered to a different compatible provider.
2. The converter supplies accepted representations in preference order and the required fetch deadline. For example, `[Delivery::Url, Delivery::Native(Native::FileId)]` allows an external HTTPS read or a provider upload.
3. The [planner](src/delivery.rs) first reuses a matching native reference valid through the deadline. Without one, the example prefers a signed URL if the publisher can issue a reachable link for the required lifetime. Otherwise it requests a native upload. The planner only reads metadata.
4. A host implementing delivery coalesces concurrent uploads for the same binding. It records the confirmed reference before returning it to the converter. A failed generation discards its attempt state but leaves the confirmed binding usable until release or expiry.

## Host responsibilities

| Mode | Bytes | URL delivery |
| --- | --- | --- |
| Request only | Stream or bounded temporary storage | Disabled without a publisher |
| Local | Private filesystem | Optional signed gateway download on the existing API listener |
| Object storage | Private S3-compatible bucket | Optional presigned read directly from the object store |

Publish only when the specific target operation accepts an external URL and can reach it. A local desktop listener is usually unreachable from the provider. A vendor file URI is distinct from an external URL. Refresh links as needed and limit their expiry to the resource lifetime. A provider may fetch a URL again on each call.

Content deduplication belongs to storage. Compute identity over the actual bytes while ingesting, keep access grants separate from content identity, and never use a client-supplied digest as authorization. Enforce the byte cap while reading an inline source of unknown size. A one-shot stream needs retained bytes or a replayable reference before it can serve multiple consumers.

This crate defines contracts and a delivery planner. Storage backends, binding persistence, upload coalescing, media transforms and URL signing are not implemented here.
