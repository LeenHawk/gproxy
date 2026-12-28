//! Prints the management API as TypeScript for `pnpm generate:api`.
fn main() {
    print!("{}", gproxy_axum::contract::typescript());
}
