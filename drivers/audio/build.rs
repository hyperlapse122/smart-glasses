fn main() {
    println!("cargo:rerun-if-changed=cpp");
    let mut cc = cc::Build::new();
    cc.include("cpp/liblc3")
        .file("cpp/even_lc3.c")
        .file("cpp/packet.c")
        .flag_if_supported("-ffp-contract=off")
        .flag_if_supported("-U__ARM_NEON");
    for name in [
        "attdet", "bits", "bwdet", "energy", "lc3", "ltpf", "mdct", "plc", "sns", "spec", "tables",
        "tns",
    ] {
        cc.file(format!("cpp/liblc3/{name}.c"));
    }
    cc.compile("even_lc3");
}
