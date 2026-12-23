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

## Private file storage

Supply the [file operator](../gpmux-file/README.md) directly. The application must authorize the owner and resolve the resource metadata before exposing bytes or a link. The [media operations](src/files.rs) derive a key under `media/` from the owner and immutable gateway ID. The filename and client-supplied paths never select a storage key. The tokenizer cache uses a separate private `tokenizers/` prefix.

- `resource.ingest(&files, input)` streams chunks into a conditional writer, checks any declared length and closes the writer on success. Reusing the same ID cannot overwrite a stored object.
- `resource.stream(&files)` returns a lazy byte stream. `resource.inline(&files, max_bytes)` limits the read before materializing bytes, including for unknown lengths.
- Use the operator directly for metadata, ranges and deletion. For instance, after revoking all grants and resolving the last reference, call `files.delete(&resource.object_key()).await`.
- `Publisher::sign_read(&files, resource, fetch_by)` uses OpenDAL presigning when supported. A bare URL cannot carry additional signed headers. Allow time for signing and whole-second rounding before the resource expires. The host must provide its own publisher if it wants to expose local files.

The object key separates owners. It does not establish authorization or deduplicate identical uploads with different IDs. Binding persistence, upload coalescing, content deduplication, media transforms and a local signed HTTP endpoint remain host responsibilities.
