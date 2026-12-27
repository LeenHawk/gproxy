//! The name and footer of a v4 instance, and its tokenizer vocabularies.
use super::{
    MasterKey,
    report::Report,
    source::{Settings, Source},
};
use crate::{Result, context};
use gyrcora::{
    TokenizerManager, UploadedVocabulary, VocabularySource,
    config::{Document, InstanceSettings},
};
use sea_orm::FromQueryResult;
use std::{
    collections::BTreeMap,
    path::{Component, Path},
};

/// The ID that v4 sealed the access token under.
const TOKEN: &str = "settings:tokenizer_auth_token";

pub fn settings(settings: &Settings, document: &mut Document, report: &mut Report) {
    let text = |value: &Option<String>| {
        let text = value.as_deref().unwrap_or_default().trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    let mut keep = |field: &str, setting: InstanceSettings| match setting.check() {
        Ok(()) => setting,
        Err(error) => {
            report.warn(format!("settings: {field} left out: {error}"));
            InstanceSettings::default()
        }
    };
    let name = keep(
        "the instance name",
        InstanceSettings {
            name: text(&settings.instance_name),
            ..Default::default()
        },
    );
    let footer = keep(
        "the footer text",
        InstanceSettings {
            footer_text: text(&settings.footer_text),
            ..Default::default()
        },
    );
    let link = keep(
        "the footer link",
        InstanceSettings {
            footer_url: text(&settings.footer_url),
            ..Default::default()
        },
    );
    document.instance = InstanceSettings {
        name: name.name,
        footer_text: footer.footer_text,
        footer_url: link.footer_url,
        ..Default::default()
    };
}

#[derive(FromQueryResult)]
struct Object {
    id: String,
    object_key: String,
    filename: Option<String>,
    vocabulary: bool,
}

#[derive(FromQueryResult)]
struct Binding {
    name: String,
    vocabulary_file_id: String,
}

fn file_name(text: &str) -> String {
    let text = text.strip_suffix(".json").unwrap_or(text);
    let name: String = text
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => c,
            _ => '-',
        })
        .take(90)
        .collect();
    match name.trim_start_matches('.') {
        "" => "vocabulary".into(),
        name => name.into(),
    }
}

/// `files` is the directory v4 keeps its files in.
pub async fn tokenizers(
    source: &Source,
    files: Option<&Path>,
    manager: &TokenizerManager,
    master: &MasterKey,
    settings: &Settings,
    document: &mut Document,
    report: &mut Report,
) -> Result<()> {
    if let Some(sealed) = settings.tokenizer_auth_token.as_deref()
        && !sealed.is_empty()
    {
        match master.unseal(TOKEN, sealed)?["token"].as_str() {
            Some(token) => manager
                .set_token(Some(token))
                .await
                .map_err(context("store the tokenizer access token"))?,
            None => report.warn("settings: the tokenizer access token is not readable"),
        }
    }
    let objects: Vec<Object> = source
        .all(
            "SELECT id, object_key, filename, object_key LIKE 'vocabularies/%' AS vocabulary \
             FROM file_objects ORDER BY id",
        )
        .await?;
    let bindings: Vec<Binding> = source
        .all(
            "SELECT name, vocabulary_file_id FROM models \
             WHERE vocabulary_file_id IS NOT NULL ORDER BY name",
        )
        .await?;
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for object in objects {
        if !object.vocabulary {
            report.skipped("file_objects", "only tokenizer vocabularies are imported");
            continue;
        }
        let bound = bindings
            .iter()
            .find(|row| row.vocabulary_file_id == object.id)
            .map(|row| row.name.as_str());
        let label = bound.or(object.filename.as_deref()).unwrap_or("vocabulary");
        let base = file_name(label);
        let name = std::iter::once(base.clone())
            .chain((2..).map(|n| format!("{base}-{n}")))
            .find(|name| !names.values().any(|used| used == name))
            .expect("unlimited names");
        let key = Path::new(&object.object_key);
        let plain = key.components().all(|c| matches!(c, Component::Normal(_)));
        let stored = match files
            .filter(|_| plain)
            .map(|files| std::fs::read(files.join(key)))
        {
            Some(Ok(bytes)) => manager
                .upload(&name, bytes.into())
                .await
                .map_err(|error| error.to_string()),
            _ => Err(format!(
                "its file is missing. Pass the v4 `files` directory with --files, or upload it \
                 under System → Tokenizers ({})",
                object.object_key
            )),
        };
        match stored {
            Ok(()) => {
                report.migrated("file_objects");
                names.insert(object.id, name);
            }
            Err(error) => {
                report.skipped("file_objects", "the vocabulary could not be imported");
                report.warn(format!("tokenizer vocabulary {label}: {error}"));
            }
        }
    }
    if !settings.enable_tokenizer_vocabs {
        if !names.is_empty() {
            report.warn(
                "settings: v4 did not use its tokenizer vocabularies. They are imported, but no \
                 model is bound to them",
            );
        }
        return Ok(());
    }
    let upload = |id: &str| {
        names.get(id).map(|name| {
            VocabularySource::Upload(UploadedVocabulary {
                upload: name.clone(),
            })
        })
    };
    for row in &bindings {
        if let Some(source) = upload(&row.vocabulary_file_id) {
            document.tokenizers.models.insert(row.name.clone(), source);
        }
    }
    document.tokenizers.default = settings
        .default_vocabulary_file_id
        .as_deref()
        .and_then(upload);
    Ok(())
}
