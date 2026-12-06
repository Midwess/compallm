use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    path::PathBuf,
};

fn main() -> io::Result<()> {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../llms");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("catalog_bundles.rs");
    let mut output = File::create(out)?;

    writeln!(output, "pub(super) const BUNDLES: &[(&str, &str)] = &[")?;
    for directory in ["models", "providers"] {
        let path = root.join(directory);
        println!("cargo:rerun-if-changed={}", path.display());
        let mut bundles = fs::read_dir(path)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()?;
        bundles.retain(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "yaml"));
        bundles.sort_unstable();
        for bundle in bundles {
            let name = bundle.strip_prefix(&root).expect("catalog path");
            writeln!(output, "    ({name:?}, include_str!({bundle:?})),")?;
        }
    }
    writeln!(output, "];")
}
