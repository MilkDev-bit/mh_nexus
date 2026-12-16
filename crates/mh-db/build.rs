// Recompila cuando cambian las migraciones (sqlx::migrate! las incrusta).
fn main() {
    println!("cargo:rerun-if-changed=../../migrations");
}
