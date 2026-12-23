use serde::{
    Deserialize, Deserializer,
    de::{self, SeqAccess, Visitor, value::SeqAccessDeserializer},
};
use std::{fmt, marker::PhantomData};

pub(in crate::wire) enum TextOrList<T> {
    Text(String),
    List(Vec<T>),
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for TextOrList<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TextOrListVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for TextOrListVisitor<T> {
            type Value = TextOrList<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string or an array")
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<Self::Value, E> {
                Ok(TextOrList::Text(text.to_owned()))
            }

            fn visit_string<E: de::Error>(self, text: String) -> Result<Self::Value, E> {
                Ok(TextOrList::Text(text))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, items: A) -> Result<Self::Value, A::Error> {
                Vec::deserialize(SeqAccessDeserializer::new(items)).map(TextOrList::List)
            }
        }

        deserializer.deserialize_any(TextOrListVisitor(PhantomData))
    }
}

macro_rules! text_or_list {
    ($name:ident { $text:ident, $list:ident }) => {
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                use crate::wire::decode::TextOrList;
                TextOrList::deserialize(deserializer).map(|value| match value {
                    TextOrList::Text(text) => Self::$text(text),
                    TextOrList::List(items) => Self::$list(items),
                })
            }
        }
    };
}

pub(in crate::wire) use text_or_list;

/// Exported schemas list `type` as required on every tagged variant.
#[cfg(feature = "schema")]
pub(in crate::wire) fn optional_type(schema: &mut schemars::Schema) {
    if let Some(required) = schema
        .get_mut("required")
        .and_then(serde_json::Value::as_array_mut)
    {
        required.retain(|name| name != "type");
    }
}

#[cfg(feature = "schema")]
pub(in crate::wire) fn nullable_type(schema: &mut schemars::Schema) {
    optional_type(schema);
    if let Some(kind) = schema.pointer_mut("/properties/type")
        && let Some(tag) = kind.get("const").cloned()
    {
        *kind = serde_json::json!({ "enum": [tag, null] });
    }
}
