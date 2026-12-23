// Link-order hook for psoxide-pgo's +order variants: the driver names an
// ordering file only for that link.
fn main() {
    println!("cargo:rerun-if-env-changed=PSOXIDE_LINK_ORDER");
    if let Some(order) = std::env::var_os("PSOXIDE_LINK_ORDER") {
        println!("cargo:rustc-link-arg=--symbol-ordering-file={}", order.to_string_lossy());
    }
}
