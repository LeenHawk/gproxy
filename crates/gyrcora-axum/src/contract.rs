//! The management API as TypeScript, read from the handlers themselves.
//!
//! `routes!` registers handlers with axum. With the `ts` feature it also
//! describes them: path, query, body and response types come from the handler
//! signature, so a route whose types have no declaration does not compile.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};

/// Keep the status in the handler type for both HTTP and schema export.
pub(crate) struct Created<T>(pub T);

impl<T: IntoResponse> IntoResponse for Created<T> {
    fn into_response(self) -> Response {
        (StatusCode::CREATED, self.0).into_response()
    }
}

/// One line per method. Repeat a path for each of its methods.
macro_rules! routes {
    (
        $visibility:vis fn $name:ident() -> $router:ty;
        $($method:ident $path:literal => $handler:path;)+
    ) => {
        $visibility fn $name() -> $router {
            axum::Router::new()$(.route($path, axum::routing::$method($handler)))+
        }

        #[cfg(feature = "ts")]
        $visibility fn describe(contract: &mut crate::contract::Contract) {
            $(contract.add(stringify!($method), $path, $handler);)+
        }
    };
}
pub(crate) use routes;

#[cfg(feature = "ts")]
pub use export::{Contract, typescript};

#[cfg(feature = "ts")]
pub(crate) use export::{Endpoint, Extract};

#[cfg(feature = "ts")]
mod export {
    use axum::{
        Extension, Json,
        extract::{Path, Query, State, rejection::JsonRejection},
        http::HeaderMap,
        response::NoContent,
    };
    use gyrcora::{
        channel::builtin::{self, ChannelDescriptor},
        observability::Direction,
    };
    use std::{
        any::{TypeId, type_name},
        collections::{BTreeMap, HashSet},
        fmt::Write,
        future::Future,
    };
    use ts_rs::{Config, TS, TypeVisitor};

    const PREFIX: &str = "/admin/api";

    /// Every operator and account route, and every type they mention.
    pub fn typescript() -> String {
        let mut contract = Contract::default();
        crate::management::describe_all(&mut contract);
        crate::operator::describe_all(&mut contract);
        contract.render()
    }

    pub struct Contract {
        types: Types,
        endpoints: BTreeMap<(&'static str, String), String>,
    }

    impl Default for Contract {
        fn default() -> Self {
            Self {
                types: Types {
                    // Timestamps, counts and nanos are plain JSON numbers.
                    config: Config::new().with_large_int("number"),
                    seen: HashSet::new(),
                    declarations: BTreeMap::new(),
                },
                endpoints: BTreeMap::new(),
            }
        }
    }

    impl Contract {
        pub(crate) fn add<A, H: Describe<A>>(
            &mut self,
            method: &str,
            path: &'static str,
            _handler: H,
        ) {
            let mut endpoint = Endpoint {
                types: &mut self.types,
                organization: false,
                path: Vec::new(),
                query: None,
                body: None,
                status: 200,
                response: "void".into(),
            };
            H::describe(&mut endpoint);
            let short = path.strip_prefix(PREFIX).expect("management path");
            let entry = endpoint.render(short);
            let previous = self.endpoints.insert((short, method.to_uppercase()), entry);
            assert!(previous.is_none(), "{method} {path} is described twice");
        }

        fn render(mut self) -> String {
            self.types.visit::<gyrcora::management::ManagementError>();
            self.types.visit::<crate::ConsoleRequest>();
            self.types.visit::<crate::ConsoleResponse>();
            let channels = self.channels();
            let mut out = String::from(
                "// Generated from the Rust handlers by `pnpm generate:api`. Do not edit.\n\n",
            );
            let _ = writeln!(out, "export const API_PREFIX = {PREFIX:?}");
            let _ = writeln!(
                out,
                "export const ORGANIZATION_HEADER = {:?}\n",
                crate::ORGANIZATION_HEADER
            );
            out.push_str(
                "/** Requests by method and path below the prefix. */\nexport interface Api {\n",
            );
            for ((path, method), entry) in &self.endpoints {
                let _ = writeln!(out, "  \"{method} {path}\": {entry}");
            }
            out.push_str("}\n\n");
            out.push_str(&channels);
            for (name, declaration) in &self.types.declarations {
                let _ = writeln!(out, "\n{}", declaration.text);
                if let Some(values) = &declaration.values {
                    let _ = writeln!(out, "export const {name}Values = [{values}] as const");
                }
            }
            // ts-rs ends the line before a documented field with a space.
            out.lines()
                .flat_map(|line| [line.trim_end(), "\n"])
                .collect()
        }

        /// Settings and sign-in choices of each compiled-in channel.
        fn channels(&mut self) -> String {
            let json = self.types.name::<serde_json::Value>();
            let mut out = String::from(
                "/** What each channel accepts. `config` is a profile's `channel_config`. */\n\
                 export interface Channels {\n",
            );
            for info in builtin::channel_info() {
                let channel = info.descriptor;
                let ChannelDescriptor {
                    id,
                    display_name,
                    login_modes,
                    login_variants,
                    credential_kinds,
                    config_keys,
                    ..
                } = channel;
                // The channel lists it with its keys, but a profile has a field for it.
                let base_url = config_keys.iter().find(|key| key.name == "base_url");
                let base_url = match base_url.map(|key| key.required) {
                    Some(true) => "string",
                    Some(false) => "string | undefined",
                    None => "undefined",
                };
                let _ = writeln!(
                    out,
                    "  /** {display_name} */\n  {id:?}: {{\n    base_url: {base_url}\n    config: {{"
                );
                for key in config_keys.iter().filter(|key| key.name != "base_url") {
                    let (_, kind) = quoted(&key.kind);
                    let choices = builtin::options(key.name);
                    let choice_type = if !choices.is_empty() {
                        let values = union(choices.iter().map(|s| quoted(s).0));
                        if key.name == "dialects" {
                            format!("Array<{values}>")
                        } else {
                            values
                        }
                    } else {
                        String::new()
                    };
                    let kind = match kind.as_str() {
                        _ if !choice_type.is_empty() => &choice_type,
                        "string" => "string",
                        "bool" => "boolean",
                        "integer" => "number",
                        "header_list" if key.name == "allowed_headers" => "string[]",
                        "header_list" => "Record<string, string>",
                        "json" if key.name == "fallback_models" => "string[]",
                        "json" if matches!(key.name, "models" | "api_providers" | "endpoints") => {
                            "Record<string, string>"
                        }
                        "json" if key.name == "provider" => "Record<string, JsonValue>",
                        "json" if key.name == "model_providers" => {
                            "Record<string, Record<string, JsonValue>>"
                        }
                        "json" => &json,
                        other => panic!("config kind {other} has no TypeScript type"),
                    };
                    let optional = if key.required { "" } else { "?" };
                    let _ = writeln!(
                        out,
                        "      /** {} */\n      {:?}{optional}: {kind}",
                        key.description.replace("*/", "*\\/"),
                        key.name,
                    );
                }
                let _ = writeln!(
                    out,
                    "    }}\n    login_mode: {}\n    login_variant: {}\n    credential_kind: {}",
                    union(login_modes.iter().map(|mode| quoted(mode).0)),
                    union(login_variants.iter().map(|variant| quoted(&variant.id).0)),
                    union(credential_kinds.iter().map(|kind| quoted(kind).0)),
                );
                if info.credential_forms.is_empty() {
                    out.push_str("    credentials: never\n  }\n");
                    continue;
                }
                out.push_str("    credentials: {\n");
                for form in info.credential_forms {
                    let _ = writeln!(out, "      {:?}: {{", form.id);
                    for field in form.parts {
                        let optional = if field.required { "" } else { "?" };
                        let _ = writeln!(out, "        {:?}{optional}: string", field.name);
                    }
                    out.push_str("      }\n");
                }
                out.push_str("    }\n  }\n");
            }
            out.push_str("}\n");
            out
        }
    }

    /// A unit variant or string, as a literal and as its bare text.
    fn quoted(value: &impl serde::Serialize) -> (String, String) {
        let value = serde_json::to_value(value).expect("plain name");
        let text = value.as_str().expect("plain name").to_owned();
        (value.to_string(), text)
    }

    fn union(items: impl Iterator<Item = String>) -> String {
        let items: Vec<_> = items.collect();
        if items.is_empty() {
            return "never".into();
        }
        items.join(" | ")
    }

    struct Declaration {
        rust: &'static str,
        text: String,
        /// The members of a union of string literals.
        values: Option<String>,
    }

    pub(crate) struct Types {
        config: Config,
        seen: HashSet<TypeId>,
        declarations: BTreeMap<String, Declaration>,
    }

    impl Types {
        fn name<T: TS + 'static>(&mut self) -> String {
            self.visit::<T>();
            T::name(&self.config)
        }
    }

    impl TypeVisitor for Types {
        fn visit<T: TS + 'static + ?Sized>(&mut self) {
            if !self.seen.insert(TypeId::of::<T>()) {
                return;
            }
            // Only derived types have a declaration of their own.
            if T::output_path().is_some() {
                let declaration = T::decl(&self.config);
                let rust = type_name::<T>();
                let text = format!("{}export {declaration}", T::docs().unwrap_or_default());
                let name = T::ident(&self.config);
                if let Some(other) = self.declarations.get(&name) {
                    assert!(
                        other.text == text,
                        "{rust} and {} are both called {name} in TypeScript; \
                         give one of them #[ts(rename = \"...\")]",
                        other.rust,
                    );
                }
                let values = literals(&declaration);
                self.declarations
                    .insert(name, Declaration { rust, text, values });
            }
            T::visit_dependencies(self);
            T::visit_generics(self);
        }
    }

    fn literals(declaration: &str) -> Option<String> {
        let (_, members) = declaration.strip_suffix(';')?.split_once(" = ")?;
        let members: Vec<_> = members.split(" | ").collect();
        let literal = |member: &&str| {
            member
                .strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"'))
                .is_some_and(|text| !text.contains('"'))
        };
        members.iter().all(literal).then(|| members.join(", "))
    }

    pub(crate) struct Endpoint<'a> {
        types: &'a mut Types,
        /// The request may select an organization.
        pub(crate) organization: bool,
        path: Vec<String>,
        query: Option<String>,
        body: Option<String>,
        status: u16,
        response: String,
    }

    impl Endpoint<'_> {
        fn render(self, path: &str) -> String {
            let names: Vec<_> = path
                .split('/')
                .filter_map(|part| part.strip_prefix('{')?.strip_suffix('}'))
                .collect();
            assert_eq!(names.len(), self.path.len(), "path parameters of {path}");
            let mut fields = Vec::new();
            if self.organization {
                fields.push("organization: true".into());
            }
            if !names.is_empty() {
                let params: Vec<_> = names
                    .iter()
                    .zip(&self.path)
                    .map(|(name, kind)| format!("{name}: {kind}"))
                    .collect();
                fields.push(format!("path: {{ {} }}", params.join("; ")));
            }
            fields.extend(self.query.map(|query| format!("query: {query}")));
            fields.extend(self.body.map(|body| format!("body: {body}")));
            fields.push(format!("status: {}", self.status));
            fields.push(format!("response: {}", self.response));
            format!("{{ {} }}", fields.join("; "))
        }
    }

    pub(crate) trait Describe<A> {
        fn describe(endpoint: &mut Endpoint);
    }

    macro_rules! handlers {
        ($(($($argument:ident),+))+) => {$(
            impl<F, R, $($argument),+> Describe<($($argument,)+)> for F
            where
                F: Fn($($argument),+) -> R,
                R: Future<Output: Respond>,
                $($argument: Extract,)+
            {
                fn describe(endpoint: &mut Endpoint) {
                    $($argument::describe(endpoint);)+
                    R::Output::describe(endpoint);
                }
            }
        )+};
    }
    handlers! { (A) (A, B) (A, B, C) (A, B, C, D) (A, B, C, D, E) (A, B, C, D, E, G) }

    /// What a handler argument asks of the client.
    pub(crate) trait Extract {
        fn describe(endpoint: &mut Endpoint);
    }

    impl<T> Extract for State<T> {
        fn describe(_: &mut Endpoint) {}
    }

    impl<T> Extract for Extension<T> {
        fn describe(_: &mut Endpoint) {}
    }

    impl Extract for HeaderMap {
        fn describe(_: &mut Endpoint) {}
    }

    impl<T: TS + 'static> Extract for Query<T> {
        fn describe(endpoint: &mut Endpoint) {
            endpoint.query = Some(endpoint.types.name::<T>());
        }
    }

    impl<T: TS + 'static> Extract for Json<T> {
        fn describe(endpoint: &mut Endpoint) {
            endpoint.body = Some(endpoint.types.name::<T>());
        }
    }

    impl<T: TS + 'static> Extract for Result<Json<T>, JsonRejection> {
        fn describe(endpoint: &mut Endpoint) {
            <Json<T> as Extract>::describe(endpoint);
        }
    }

    impl<T: Segments> Extract for Path<T> {
        fn describe(endpoint: &mut Endpoint) {
            endpoint.path = T::names(endpoint.types);
        }
    }

    /// Path parameters in the order of the route.
    pub(crate) trait Segments {
        fn names(types: &mut Types) -> Vec<String>;
    }

    macro_rules! segments {
        ($($kind:ty),+) => {$(
            impl Segments for $kind {
                fn names(types: &mut Types) -> Vec<String> {
                    vec![types.name::<Self>()]
                }
            }
        )+};
    }
    segments!(String, i64, Direction, gyrcora::VocabularyKind);

    impl<A: Segments, B: Segments> Segments for (A, B) {
        fn names(types: &mut Types) -> Vec<String> {
            let mut names = A::names(types);
            names.extend(B::names(types));
            names
        }
    }

    /// What a successful reply holds. Failures are always a `ManagementError`.
    pub(crate) trait Respond {
        fn describe(endpoint: &mut Endpoint);
    }

    impl Respond for NoContent {
        fn describe(endpoint: &mut Endpoint) {
            endpoint.status = 204;
        }
    }

    impl Respond for () {
        fn describe(_: &mut Endpoint) {}
    }

    impl<T: TS + 'static> Respond for Json<T> {
        fn describe(endpoint: &mut Endpoint) {
            endpoint.response = endpoint.types.name::<T>();
        }
    }

    impl<T: Respond> Respond for super::Created<T> {
        fn describe(endpoint: &mut Endpoint) {
            T::describe(endpoint);
            endpoint.status = 201;
        }
    }

    impl<K, V, T: Respond, const N: usize> Respond for ([(K, V); N], T) {
        fn describe(endpoint: &mut Endpoint) {
            T::describe(endpoint);
        }
    }

    impl<T: Respond, E> Respond for Result<T, E> {
        fn describe(endpoint: &mut Endpoint) {
            T::describe(endpoint);
        }
    }
}
