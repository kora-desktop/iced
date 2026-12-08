fn main() {
    println!("cargo::rerun-if-changed=src/ios/signpost.c");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        cc::Build::new()
            .file("src/ios/signpost.c")
            .compile("iced_signpost");
    }
}
