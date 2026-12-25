//! The path of every client operation, compiled at publication. Planning and
//! the operator's table read the same result.
use super::{Endpoint, bridge, catalog};
use crate::{
    config::{OperationRoute, OperationRouteRow},
    convert::{Converter, generation::Requirements},
    engine::Path,
    protocol::{Dialect, Operation, OperationKind, Transport},
    standard::{known_operations, operation_key, streams},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, LazyLock},
};

type Routes = BTreeMap<String, OperationRoute>;

/// An operation and whether its reply is a stream. Only operations with a
/// streaming variant tell the two apart.
type Variant = (Operation, bool);

/// The gateway runs each response of a Responses connection as a streamed
/// HTTP call. This is the only conversion of that socket.
const BRIDGED: Variant = (bridge::HTTP, true);

static KEYS: LazyLock<HashMap<String, Variant>> = LazyLock::new(|| {
    variants()
        .map(|variant| (operation_key(variant.0, variant.1), variant))
        .collect()
});

fn variants() -> impl Iterator<Item = Variant> {
    known_operations().flat_map(|op| {
        [Some((op, false)), streams(op).then_some((op, true))]
            .into_iter()
            .flatten()
    })
}

/// A target has the reply form of its source.
fn form(source: Variant, target: Operation) -> Variant {
    let stream = source.1 || source.0 == bridge::SOCKET;
    (target, stream && streams(target))
}

/// The first route that cannot take effect.
pub(crate) struct Problem {
    pub key: String,
    pub reason: &'static str,
}

#[derive(Clone, Copy)]
enum Rule {
    Native,
    Disabled,
    Local,
    Convert(Operation),
}

/// The gateway counts what no upstream does.
fn counts(operation: Operation) -> bool {
    operation.kind() == OperationKind::CountTokens
}

struct Rules(HashMap<Variant, Rule>);

impl Rules {
    /// A route that is not understood disables its operation.
    fn parse(routes: Option<&Routes>) -> (Self, Option<Problem>) {
        let mut problem = None;
        let mut report = |key: &str, reason| {
            problem.get_or_insert_with(|| Problem {
                key: key.to_owned(),
                reason,
            });
        };
        let mut rules = HashMap::new();
        for (key, route) in routes.into_iter().flatten() {
            let Some(&source) = KEYS.get(key) else {
                report(key, "unknown operation");
                continue;
            };
            let rule = match route {
                OperationRoute::Native => Rule::Native,
                OperationRoute::Disabled => Rule::Disabled,
                OperationRoute::Local if counts(source.0) => Rule::Local,
                // This is what happens without a route.
                OperationRoute::Local if catalog::answers(source.0.kind()) => continue,
                OperationRoute::Local => {
                    report(key, "the gateway cannot answer this operation");
                    Rule::Disabled
                }
                OperationRoute::Convert(target) => match KEYS.get(target) {
                    Some(&target) if target == form(source, target.0) => Rule::Convert(target.0),
                    _ => {
                        report(key, "unknown conversion target");
                        Rule::Disabled
                    }
                },
            };
            rules.insert(source, rule);
        }
        (Self(rules), problem)
    }

    /// An upstream operation the operator turned off or replaced is not
    /// chosen for other sources. An explicit conversion can still name it.
    fn withholds(&self, target: Variant) -> bool {
        matches!(
            self.0.get(&target),
            Some(Rule::Disabled | Rule::Local | Rule::Convert(_))
        )
    }
}

/// What the channel serves for one model.
struct Capabilities<'a> {
    endpoint: &'a dyn Endpoint,
    model: Option<&'a str>,
    operations: &'a [Operation],
    sockets: bool,
}

impl<'a> Capabilities<'a> {
    fn new(endpoint: &'a dyn Endpoint, model: Option<&'a str>) -> Self {
        Self {
            endpoint,
            model,
            operations: endpoint.operations(model),
            sockets: endpoint.supports_socket(),
        }
    }

    /// Models with the same signature share their compiled paths.
    fn signature(&self) -> Vec<(Operation, bool, bool, Requirements)> {
        self.operations
            .iter()
            .map(|&op| {
                (
                    op,
                    self.serves(op, false),
                    self.serves(op, true),
                    self.requirements(op),
                )
            })
            .collect()
    }

    fn requirements(&self, operation: Operation) -> Requirements {
        self.endpoint.generation_requirements(self.model, operation)
    }

    fn serves(&self, operation: Operation, stream: bool) -> bool {
        (self.sockets || operation.transport() == Transport::Http)
            && self.endpoint.serves(self.model, operation, stream)
    }

    /// The generation mapping can collect a stream for a plain reply.
    fn generates(&self, operation: Operation, stream: bool) -> bool {
        self.serves(operation, stream) || !stream && self.requirements(operation).stream_only
    }

    /// Other families send plain requests to a generation target.
    fn accepts(&self, source: Variant, target: Operation) -> bool {
        source.0 != target
            && if streams(source.0) {
                self.generates(target, source.1)
            } else {
                self.serves(target, false)
            }
    }

    fn native(&self, (operation, stream): Variant) -> Option<Path> {
        if !self.generates(operation, stream) {
            return None;
        }
        let requirements = self.requirements(operation);
        Some(
            if requirements.function_tools_only || requirements.stream_only && !stream {
                Path::Convert(Converter::adapt_generation(operation, requirements))
            } else {
                Path::Native
            },
        )
    }

    fn select(&self, source: Variant, targets: &[Operation]) -> Option<Path> {
        let converter = Converter::fallback(source.0, targets, self.sockets)?;
        let requirements = self.requirements(converter.target());
        Some(Path::Convert(converter.with_requirements(requirements)))
    }

    fn convert(&self, source: Variant, target: Operation) -> Option<Path> {
        if !self.accepts(source, target) {
            return None;
        }
        self.select(source, &[target])
    }

    fn automatic(&self, source: Variant, rules: &Rules) -> Option<Path> {
        self.native(source).or_else(|| {
            let targets: Vec<_> = self
                .operations
                .iter()
                .copied()
                .filter(|&op| self.accepts(source, op) && !rules.withholds(form(source, op)))
                .collect();
            self.select(source, &targets)
        })
    }

    /// Where a call goes if the channel has nothing in this dialect.
    fn excluding(&self, source: Variant, dialect: Dialect) -> Option<Variant> {
        if source.0 == bridge::SOCKET {
            return self.excluding(BRIDGED, dialect).and(Some(BRIDGED));
        }
        let targets: Vec<_> = self
            .operations
            .iter()
            .copied()
            .filter(|&op| op.dialect() != dialect && self.accepts(source, op))
            .collect();
        match self.select(source, &targets)? {
            Path::Convert(converter) => Some(form(source, converter.target())),
            Path::Native => None,
        }
    }

    fn resolve(&self, source: Variant, rules: &Rules) -> Option<Path> {
        match rules.0.get(&source) {
            None => self.automatic(source, rules),
            Some(Rule::Native) => self.native(source),
            Some(Rule::Convert(target)) => self.convert(source, *target),
            Some(Rule::Disabled | Rule::Local) => None,
        }
    }

    /// The answer comes from the gateway if the operator says so or if the
    /// channel has nothing to count with.
    fn local(&self, source: Variant, rules: &Rules) -> bool {
        counts(source.0)
            && match rules.0.get(&source) {
                Some(rule) => matches!(rule, Rule::Local),
                None => self.automatic(source, rules).is_none(),
            }
    }

    fn compile(&self, rules: &Rules) -> Paths {
        Paths {
            local: variants()
                .filter(|variant| self.local(*variant, rules))
                .map(|variant| variant.0)
                .collect(),
            paths: variants()
                .filter_map(|variant| Some((variant, self.resolve(variant, rules)?)))
                .collect(),
            bridge: match rules.0.get(&(bridge::SOCKET, false)) {
                None => true,
                Some(Rule::Convert(target)) => *target == BRIDGED.0,
                Some(_) => false,
            },
        }
    }
}

pub(crate) struct Paths {
    paths: HashMap<Variant, Path>,
    local: HashSet<Operation>,
    /// Responses connections may run over HTTP calls.
    bridge: bool,
}

impl Paths {
    pub fn local(&self, operation: Operation) -> bool {
        self.local.contains(&operation)
    }

    /// `bridged` marks a call made for a Responses connection.
    pub fn get(&self, operation: Operation, stream: bool, bridged: bool) -> Option<Path> {
        if bridged && !self.bridge {
            return None;
        }
        let stream = stream && streams(operation);
        self.paths.get(&(operation, stream)).copied()
    }

    fn applies(&self, source: Variant, rule: Rule) -> bool {
        match rule {
            Rule::Disabled | Rule::Local => true,
            Rule::Convert(_) if source.0 == bridge::SOCKET => {
                self.bridge && self.paths.contains_key(&BRIDGED)
            }
            _ => self.paths.contains_key(&source),
        }
    }
}

pub(crate) struct Table {
    rules: Rules,
    default: Arc<Paths>,
    /// Native models that differ from the default.
    models: HashMap<String, Arc<Paths>>,
}

impl Table {
    pub fn compile<'a>(
        endpoint: &dyn Endpoint,
        models: impl IntoIterator<Item = &'a String>,
        routes: Option<&Routes>,
    ) -> (Self, Option<Problem>) {
        let (rules, mut problem) = Rules::parse(routes);
        let general = Capabilities::new(endpoint, None);
        let default = Arc::new(general.compile(&rules));
        let mut shapes = vec![(general.signature(), default.clone())];
        let mut table = Self {
            rules,
            default,
            models: HashMap::new(),
        };
        for model in models {
            let capabilities = Capabilities::new(endpoint, Some(model));
            let signature = capabilities.signature();
            let known = shapes.iter().position(|(known, _)| *known == signature);
            let index = known.unwrap_or_else(|| {
                shapes.push((signature, Arc::new(capabilities.compile(&table.rules))));
                shapes.len() - 1
            });
            if index != 0 {
                table.models.insert(model.clone(), shapes[index].1.clone());
            }
        }
        // A provider-wide route may concern only some of the models.
        if problem.is_none() {
            problem = table
                .rules
                .0
                .iter()
                .find(|(source, rule)| {
                    !shapes
                        .iter()
                        .any(|(_, paths)| paths.applies(**source, **rule))
                })
                .map(|(source, _)| Problem {
                    key: operation_key(source.0, source.1),
                    reason: "the channel does not support this route",
                });
        }
        (table, problem)
    }

    /// The operator turned the operation off for this provider. Unlike a
    /// missing path, this says nothing about what the channel supports.
    pub fn disabled(&self, operation: Operation) -> bool {
        matches!(self.rules.0.get(&(operation, false)), Some(Rule::Disabled))
    }

    /// The operator chose an upstream for the operation, and the channel has it.
    pub fn routed(&self, operation: Operation, model: Option<&str>) -> bool {
        matches!(
            self.rules.0.get(&(operation, false)),
            Some(Rule::Native | Rule::Convert(_))
        ) && self.paths(model).get(operation, false, false).is_some()
    }

    pub fn paths(&self, model: Option<&str>) -> &Paths {
        model
            .and_then(|model| self.models.get(model))
            .unwrap_or(&self.default)
    }
}

/// Routes that keep a provider off the native operations of a dialect. Other
/// dialects avoid the replaced operations by themselves.
pub(crate) fn excluding<'a>(
    endpoint: &dyn Endpoint,
    models: impl IntoIterator<Item = &'a String>,
    dialect: Dialect,
) -> Routes {
    let mut routes = Routes::new();
    let models = models.into_iter().map(|model| Some(model.as_str()));
    for model in std::iter::once(None).chain(models) {
        let capabilities = Capabilities::new(endpoint, model);
        for source in variants().filter(|(operation, _)| operation.dialect() == dialect) {
            if capabilities.native(source).is_none() {
                continue;
            }
            let key = operation_key(source.0, source.1);
            match capabilities.excluding(source, dialect) {
                Some((operation, stream)) => {
                    let target = operation_key(operation, stream);
                    routes.insert(key, OperationRoute::Convert(target));
                }
                // Another model may have a target.
                None => {
                    routes.entry(key).or_insert(OperationRoute::Disabled);
                }
            }
        }
    }
    routes
}

/// Every known operation, including those the provider cannot serve.
pub(crate) fn rows(
    endpoint: &dyn Endpoint,
    model: Option<&str>,
    routes: Option<&Routes>,
) -> Vec<OperationRouteRow> {
    let (rules, _) = Rules::parse(routes);
    let capabilities = Capabilities::new(endpoint, model);
    let paths = capabilities.compile(&rules);
    let convert =
        |(operation, stream): Variant| OperationRoute::Convert(operation_key(operation, stream));
    let describe = |source: Variant, path: Option<Path>| match path {
        Some(Path::Convert(converter)) if converter.target() != source.0 => {
            convert(form(source, converter.target()))
        }
        Some(_) => OperationRoute::Native,
        None if source.0 == bridge::SOCKET && paths.paths.contains_key(&BRIDGED) => {
            convert(BRIDGED)
        }
        None => OperationRoute::Disabled,
    };
    variants()
        .map(|source| {
            let (operation, stream) = source;
            let targets = if operation == bridge::SOCKET {
                Vec::from_iter(paths.paths.contains_key(&BRIDGED).then_some(BRIDGED))
            } else {
                capabilities
                    .operations
                    .iter()
                    .filter(|&&target| capabilities.convert(source, target).is_some())
                    .map(|&target| form(source, target))
                    .collect()
            };
            // The gateway's own catalog comes before any upstream list.
            let cataloged = catalog::answers(operation.kind());
            let automatic = capabilities.automatic(source, &rules);
            let default_route = if cataloged || counts(operation) && automatic.is_none() {
                OperationRoute::Local
            } else {
                describe(source, automatic)
            };
            let effective = match rules.0.get(&source) {
                None => default_route.clone(),
                Some(&rule) if paths.applies(source, rule) => match rule {
                    Rule::Native => OperationRoute::Native,
                    Rule::Disabled => OperationRoute::Disabled,
                    Rule::Local => OperationRoute::Local,
                    Rule::Convert(target) => convert(form(source, target)),
                },
                Some(_) if cataloged => default_route.clone(),
                Some(_) => OperationRoute::Disabled,
            };
            OperationRouteRow {
                key: operation_key(operation, stream),
                operation: operation.kind().as_str().into(),
                dialect: operation.dialect().as_str().into(),
                transport: crate::standard::transport_name(operation).into(),
                stream,
                local: effective == OperationRoute::Local,
                default_local: default_route == OperationRoute::Local,
                native: capabilities.native(source).is_some(),
                targets: targets
                    .into_iter()
                    .map(|(operation, stream)| operation_key(operation, stream))
                    .collect(),
                default_route,
                effective,
            }
        })
        .collect()
}
