//! Frozen-fixture parity test harness comparing the Rust crates (`cecil-schema`, `cecil-geom`,
//! `cecil-text`, `cecil-anim`, `cecil-audio-plan`, `cecil-ops`, `cecil-blocks`, `cecil-quality`,
//! `cecil-store`, `cecil-render-gpu`) against canonical frozen expected outputs.
//! Runs purely in Rust with no external runtime.

pub use cecil_anim;
pub use cecil_audio_plan;
pub use cecil_blocks;
pub use cecil_geom;
pub use cecil_ops;
pub use cecil_quality;
pub use cecil_schema;
pub use cecil_store;
pub use cecil_text;

use flate2::read::GzDecoder;
use serde_json::Value;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};

/// Return the repository root containing this Rust workspace.
pub fn repo_root() -> PathBuf {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("crates/cecil-parity should sit two levels under repo root")
        .to_path_buf()
}

/// Return the directory holding frozen parity fixtures (`crates/cecil-parity/fixtures`).
pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures")
}

/// Read and parse a plain JSON fixture relative to `crates/cecil-parity/fixtures/`.
pub fn read_fixture_json(rel: &str) -> Value {
    let path = fixtures_dir().join(rel);
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read fixture {}: {err}", path.display()));
    serde_json::from_str(&raw)
        .unwrap_or_else(|err| panic!("failed to parse JSON fixture {}: {err}", path.display()))
}

/// Read, gunzip, and parse a `.json.gz` fixture relative to `crates/cecil-parity/fixtures/`.
pub fn read_fixture_json_gz(rel: &str) -> Value {
    let path = fixtures_dir().join(rel);
    let file = File::open(&path)
        .unwrap_or_else(|err| panic!("failed to open gzip fixture {}: {err}", path.display()));
    let decoder = GzDecoder::new(BufReader::new(file));
    serde_json::from_reader(decoder).unwrap_or_else(|err| {
        panic!(
            "failed to parse gzip JSON fixture {}: {err}",
            path.display()
        )
    })
}

/// Compare two JSON values recursively, allowing a numeric tolerance `eps` for floating-point
/// values while requiring exact equality for booleans, strings, nulls, array lengths, and keys.
pub fn assert_json_approx_eq(
    left: &Value,
    right: &Value,
    eps: f64,
    path: &str,
) -> Result<(), String> {
    match (left, right) {
        (Value::Null, Value::Null) => Ok(()),
        (Value::Bool(a), Value::Bool(b)) if a == b => Ok(()),
        (Value::String(a), Value::String(b)) if a == b => Ok(()),
        (Value::Number(a), Value::Number(b)) => {
            let af = a
                .as_f64()
                .ok_or_else(|| format!("{path}: non-f64 left number {a}"))?;
            let bf = b
                .as_f64()
                .ok_or_else(|| format!("{path}: non-f64 right number {b}"))?;
            if (af - bf).abs() <= eps {
                Ok(())
            } else {
                Err(format!(
                    "{path}: number mismatch left={af} right={bf} (eps={eps})"
                ))
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return Err(format!(
                    "{path}: array len mismatch left={} right={}",
                    a.len(),
                    b.len()
                ));
            }
            for (idx, (la, rb)) in a.iter().zip(b.iter()).enumerate() {
                assert_json_approx_eq(la, rb, eps, &format!("{path}[{idx}]"))?;
            }
            Ok(())
        }
        (Value::Object(a), Value::Object(b)) => {
            if a.len() != b.len() {
                let mut left_only: Vec<&String> =
                    a.keys().filter(|k| !b.contains_key(*k)).collect();
                let mut right_only: Vec<&String> =
                    b.keys().filter(|k| !a.contains_key(*k)).collect();
                left_only.sort();
                right_only.sort();
                return Err(format!(
                    "{path}: object key count mismatch left={} right={} (left_only={left_only:?}, right_only={right_only:?})",
                    a.len(),
                    b.len()
                ));
            }
            for (k, la) in a {
                let Some(rb) = b.get(k) else {
                    return Err(format!("{path}.{k}: missing key on right side"));
                };
                assert_json_approx_eq(la, rb, eps, &format!("{path}.{k}"))?;
            }
            Ok(())
        }
        _ => Err(format!("{path}: value mismatch left={left} right={right}")),
    }
}
