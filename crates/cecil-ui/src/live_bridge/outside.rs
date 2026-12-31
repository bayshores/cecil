//! A message for an agent that works on the video outside the app, such as one in a terminal: it
//! gets the message with its next call. When it ends its turn without reading it, the app's own
//! agent answers.

use cecil_agent::chat::ChatThread;

use super::chat::start_agent_run;
use super::*;

/// Marks a line of the inbox that waits for such an agent.
pub(super) const WAITS: &str = "waitsForOutside";
/// How often it is looked at whether that agent still works.
const LOOK_EVERY: Duration = Duration::from_secs(3);

/// What the app says about such a message.
pub(super) fn gets_it(label: &str) -> String {
    format!("I passed this to {label}.")
}

/// The agent that works on `project` outside the app, while the app's own (`thread`) does not.
pub(super) fn agent_on(
    service: &AgentService,
    thread: &ChatThread,
    project: &str,
) -> Option<String> {
    if thread.state.is_alive() {
        return None;
    }
    let own_done = at_work::own_done(Some(thread));
    let apps = [
        ProviderKind::ClaudeCode,
        ProviderKind::Codex,
        ProviderKind::Agy,
    ];
    let busy = |app: &ProviderKind| service.terminal_works(project, *app) == Some(true);
    if let Some(app) = apps.into_iter().find(busy) {
        return Some(format!("{} in Terminal", app.label()));
    }
    // One whose log cecil does not read: it called a moment ago.
    let now = i64::try_from(now_epoch_ms()).unwrap_or(i64::MAX);
    let live = service.crew().snapshot().live;
    let here = at_work::agents_on(&live, Some(project), now).into_iter();
    here.filter(|agent| at_work::works(agent, own_done))
        .map(|agent| ProviderKind::parse(&agent.kind))
        .find(|app| app.is_none_or(|app| service.terminal_works(project, app).is_none()))
        .map(|app| {
            app.map_or("your other agent", ProviderKind::label)
                .to_string()
        })
}

fn waits(line: &Value) -> bool {
    line[WAITS] == true
}

/// Waits until the message was read, or that agent is done. Then the app's own agent gets it.
pub(super) fn answer_if_unread(
    service: &AgentService,
    rt: &tokio::runtime::Handle,
    project: &str,
    queue: &Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: &broadcast::Sender<()>,
) {
    let (service, project) = (service.clone(), project.to_string());
    let (own_rt, queue, notify) = (rt.clone(), Arc::clone(queue), notify.clone());
    rt.spawn(async move {
        loop {
            tokio::time::sleep(LOOK_EVERY).await;
            match answer_now(&service, &own_rt, &project, &queue, &notify).await {
                Ok(true) => return,
                Ok(false) => {}
                Err(why) => {
                    push_event(&queue, &notify, LiveEvent::ErrorFlash(why));
                    return;
                }
            }
        }
    });
}

/// Whether nothing is left to wait for.
pub(super) async fn answer_now(
    service: &AgentService,
    rt: &tokio::runtime::Handle,
    project: &str,
    queue: &Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: &broadcast::Sender<()>,
) -> Result<bool, String> {
    let failed = |why: &dyn std::fmt::Display| format!("Could not read your message: {why}");
    let states = service.agent_state();
    let state = states.read(project).await.map_err(|e| failed(&e))?;
    if !state.inbox.iter().any(waits) {
        return Ok(true);
    }
    let thread = service.chat().thread_for_project(service, project).await;
    let Some(thread) = thread.map_err(|e| failed(&e))? else {
        return Ok(true);
    };
    // The app's own agent reads the inbox itself while it works.
    if thread.state.is_alive() || agent_on(service, &thread, project).is_some() {
        return Ok(false);
    }
    let taken = states.update(project, |state| {
        let inbox = std::mem::take(&mut state.inbox);
        let (unread, kept): (Vec<Value>, Vec<Value>) = inbox.into_iter().partition(waits);
        state.inbox = kept;
        unread
    });
    let unread = taken.await.map_err(|e| failed(&e))?;
    let words: Vec<&str> = unread.iter().filter_map(|l| l["text"].as_str()).collect();
    if !words.is_empty() {
        start_agent_run(service, rt, &thread, &words.join("\n\n"), queue, notify).await?;
    }
    Ok(true)
}
