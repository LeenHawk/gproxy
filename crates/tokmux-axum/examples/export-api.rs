//! Prints the management API as TypeScript for `pnpm generate:api`.
fn main() {
    print!("{}", tokmux_axum::contract::typescript());
}
