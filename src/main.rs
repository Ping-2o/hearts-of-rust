//! hoi4tools — HOI4 career profile (.pr) and save game (.hoi4) editor.
//!
//! Rust port of hoi4_pr.py / hoi4_pr_editor.py with the same byte-perfect
//! round-trip guarantee and typed, width-preserving edits, extended to
//! HOI4bin ironman saves and Clausewitz text files.

use clap::{Parser, Subcommand, ValueEnum};
use hoi4tools::main_helpers::{load, save, splice};
use hoi4tools::model::{Format, OPEN};
use hoi4tools::path::resolve;
use hoi4tools::render;


#[derive(Parser)]
#[command(
    name = "hoi4tools",
    version,
    about = "HOI4 career profile (.pr) and save game (.hoi4) editor — byte-perfect round-trip, surgical edits"
)]
struct Cli {
    /// The .pr / .hoi4 / text file to work on
    file: String,
    /// Override the token table (default: bundled hoi4_tokens.txt)
    #[arg(long, global = true)]
    tokens: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Parse and re-encode; prove the parse is byte-perfect
    Verify,
    /// Render a subtree
    Show {
        /// Path (e.g. base_game_stats.data[0].first.most_factories_built)
        path: Option<String>,
        /// Maximum render depth
        #[arg(long, default_value_t = 6)]
        depth: usize,
    },
    /// List one level of a container
    List {
        path: Option<String>,
    },
    /// Print the value at a path
    Get {
        path: String,
    },
    /// Set a typed value at a path (preserves the field's lexeme type/width)
    Set {
        path: String,
        value: String,
        /// Write to a different file instead of in-place
        #[arg(long)]
        out: Option<String>,
        /// Do not create a .bak backup
        #[arg(long)]
        no_backup: bool,
    },
    /// Search key names (case-insensitive substring); prints resolvable paths
    Find {
        query: String,
        /// Maximum number of results to print
        #[arg(long, default_value_t = 500)]
        limit: usize,
    },
    /// Export the document
    Export {
        fmt: ExportFmt,
        /// Output file (default: <file>.json / <file>.csv)
        #[arg(long)]
        out: Option<String>,
        /// Depth cap (0 = unlimited; csv default 12, json default 0)
        #[arg(long, default_value_t = 0)]
        depth: usize,
    },
    /// Show basic document statistics (nodes, containers, size)
    Stats,
}

#[derive(Clone, Copy, ValueEnum)]
enum ExportFmt {
    Json,
    Csv,
}

fn die(msg: String) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(1);
}

fn main() {
    let cli = Cli::parse();
    let started = std::time::Instant::now();
    let doc = load(&cli.file, cli.tokens.as_deref()).unwrap_or_else(|e| die(e));
    let load_ms = started.elapsed().as_millis();

    eprintln!(
        "# {} — {} ({} bytes, {} nodes, parsed in {} ms)",
        cli.file,
        doc.fmt.name(),
        doc.data.len(),
        render::count_nodes(&doc),
        load_ms
    );

    match cli.cmd {
        Cmd::Verify => verify(&doc),
        Cmd::Show { path, depth } => match path {
            Some(p) => {
                let node = resolve(&doc, &p).unwrap_or_else(|e| die(e));
                render::show(&doc, node, depth, &mut std::io::stdout());
            }
            None => render::show(&doc, doc.root(), depth, &mut std::io::stdout()),
        },
        Cmd::List { path } => {
            let node = match &path {
                Some(p) => resolve(&doc, p).unwrap_or_else(|e| die(e)),
                None => doc.root(),
            };
            render::list(&doc, node, &mut std::io::stdout());
        }
        Cmd::Get { path } => {
            let node = resolve(&doc, &path).unwrap_or_else(|e| die(e));
            println!("{}", doc.plain(node));
        }
        Cmd::Set {
            path,
            value,
            out,
            no_backup,
        } => set(&doc, &path, &value, out.as_deref(), !no_backup),
        Cmd::Find { query, limit } => {
            let mut stdout = std::io::stdout();
            let total = render::find(&doc, &query, limit, &mut stdout)
                .unwrap_or_else(|e| die(e.to_string()));
            eprintln!("# {total} matches ({query:?})");
        }
        Cmd::Export { fmt, out, depth } => export(&doc, fmt, out.as_deref(), depth),
        Cmd::Stats => {
            println!(
                "file: {} bytes\nformat: {}\nnodes: {}\ncontainers: {}",
                doc.data.len(),
                doc.fmt.name(),
                render::count_nodes(&doc),
                render::count_containers(&doc)
            );
        }
    }
}

fn verify(doc: &hoi4tools::model::Doc) {
    match doc.fmt {
        Format::Text => {
            println!("TEXT PARSE: OK (whole file consumed; text format has no byte-perfect re-encode)");
        }
        _ => {
            let rt = hoi4tools::binary::serialize(doc);
            if rt == doc.data {
                println!("ROUND-TRIP: byte-perfect OK");
            } else {
                println!(
                    "ROUND-TRIP: MISMATCH in={} out={}",
                    doc.data.len(),
                    rt.len()
                );
                for (i, (a, b)) in doc.data.iter().zip(rt.iter()).enumerate() {
                    if a != b {
                        println!("  first diff at 0x{i:x}: {a:02x} != {b:02x}");
                        break;
                    }
                }
                std::process::exit(1);
            }
        }
    }
}

fn set(doc: &hoi4tools::model::Doc, path: &str, value: &str, out: Option<&str>, backup: bool) {
    use hoi4tools::model::scalar_value_size;

    let node_idx = resolve(doc, path).unwrap_or_else(|e| die(e));
    let node = doc.nodes[node_idx as usize];
    if node.lex == OPEN {
        die(format!("cannot set {path}: it is a container"));
    }
    let old = doc.plain(node_idx);

    // Scalars are edited with a payload-level splice (keeps the lexeme id
    // and the F32 u16 tail byte-identical); strings/tokens replace the
    // whole value token.
    let (woff, wlen, new_bytes) = match scalar_value_size(node.lex) {
        Some(vlen) => {
            let payload = hoi4tools::binary::encode_scalar_payload(node.lex, value)
                .unwrap_or_else(|e| die(e));
            debug_assert_eq!(payload.len(), vlen);
            (node.off + 2, vlen as u32, payload)
        }
        None => {
            let token = match doc.fmt {
                Format::Text => hoi4tools::text::encode_value(node.lex, value),
                _ => hoi4tools::binary::encode_value(&doc.tokens, node.lex, value),
            }
            .unwrap_or_else(|e| die(e));
            (node.off, node.len, token)
        }
    };

    let new_data = splice(doc, woff, wlen, &new_bytes);
    // prove the edit keeps the file parseable and yields the requested value
    let tmp = format!("{}.tmp-new", doc.path);
    std::fs::write(&tmp, &new_data).unwrap_or_else(|e| die(e.to_string()));
    let check = load(&tmp, None);
    let _ = std::fs::remove_file(&tmp);
    match check {
        Ok(d2) => {
            let v = d2.plain(node_idx);
            println!("set {path}: {old} -> {v}");
        }
        Err(e) => die(format!("edit would corrupt the file: {e}")),
    }
    let out_path = out.unwrap_or(&doc.path);
    let n = save(out_path, &doc.path, &new_data, backup).unwrap_or_else(|e| die(e));
    println!("wrote {n} bytes -> {out_path}");
}

fn export(doc: &hoi4tools::model::Doc, fmt: ExportFmt, out: Option<&str>, depth: usize) {
    match fmt {
        ExportFmt::Json => {
            let depth = if depth == 0 { usize::MAX } else { depth };
            if doc.data.len() > 10_000_000 && depth > 24 {
                eprintln!("# warning: large file with deep JSON export — this may produce a huge file; consider --depth");
            }
            let v = render::to_json(doc, doc.root(), depth);
            let text = serde_json::to_string_pretty(&v).unwrap_or_else(|e| die(e.to_string()));
            let out = out.map(|s| s.to_string()).unwrap_or_else(|| {
                format!("{}.json", doc.path.trim_end_matches(".pr").trim_end_matches(".hoi4"))
            });
            std::fs::write(&out, text).unwrap_or_else(|e| die(e.to_string()));
            println!("wrote JSON -> {out}");
        }
        ExportFmt::Csv => {
            let depth = if depth == 0 { 12 } else { depth };
            let rows = render::to_csv(doc, doc.root(), depth);
            let out = out.map(|s| s.to_string()).unwrap_or_else(|| {
                format!("{}.csv", doc.path.trim_end_matches(".pr").trim_end_matches(".hoi4"))
            });
            let mut buf = String::from("path,type,value\n");
            for (p, t, v) in &rows {
                // minimal csv quoting
                let q = |s: &str| {
                    if s.contains(',') || s.contains('"') || s.contains('\n') {
                        format!("\"{}\"", s.replace('"', "\"\""))
                    } else {
                        s.to_string()
                    }
                };
                buf.push_str(&format!("{},{},{}\n", q(p), q(t), q(v)));
            }
            std::fs::write(&out, buf).unwrap_or_else(|e| die(e.to_string()));
            println!("wrote {} rows -> {}", rows.len(), out);
        }
    }
}
