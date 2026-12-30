//! What Antigravity used, from the small database it keeps for each conversation. A row of `steps`
//! is one thing that happened: the person's words, an answer of the model, a tool call. An answer
//! has its times and its numbers in `metadata`, and the model's name is in `gen_metadata`. Both are
//! protobuf without a published description, so what is not where it is expected is left out.

use std::io::{Error, Result};
use std::path::Path;
use std::process::{Command, Stdio};

use cecil_store::usage::Tokens;

use crate::usage_logs::{LogReader, Said, Step};

const ASKED: u64 = 14;
const ANSWER: u64 = 15;
/// More than any row with numbers has.
const MAX_BLOB: usize = 1_000_000;

/// One row: its place, its kind and its data.
type Row = (u64, u64, Vec<u8>);

/// Asks the database, and never changes it.
fn ask(path: &Path, sql: &str) -> Result<Vec<Row>> {
    let mut plain = String::new();
    for byte in path.to_string_lossy().bytes() {
        match byte {
            b'%' | b'?' | b'#' => plain += &format!("%{byte:02X}"),
            _ => plain.push(byte as char),
        }
    }
    let mut beside = path.as_os_str().to_owned();
    beside.push("-wal");
    // Without that file nobody writes, and a plain look would have to make one.
    let how = match Path::new(&beside).exists() {
        true => "mode=ro",
        false => "immutable=1",
    };
    let output = Command::new("sqlite3")
        .args(["-batch", "-init", "/dev/null", "-noheader", "-list"])
        .arg(format!("file:{plain}?{how}"))
        .arg(sql)
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(Error::other("the conversation could not be read"));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text.lines().filter_map(row_of).collect())
}

fn row_of(line: &str) -> Option<Row> {
    let mut parts = line.split('|');
    let (idx, kind) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let hex = parts.next()?.as_bytes();
    let bytes = hex.chunks(2).map(cecil_schema::color::hex_byte);
    let data = bytes.collect::<Option<Vec<u8>>>()?;
    Some((idx, kind, data))
}

enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

fn number_at(data: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let byte = *data.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 127) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    None
}

/// The first value of a field.
fn field(data: &[u8], wanted: u64) -> Option<Value<'_>> {
    let mut at = 0;
    while at < data.len() {
        let key = number_at(data, &mut at)?;
        let value = match key & 7 {
            0 => Value::Number(number_at(data, &mut at)?),
            kind => {
                let size = match kind {
                    1 => 8,
                    2 => usize::try_from(number_at(data, &mut at)?).ok()?,
                    5 => 4,
                    _ => return None,
                };
                let end = at.checked_add(size)?;
                let bytes = data.get(at..end)?;
                at = end;
                Value::Bytes(bytes)
            }
        };
        if key >> 3 == wanted {
            return Some(value);
        }
    }
    None
}

fn bytes(data: &[u8], wanted: u64) -> Option<&[u8]> {
    match field(data, wanted)? {
        Value::Bytes(bytes) => Some(bytes),
        Value::Number(_) => None,
    }
}

/// A number, which is not written when it is 0.
fn number(data: &[u8], wanted: u64) -> u64 {
    match field(data, wanted) {
        Some(Value::Number(number)) => number,
        _ => 0,
    }
}

/// When a step began, in ms since 1970.
fn begun(metadata: &[u8]) -> Option<i64> {
    let time = bytes(metadata, 1)?;
    let ms = number(time, 1) * 1000 + number(time, 2) / 1_000_000;
    i64::try_from(ms).ok()
}

/// Cached input is counted beside the input, and thinking inside the output.
fn tokens(metadata: &[u8]) -> Option<Tokens> {
    let used = bytes(metadata, 9)?;
    Some(Tokens {
        new_input: number(used, 2),
        output: number(used, 3),
        cache_read: number(used, 5),
        ..Tokens::default()
    })
}

/// Which row of `gen_metadata` belongs to an answer.
fn model_row(metadata: &[u8]) -> u64 {
    bytes(metadata, 20).map_or(0, |place| number(place, 3))
}

fn models(path: &Path, answers: &[u64]) -> Result<Vec<(u64, String)>> {
    let wanted: Vec<String> = answers.iter().map(u64::to_string).collect();
    let wanted = wanted.join(",");
    let rows = ask(
        path,
        &format!(
            "select idx, 0, hex(data) from gen_metadata \
             where idx in ({wanted}) and length(data) < {MAX_BLOB}"
        ),
    )?;
    let name = |(idx, _, data): Row| {
        let name = bytes(bytes(&data, 1)?, 19)?;
        Some((idx, String::from_utf8(name.to_vec()).ok()?))
    };
    Ok(rows.into_iter().filter_map(name).collect())
}

/// The step with which the message began that was going on at `at`.
pub(crate) fn start_of_message(path: &Path, at: i64) -> Result<u64> {
    let sql = format!(
        "select idx, step_type, hex(metadata) from steps \
         where step_type = {ASKED} and length(metadata) < {MAX_BLOB} order by idx desc"
    );
    let rows = ask(path, &sql)?;
    let mut rows = rows.into_iter();
    let started = rows.find(|(_, _, data)| begun(data).is_some_and(|begun| begun <= at));
    Ok(started.map_or(0, |(idx, ..)| idx))
}

/// Reads the steps from `next` on and gives the one to go on with. The last answer is left for the
/// next time while it has no numbers yet.
pub(crate) fn read_on(
    path: &Path,
    next: u64,
    reader: &mut LogReader,
    out: &mut Vec<Said>,
) -> Result<u64> {
    let sql = format!(
        "select idx, step_type, hex(metadata) from steps where idx >= {next} \
         and step_type in ({ASKED}, {ANSWER}) and length(metadata) < {MAX_BLOB} order by idx"
    );
    let mut rows = ask(path, &sql)?;
    let unfinished = |(_, kind, data): &Row| *kind == ANSWER && tokens(data).is_none();
    // The answer before it is over.
    let running = rows.pop_if(|row| unfinished(row));
    let running = running.and_then(|(.., data)| begun(&data));
    let Some((last, ..)) = rows.last() else {
        if let Some(at) = running {
            reader.close(at, out);
        }
        return Ok(next);
    };
    let after = last + 1;
    let answers = rows.iter().filter(|(_, kind, _)| *kind == ANSWER);
    let answers: Vec<u64> = answers.map(|(.., data)| model_row(data)).collect();
    let models = match answers.is_empty() {
        true => Vec::new(),
        false => models(path, &answers)?,
    };
    for (idx, kind, data) in rows {
        let Some(at) = begun(&data) else { continue };
        reader.close(at, out);
        if kind == ASKED {
            out.push(Said::Asked);
        } else if let Some(tokens) = tokens(&data) {
            let row = model_row(&data);
            let model = models.iter().find(|(of, _)| *of == row);
            let step = Step {
                from: at,
                model: model.map(|(_, name)| name.clone()),
                tokens,
                ..Step::default()
            };
            reader.begin(idx.to_string(), step);
        }
    }
    if let Some(at) = running {
        reader.close(at, out);
    }
    Ok(after)
}
