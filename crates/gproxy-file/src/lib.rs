//! Optional file-content storage using OpenDAL's filesystem and S3 services.
//!
//! The common API is [`Operator`]: read/write, streaming readers/writers, stat,
//! list and delete. Backend behavior and errors come from OpenDAL. Application
//! entities, ownership, retention and resource-ID mappings stay with the caller.

#![forbid(unsafe_code)]

use futures_util::TryStreamExt;
pub use opendal_core as opendal;
pub use opendal_core::{Buffer, Error, ErrorKind, Metadata, Operator, Result};

#[cfg(all(feature = "fs", not(target_arch = "wasm32")))]
pub use opendal_service_fs::{Fs, FsConfig};
#[cfg(feature = "s3")]
pub use opendal_service_s3::{S3, S3Config};

/// Open a local filesystem root using OpenDAL's filesystem service.
#[cfg(all(feature = "fs", not(target_arch = "wasm32")))]
pub fn filesystem(root: &str) -> Result<Operator> {
    install_tokio_executor();
    let staging = std::path::Path::new(root).join(".tmp");
    Operator::new(
        Fs::default()
            .root(root)
            .atomic_write_dir(&staging.to_string_lossy()),
    )
}

#[cfg(all(feature = "s3", not(target_arch = "wasm32")))]
mod transport;

/// Open S3-compatible storage over wreq. A wasm32 host brings its own transport
/// to `s3_with_transport`.
#[cfg(all(feature = "s3", not(target_arch = "wasm32")))]
pub fn s3(builder: S3) -> Result<Operator> {
    s3_with_transport(
        builder,
        opendal::HttpTransporter::new(transport::S3Transport::new()?),
    )
}

/// Open S3-compatible storage with a caller-supplied HTTP transport.
/// This lets a host reuse its client configuration without a global override.
#[cfg(feature = "s3")]
pub fn s3_with_transport(builder: S3, transport: opendal::HttpTransporter) -> Result<Operator> {
    #[cfg(not(target_arch = "wasm32"))]
    install_tokio_executor();
    let context = opendal::OperationContext::new().with_http_transport(transport);
    #[cfg(target_arch = "wasm32")]
    let context = context.with_executor(opendal::Executor::with(WasmExecutor));
    Ok(Operator::new(builder)?.with_context(context))
}

/// Copy everything below a prefix from one storage to another, keeping the keys.
/// Existing objects are replaced. Returns the number of files.
pub async fn copy(from: &Operator, to: &Operator, prefix: &str) -> Result<u64> {
    let files = from.lister_with(prefix).recursive(true).await?;
    files
        .try_filter(|entry| std::future::ready(entry.metadata().is_file()))
        .map_ok(|entry| async move {
            let data = from.read(entry.path()).await?;
            to.write(entry.path(), data).await?;
            Ok(1)
        })
        .try_buffer_unordered(8)
        .try_fold(0, |sum, one| std::future::ready(Ok(sum + one)))
        .await
}

// OpenDAL needs an executor for concurrent multipart work. Native hosts run
// Tokio; install it as the process-wide default (the first install wins).
#[cfg(all(any(feature = "fs", feature = "s3"), not(target_arch = "wasm32")))]
fn install_tokio_executor() {
    opendal::Executor::install_default(opendal_executor_tokio::TokioExecutor::default());
}

// Workers do not run Tokio; use the WASM microtask executor for the same OpenDAL task lifecycle.
#[cfg(all(feature = "s3", target_arch = "wasm32"))]
#[derive(Debug)]
struct WasmExecutor;

#[cfg(all(feature = "s3", target_arch = "wasm32"))]
impl opendal::Execute for WasmExecutor {
    fn execute(&self, task: opendal::raw::BoxedStaticFuture<()>) {
        wasm_bindgen_futures::spawn_local(task);
    }
}
