//! Optional AI. Two engines, both on this computer:
//! - "builtin": a CLIP model running inside the app (see `clip`).
//! - "ollama": a larger vision model served by Ollama on localhost.
//! Without either, the built-in rules still work.

use base64::Engine;
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct AiAnswer {
    pub caption: String,
    pub tags: Vec<String>,
    /// "keep", "delete" or "review".
    pub verdict: String,
    pub reason: String,
}

pub enum AiMsg {
    Answer { id: u64, answer: AiAnswer },
    Failed { id: u64, error: String },
    Status(String),
    Idle,
}

#[derive(Deserialize)]
struct Tags {
    models: Vec<ModelInfo>,
}
#[derive(Deserialize)]
struct ModelInfo {
    name: String,
}

#[derive(Deserialize)]
struct Generate {
    response: String,
}

#[derive(Deserialize, Default)]
struct Verdict {
    #[serde(default)]
    caption: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    verdict: String,
    #[serde(default)]
    reason: String,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(3)).timeout(Duration::from_secs(180)).build()
}

pub fn is_local(endpoint: &str) -> bool {
    let e = endpoint.trim_start_matches("http://").trim_start_matches("https://");
    e.starts_with("localhost") || e.starts_with("127.0.0.1") || e.starts_with("[::1]")
}

/// List installed models, which also proves the server answers.
pub fn list_models(endpoint: &str) -> Result<Vec<String>, String> {
    let url = format!("{}/api/tags", endpoint.trim_end_matches('/'));
    let t: Tags = agent()
        .get(&url)
        .call()
        .map_err(|e| format!("No answer from {endpoint}: {e}"))?
        .into_json()
        .map_err(|e| e.to_string())?;
    Ok(t.models.into_iter().map(|m| m.name).collect())
}

const PROMPT: &str = "You help someone tidy up their personal photo library. Look at this picture and reply \
with JSON only, in this shape: {\"caption\": \"one short sentence\", \"tags\": [\"up to 6 lowercase one-word tags \
such as people, beach, food, document, pet, city, nature, receipt, meme\"], \"verdict\": \"keep\" or \"delete\" or \
\"review\", \"reason\": \"a few words\"}. Say delete only for accidental shots (pocket, floor, finger over lens), \
badly blurred or black pictures, photos of temporary information (parking spots, receipts, whiteboards) or junk \
images. Say keep for anything with people, pets, events or places. Say review when unsure.";

pub fn ask_about_image(endpoint: &str, model: &str, path: &PathBuf) -> Result<AiAnswer, String> {
    let img = crate::scan::open_oriented(path).ok_or("Can't read this picture")?;
    let small = img.thumbnail(640, 640).to_rgb8();
    let mut jpeg = Vec::new();
    small
        .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
        .map_err(|e| e.to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg);
    let body = serde_json::json!({
        "model": model,
        "prompt": PROMPT,
        "images": [b64],
        "stream": false,
        "format": "json",
        "options": {"temperature": 0.1}
    });
    let url = format!("{}/api/generate", endpoint.trim_end_matches('/'));
    let g: Generate = agent()
        .post(&url)
        .send_json(body)
        .map_err(|e| format!("AI request failed: {e}"))?
        .into_json()
        .map_err(|e| e.to_string())?;
    let v: Verdict = serde_json::from_str(g.response.trim()).map_err(|_| format!("Unexpected AI answer: {}", g.response))?;
    let verdict = match v.verdict.to_lowercase().as_str() {
        "delete" | "trash" | "remove" => "delete",
        "keep" => "keep",
        _ => "review",
    }
    .to_string();
    Ok(AiAnswer {
        caption: v.caption,
        tags: v
            .tags
            .into_iter()
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty() && t.len() < 30)
            .take(6)
            .collect(),
        verdict,
        reason: v.reason,
    })
}

/// Background worker: send it (id, path) jobs, read answers from the returned receiver.
pub struct AiWorker {
    pub jobs: Sender<(u64, PathBuf)>,
    pub answers: Receiver<AiMsg>,
}

pub fn spawn_worker(engine: String, endpoint: String, model: String, repaint: Arc<dyn Fn() + Send + Sync>) -> AiWorker {
    let (jtx, jrx) = std::sync::mpsc::channel::<(u64, PathBuf)>();
    let (atx, arx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut local: Option<crate::clip::LocalModel> = None;
        let mut load_error: Option<String> = None;
        while let Ok((id, path)) = jrx.recv() {
            let result = if engine == "builtin" {
                if local.is_none() && load_error.is_none() {
                    if !crate::clip::is_downloaded(&model) {
                        load_error = Some("Download the built-in AI model first (Settings)".into());
                    } else {
                        let _ = atx.send(AiMsg::Status(format!("Loading {}…", crate::clip::spec(&model).tech)));
                        repaint();
                        match crate::clip::LocalModel::load(&model) {
                            Ok(m) => local = Some(m),
                            Err(e) => load_error = Some(format!("Could not load the model: {e}")),
                        }
                    }
                }
                match (&local, &load_error) {
                    (Some(m), _) => m.analyse(&path),
                    (None, Some(e)) => Err(e.clone()),
                    (None, None) => Err("Model not loaded".into()),
                }
            } else {
                ask_about_image(&endpoint, &model, &path)
            };
            let msg = match result {
                Ok(answer) => AiMsg::Answer { id, answer },
                Err(error) => AiMsg::Failed { id, error },
            };
            if atx.send(msg).is_err() {
                break;
            }
            repaint();
        }
        let _ = atx.send(AiMsg::Idle);
    });
    AiWorker { jobs: jtx, answers: arx }
}
