use gpmux_protocol::Dialect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Passthrough,
    Convert(Dialect),
}

pub fn choose(client: Dialect, native: &[Dialect]) -> Option<Route> {
    if native.contains(&client) {
        return Some(Route::Passthrough);
    }
    native.first().copied().map(Route::Convert)
}
