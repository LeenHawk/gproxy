use gpmux_protocol::Dialect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Forward the bytes; at most the model name changes.
    Passthrough,
    /// Client dialect -> IR -> this dialect, and back.
    Convert(Dialect),
}

/// The client's own dialect whenever the upstream takes it, else the
/// upstream's preferred one. `None`: the upstream cannot do the operation.
pub fn choose(client: Dialect, native: &[Dialect]) -> Option<Route> {
    if native.contains(&client) {
        return Some(Route::Passthrough);
    }
    native.first().copied().map(Route::Convert)
}
