//! Prints the management API as TypeScript for `pnpm generate:api`.
fn main() {
    print!("{}", gyrcora_axum::contract::typescript());
}
