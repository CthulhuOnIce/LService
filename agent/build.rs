fn main() {
    // The web UI is embedded from web/dist. Keep `cargo build` working before the first
    // `npm run build` by creating a placeholder page.
    let dist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/dist");
    if !dist.join("index.html").exists() {
        let _ = std::fs::create_dir_all(&dist);
        let _ = std::fs::write(
            dist.join("index.html"),
            "<!doctype html><title>LService</title><p>The web UI has not been built. Run <code>npm run build</code> in <code>web/</code> and rebuild the agent.</p>",
        );
    }
    println!("cargo:rerun-if-changed=../web/dist");
}
