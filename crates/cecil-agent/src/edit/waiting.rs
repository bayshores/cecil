//! Ops put off because a cut-out is still being made, and what goes with them.

use cecil_schema::Document;
use serde_json::{Value, json};

/// A cut_out put off while its cut-out is still being made: its number, the answer, and the
/// numbers of the ops that use what it makes.
pub(super) struct Waiting {
    pub number: usize,
    pub message: String,
    pub with: std::collections::BTreeSet<usize>,
}

/// How far an edit was before an op that became several with a cut_out in it, such as an effect.
/// It is saved whole or not at all, so a cut_out put off takes the ops before it back too.
pub(super) struct Before {
    pub number: usize,
    pub document: Document,
    pub applied: usize,
    pub notes: usize,
    pub reports: usize,
}

/// Whether op `idx` is the first of several from one op, with a cut_out that may be put off.
pub(super) fn starts_whole(operations: &[Value], sources: &[usize], idx: usize) -> bool {
    let number = sources.get(idx);
    let first = idx == 0 || sources.get(idx - 1) != number;
    let same =
        || (sources.iter().zip(operations).skip(idx)).take_while(|(n, _)| Some(*n) == number);
    first && same().count() > 1 && same().any(|(_, op)| op["type"] == "cut_out")
}

/// The receipt's `deferred` (`deferredReceipt`): each cut_out put off and why, and every op
/// number to send again, ascending.
pub(crate) fn deferred_receipt(deferred: &[(Vec<usize>, String)]) -> (Vec<Value>, Vec<usize>) {
    let shown = deferred
        .iter()
        .map(|(ops, message)| {
            let head = message.split(';').next().unwrap_or(message);
            let later = message
                .split_once("Send the same edit again")
                .and_then(|(_, rest)| rest.split_once(':'))
                .filter(|(when, _)| when.starts_with(" in "))
                .map_or(" in a minute", |(when, _)| when);
            let (were, them) = if ops.len() == 1 {
                ("This op was", "it")
            } else {
                ("These ops were", "them")
            };
            json!({
                "ops": ops,
                "why": format!("{head}. {were} not applied (the other ops of the edit were saved). Send {them} again{later}: the finished cut-out is kept, so it then answers at once."),
            })
        })
        .collect();
    let mut indexes: Vec<usize> = deferred.iter().flat_map(|(ops, _)| ops.clone()).collect();
    indexes.sort_unstable();
    indexes.dedup();
    (shown, indexes)
}
