//! `cargo run -p torust-mobile --features bindgen --bin uniffi-bindgen -- generate
//! --library <libtorust_mobile.so> --language kotlin --out-dir <dir>`
fn main() {
    uniffi::uniffi_bindgen_main()
}
