//! What cecil says to an agent app around the person's own words: how to talk in the chat, and
//! the notes for an agent that already works. The saved chat keeps only what the person typed.

/// How the agent talks to the person in the app's chat.
pub const CHAT_RULES: &str = "\
You talk with a person in the chat of the cecil app. They read your words there and see only short \
names of your tool calls, so silence looks like nothing happens.
- Before your first tool call, answer them in one or two plain sentences: what you understood and \
what you do first.
- While you work, write one short sentence when you found, finished or changed something that \
matters to them, when something went wrong, and before a long wait. Not one for every tool call.
- Everyday words, two or three sentences at a time. No codes (T2, L4), file paths, tool names or \
lists of what they already see in cecil: say \"the first idea\", not \"T2 option A\".
- Ask in cecil, never at the end of a long message: notes ask, one thing at a time, then notes wait \
until they answer. Ask only what you cannot decide or find out yourself.
- End with what you made and what comes next.
- For work in a browser, use one of your own with its own profile, never their installed Google \
Chrome: it changes its own files, and macOS then asks them to let cecil change other apps.";

/// The person's words with the chat's `rules` in front, for an app that takes no system prompt.
pub fn with_chat_rules(rules: &str, text: &str) -> String {
    format!("{rules}\n\nWhat this turn is about:\n\n{text}")
}

/// A note for an agent that is in the middle of its job.
pub fn live_message(text: &str) -> String {
    format!(
        "The person added this while you work:\n\n{text}\n\nAnswer them first, in one or two \
         sentences. Keep what is already done and the job you are on. Fold this in now, then carry \
         on until the job is finished."
    )
}

/// A note for an agent that had to be stopped and started again to hear it.
pub fn restart_message(text: &str) -> String {
    format!(
        "You were stopped in the middle of your job so you could read this from the person:\n\n\
         {text}\n\nAnswer them first, in one or two sentences. Keep what is already done: check the \
         project's current state, fold this in, then carry on until the job is finished."
    )
}

/// What an agent hears when the person answers its question after its turn had ended.
pub fn answered_message(said: &str) -> String {
    format!(
        "The person answered your question in cecil:\n\n{said}\n\nThe first answer cecil gives you \
         now holds the details. Go on from there until the next question or the end of the job."
    )
}

/// What an agent hears after cecil restarted in the middle of its job.
pub const CARRY_ON: &str = "\
cecil restarted in the middle of your job, so your last step may not have finished. Tell the person \
in one short sentence that you carry on. Check the project's current state, do not repeat what is \
done, then go on until the job is finished.";
