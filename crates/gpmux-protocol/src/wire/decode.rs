use serde::{
    Deserialize, Deserializer,
    de::{
        self, DeserializeSeed, IntoDeserializer, MapAccess, SeqAccess, Visitor,
        value::{BorrowedStrDeserializer, SeqAccessDeserializer},
    },
    forward_to_deserialize_any,
};
use std::{borrow::Cow, fmt, marker::PhantomData};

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

/// Supplies the `type` an object may omit or set to null, without buffering the object.
/// The rule returns `None` to leave the tag missing.
pub(in crate::wire) struct ImpliedType<D, F> {
    pub inner: D,
    pub rule: F,
}

/// What the object without a usable `type` did contain.
#[derive(Default)]
pub(in crate::wire) struct Untyped {
    pub null: bool,
    pub role: bool,
    pub id: bool,
}

impl<'de, D, F> Deserializer<'de> for ImpliedType<D, F>
where
    D: Deserializer<'de>,
    F: FnOnce(&Untyped) -> Option<&'static str>,
{
    type Error = D::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
        self.inner.deserialize_map(ImpliedTypeVisitor {
            inner: visitor,
            rule: self.rule,
        })
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

struct ImpliedTypeVisitor<V, F> {
    inner: V,
    rule: F,
}

impl<'de, V, F> Visitor<'de> for ImpliedTypeVisitor<V, F>
where
    V: Visitor<'de>,
    F: FnOnce(&Untyped) -> Option<&'static str>,
{
    type Value = V::Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.expecting(f)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        self.inner.visit_map(ImpliedTypeMap {
            inner: map,
            rule: Some(self.rule),
            seen: Untyped::default(),
            tag: None,
        })
    }
}

struct ImpliedTypeMap<'de, A, F> {
    inner: A,
    /// Taken once the object has a type, given or implied.
    rule: Option<F>,
    seen: Untyped,
    tag: Option<Cow<'de, str>>,
}

impl<'de, A, F> MapAccess<'de> for ImpliedTypeMap<'de, A, F>
where
    A: MapAccess<'de>,
    F: FnOnce(&Untyped) -> Option<&'static str>,
{
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, A::Error> {
        while let Some(Text(key)) = self.inner.next_key()? {
            match key.as_ref() {
                "type" => {
                    let Some(Text(tag)) = self.inner.next_value()? else {
                        self.seen.null = true;
                        continue;
                    };
                    self.rule = None;
                    self.tag = Some(tag);
                }
                "role" => self.seen.role = true,
                "id" => self.seen.id = true,
                _ => {}
            }
            return Text(key).seed(seed).map(Some);
        }
        let Some(tag) = self.rule.take().and_then(|rule| rule(&self.seen)) else {
            return Ok(None);
        };
        self.tag = Some(Cow::Borrowed(tag));
        Text(Cow::Borrowed("type")).seed(seed).map(Some)
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, A::Error> {
        match self.tag.take() {
            Some(tag) => Text(tag).seed(seed),
            None => self.inner.next_value_seed(seed),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

/// Text borrowed from the input whenever it has no escapes.
struct Text<'de>(Cow<'de, str>);

impl<'de> Text<'de> {
    fn seed<S: DeserializeSeed<'de>, E: de::Error>(self, seed: S) -> Result<S::Value, E> {
        match self.0 {
            Cow::Borrowed(text) => seed.deserialize(BorrowedStrDeserializer::new(text)),
            Cow::Owned(text) => seed.deserialize(text.into_deserializer()),
        }
    }
}

impl<'de> Deserialize<'de> for Text<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TextVisitor;

        impl<'de> Visitor<'de> for TextVisitor {
            type Value = Text<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string")
            }

            fn visit_borrowed_str<E: de::Error>(self, text: &'de str) -> Result<Self::Value, E> {
                Ok(Text(Cow::Borrowed(text)))
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<Self::Value, E> {
                Ok(Text(Cow::Owned(text.to_owned())))
            }

            fn visit_string<E: de::Error>(self, text: String) -> Result<Self::Value, E> {
                Ok(Text(Cow::Owned(text)))
            }
        }

        deserializer.deserialize_str(TextVisitor)
    }
}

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
