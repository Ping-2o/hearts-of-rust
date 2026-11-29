use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=data/hoi4_tokens.txt");
    println!("cargo:rerun-if-env-changed=CW_TOKENS_FILE");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let out_file = out_dir.join("tokens_data.rs");

    let token_path = match env::var_os("CW_TOKENS_FILE") {
        Some(v) => {
            let p = PathBuf::from(v);
            p.is_file().then_some(p)
        }
        None => {
            let local = manifest_dir.join("data/hoi4_tokens.txt");
            local.is_file().then_some(local)
        }
    };

    let code = match token_path {
        Some(path) => {
            let canon = fs::canonicalize(&path).unwrap_or(path);
            let escaped = canon
                .to_string_lossy()
                .replace('\\', "\\\\")
                .replace('"', "\\\"");
            format!("pub const RAW_TOKENS: &str = include_str!(\"{escaped}\");\n")
        }
        None => "pub const RAW_TOKENS: &str = \"\";\n".to_string(),
    };

    fs::write(&out_file, code).expect("write tokens_data.rs");
}
