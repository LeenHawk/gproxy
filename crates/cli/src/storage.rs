//! Files, logged media and vocabularies in an S3 bucket.
use crate::{Result, config::S3, context};
use gyrcora::file;
use std::{fs, path::Path};

const PROBE: &str = ".gyrcora";
const UPLOADED: &str = ".uploaded";

fn open(s3: &S3, name: &str) -> Result<file::Operator> {
    let root = format!("/{}/{name}", s3.prefix.trim_matches('/'));
    let mut builder = file::S3::default()
        .bucket(&s3.bucket)
        .root(&root)
        .default_region("us-east-1");
    if let Some(endpoint) = &s3.endpoint {
        builder = builder.endpoint(endpoint);
    }
    if let Some(region) = &s3.region {
        builder = builder.region(region);
    }
    if let (Some(id), Some(secret)) = (&s3.access_key_id, &s3.secret_access_key) {
        builder = builder.access_key_id(id).secret_access_key(secret);
    }
    file::s3(builder).map_err(context("open the S3 bucket"))
}

/// Storage for logs, files and tokenizers. What `data_dir` still holds from
/// before is uploaded first.
pub async fn remote(s3: &S3, data_dir: &Path) -> Result<[file::Operator; 3]> {
    let all = [
        open(s3, "logs")?,
        open(s3, "files")?,
        open(s3, "tokenizers")?,
    ];
    let failed = || context("write to the S3 bucket, check s3");
    all[0].write(PROBE, "gyrcora").await.map_err(failed())?;
    all[0].read(PROBE).await.map_err(failed())?;
    all[0].delete(PROBE).await.map_err(failed())?;
    for (operator, name) in all.iter().zip(["logs", "files", "tokenizers"]) {
        upload(operator, &data_dir.join(name)).await?;
    }
    Ok(all)
}

/// Every key starts with a directory. It is renamed when all of it is uploaded,
/// so a later start leaves it alone.
async fn upload(to: &file::Operator, dir: &Path) -> Result<()> {
    let read = || context("read data_dir");
    if !dir.is_dir() {
        return Ok(());
    }
    let from = file::filesystem(dir.to_str().ok_or("paths must be valid UTF-8")?)
        .map_err(context("open file storage"))?;
    for entry in fs::read_dir(dir).map_err(read())? {
        let path = entry.map_err(read())?.path();
        let name = path.file_name().and_then(|name| name.to_str());
        let name = name.ok_or("file names must be valid UTF-8")?;
        if !path.is_dir() || name.starts_with('.') || name.ends_with(UPLOADED) {
            continue;
        }
        tracing::info!("uploading {} to S3", path.display());
        let count = file::copy(&from, to, &format!("{name}/"))
            .await
            .map_err(context("upload to the S3 bucket"))?;
        let done = dir.join(format!("{name}{UPLOADED}"));
        fs::rename(&path, &done).map_err(context("rename the uploaded files"))?;
        tracing::info!("uploaded {count} files, {} can be deleted", done.display());
    }
    Ok(())
}
