//! What the agents used, for the Usage page: read when it opens, and again when there is more.

use cecil_agent::usage_report::{Ask, UsageReport, report};

use super::*;

/// Time between two looks at whether something was added.
const LOOK: Duration = Duration::from_secs(5);

/// The last seven days of all videos, and what was asked about.
#[derive(Clone, Debug)]
pub struct UsageRead {
    pub ask: Ask,
    pub week: Arc<UsageReport>,
    pub shown: Arc<UsageReport>,
}

pub(super) fn watch(ctx: &mut CommandCtx<'_>, ask: Option<Ask>) {
    let watch = ask.map(|ask| {
        let service = ctx.service.clone();
        let (queue, notify) = (Arc::clone(ctx.queue), ctx.notify.clone());
        let watch = ctx.rt.spawn(async move {
            let mut read = None;
            loop {
                let (service, ask, before) = (service.clone(), ask.clone(), read.clone());
                let look = tokio::task::spawn_blocking(move || {
                    let ledger = service.usage().ledger();
                    let now = chrono::Utc::now().timestamp_millis();
                    // A new day moves the days too.
                    let stamp = (ledger.stamp(), cecil_store::usage::day_of(now));
                    (before.as_ref() != Some(&stamp)).then(|| {
                        let week = Arc::new(report(ledger, &crate::settings_usage::week(), now));
                        let shown = Arc::new(report(ledger, &ask, now));
                        let read = UsageRead { ask, week, shown };
                        (stamp, LiveEvent::UsageChanged(read))
                    })
                });
                match look.await {
                    Ok(Some((stamp, event))) => {
                        read = Some(stamp);
                        push_event(&queue, &notify, event);
                    }
                    Ok(None) => {}
                    Err(_) => return,
                }
                tokio::time::sleep(LOOK).await;
            }
        });
        watch.abort_handle()
    });
    if let Some(before) = std::mem::replace(&mut ctx.state.usage_watch, watch) {
        before.abort();
    }
}
