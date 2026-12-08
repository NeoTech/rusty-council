//! Put the browser screen into the program, if it has been built.

fn main() {
    println!("cargo::rustc-check-cfg=cfg(web_bundle)");
    println!("cargo::rerun-if-changed=web/dist");
    if ["web/dist/web.js", "web/dist/web_bg.wasm"].iter().all(|f| std::path::Path::new(f).is_file()) {
        println!("cargo::rustc-cfg=web_bundle");
    }
}
