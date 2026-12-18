// `sqlx::migrate!` embeds the files in `migrations/`, so a change there
// must rebuild the crate.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
