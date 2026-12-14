//! Server → UI event bus (toasts, job progress, presence, desktop session changes).
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct Events {
    tx: broadcast::Sender<Value>,
}

impl Default for Events {
    fn default() -> Self {
        Self::new()
    }
}

impl Events {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(1024);
        Self { tx }
    }
    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.tx.subscribe()
    }
    pub fn emit<T: Serialize>(&self, kind: &str, data: T) {
        let _ = self.tx.send(json!({ "type": kind, "data": data }));
    }
    pub fn toast(&self, level: &str, title: &str, body: &str) {
        self.emit("toast", json!({ "level": level, "title": title, "body": body }));
    }
}
