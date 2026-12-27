# tokmux-file

Private file storage for tokmux. Reuse one OpenDAL `Operator` per configured root. The filesystem backend stages writes under `.tmp` on the same filesystem. Enable `s3` to use S3-compatible storage with `s3(S3::default().bucket(...).root(...))`. Hosts may inject a transport with `s3_with_transport`. `copy` moves the content of one storage to another under the same keys.

```rust
let files = tokmux_file::filesystem("/srv/tokmux/files")?;
```

Share the operator with the [resource layer](../tokmux-resource/README.md), which stores user media under `media/`. The [tokenizer manager](../tokmux/src/tokenizers/README.md) reserves `tokenizers/` for private vocabularies. Only explicitly authorized resource objects may be published. File keys alone carry no download authority.

The host owns storage configuration. The resource layer owns resource identities, expiration and upstream bindings. The tokenizer manager owns model mappings and refresh policy.
