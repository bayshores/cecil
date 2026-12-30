//! What the tests of several modules share: a data folder that goes away with the test, a sample
//! project and one edit call.

use std::path::PathBuf;

use cecil_schema::create_document;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{AgentService, CallerContext, ServiceConfig, ToolResponse, ToolVerb};

pub(crate) struct TempWorkspace {
    pub(crate) dir: PathBuf,
}

impl TempWorkspace {
    pub(crate) fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "cecil-agent-test-{tag}-{}",
            &Uuid::new_v4().to_string()[..8]
        ));
        std::fs::create_dir_all(&dir).expect("create temp workspace");
        Self { dir }
    }

    pub(crate) fn service(&self) -> AgentService {
        let mut cfg = ServiceConfig::new(&self.dir);
        cfg.no_outside = true;
        AgentService::open(cfg).expect("open AgentService")
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(crate) async fn create_sample_project(svc: &AgentService, name: &str) -> String {
    let mut doc = create_document();
    doc.name = name.to_string();
    doc.scenes[0].width = 1280.0;
    doc.scenes[0].height = 720.0;
    doc.scenes[0].duration = 5.0;
    let created = svc
        .store()
        .create_project(doc, None)
        .await
        .expect("create project");
    svc.current_project()
        .set(Some(created.document.id.clone()))
        .expect("set current project");
    created.document.id
}

pub(crate) async fn edit_call(svc: &AgentService, input: Value) -> ToolResponse {
    let caller = CallerContext::for_channel("test");
    svc.call(ToolVerb::Edit, input, caller)
        .await
        .expect("edit call")
}

/// The person picked a sketched idea: the first stop of a new video is behind it.
pub(crate) async fn idea_picked(svc: &AgentService, project_id: &str) {
    let idea =
        |letter: &str| json!({ "letter": letter, "name": letter, "ops": [{ "op": "add_layer" }] });
    let round = json!({ "id": "T1", "kind": "sketch", "status": "picked", "pick": "A",
        "options": [idea("A"), idea("B")] });
    svc.agent_state()
        .update(project_id, |state| {
            state.extra.insert("tries".to_string(), json!([round]));
        })
        .await
        .expect("a picked idea");
}

/// Imports a picture from disk with no credit and puts it in the video: its media id.
pub(crate) async fn place_logo(ws: &TempWorkspace, svc: &AgentService, pid: &str) -> String {
    let file = ws.dir.join("logo.svg");
    let square = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="#fff"/></svg>"##;
    std::fs::write(&file, square).expect("svg");
    let made = crate::media_import::import_for_project(svc, &file, None, Some(pid.to_string()))
        .await
        .expect("import");
    let place = json!({ "op": "add_layer", "layerType": "image", "name": "Logo", "properties":
        { "src": made.record.src, "x": 250, "y": 20, "width": 40, "height": 40 } });
    let placed = edit_call(svc, json!({ "project": pid, "ops": [place] })).await;
    assert!(placed.ok, "{}", placed.text);
    made.record.id
}

/// One open project, called as its agent and as the person in the app.
pub(crate) struct Film {
    pub(crate) svc: AgentService,
    pub(crate) id: String,
    /// The folder the agent works in: one of cecil's own chat, once there is a chat.
    pub(crate) cwd: Option<String>,
    _ws: TempWorkspace,
}

impl Film {
    /// A briefed video of `seconds`, with the person's settings.
    pub(crate) async fn briefed(tag: &str, seconds: f64, settings: Value) -> Film {
        let ws = TempWorkspace::new(tag);
        let svc = ws.service();
        let id = create_sample_project(&svc, "Bell").await;
        let film = Film {
            svc,
            id,
            cwd: None,
            _ws: ws,
        };
        let set = film.person(
            ToolVerb::Project,
            json!({ "action": "settings", "settings": settings }),
        );
        assert!(set.await.ok);
        let long = json!([{ "op": "update_scene", "properties": { "duration": seconds } }]);
        assert!(film.edit(long).await.ok);
        let ask = format!("Make a {seconds} second film about a bell that wakes a village");
        let brief = film
            .agent(ToolVerb::Notes, json!({ "action": "brief", "ask": ask }))
            .await;
        assert!(brief.ok, "{}", brief.text);
        film
    }

    pub(crate) async fn call(
        &self,
        channel: &str,
        verb: ToolVerb,
        mut input: Value,
    ) -> ToolResponse {
        input["project"] = json!(self.id);
        let mut caller = CallerContext::for_channel(channel);
        caller.cwd = self.cwd.clone().filter(|_| channel == "mcp");
        self.svc.call(verb, input, caller).await.expect("an answer")
    }

    pub(crate) async fn agent(&self, verb: ToolVerb, input: Value) -> ToolResponse {
        self.call("mcp", verb, input).await
    }

    pub(crate) async fn person(&self, verb: ToolVerb, input: Value) -> ToolResponse {
        self.call("desktop", verb, input).await
    }

    pub(crate) async fn edit(&self, ops: Value) -> ToolResponse {
        self.agent(ToolVerb::Edit, json!({ "ops": ops })).await
    }

    /// The agent asks the person at a stop.
    pub(crate) async fn ask(&self, stop: &str) -> ToolResponse {
        let input = json!({ "action": "checkpoint", "id": stop, "fresh": "skipped" });
        self.agent(ToolVerb::Notes, input).await
    }

    /// Two sketched ideas shown to the person.
    pub(crate) async fn show_ideas(&self) -> ToolResponse {
        let idea = |name: &str, x: u32| {
            json!({ "name": name, "ops": [{ "op": "add_layer", "layerType": "rectangle",
                "name": name, "properties": { "x": x, "y": 80, "width": 200, "height": 200 } }] })
        };
        let round = json!({ "action": "tries", "kind": "sketch", "from": 0, "to": 1,
            "question": "Which idea do I build?",
            "options": [idea("The bell cracks", 80), idea("The rope burns", 600)] });
        self.agent(ToolVerb::Notes, round).await
    }

    pub(crate) async fn state(&self) -> cecil_store::AgentState {
        self.svc.agent_state().read(&self.id).await.expect("state")
    }
}
