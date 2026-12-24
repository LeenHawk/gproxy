//! Prints the management API as TypeScript for `pnpm generate:api`.
fn main() {
    print!("{}", gpmux_axum::contract::typescript());
}
