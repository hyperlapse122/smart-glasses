use std::{env, fs, io::Write, path::Path};

fn collect(root: &Path, here: &Path, out: &mut fs::File) {
    let mut entries = fs::read_dir(here)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect(root, &path, out);
        } else if matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("cs" | "resc" | "json" | "repl" | "md" | "txt")
        ) {
            let name = path.strip_prefix(root).unwrap().to_str().unwrap();
            writeln!(
                out,
                "({name:?}, include_bytes!({:?}) as &[u8]),",
                path.to_str().unwrap()
            )
            .unwrap();
        }
    }
}
fn main() {
    let root = Path::new("../../assets/renode").canonicalize().unwrap();
    println!("cargo:rerun-if-changed={}", root.display());
    let mut out =
        fs::File::create(Path::new(&env::var_os("OUT_DIR").unwrap()).join("boards.rs")).unwrap();
    writeln!(out, "&[").unwrap();
    collect(&root, &root, &mut out);
    writeln!(out, "]").unwrap();
}
