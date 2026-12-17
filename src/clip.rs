//! Built-in AI: OpenAI's CLIP running inside the app with candle. It compares
//! each photo with short descriptions ("a photo of a beach", "an accidental
//! photo of the floor") to pick tags and spot junk. Three sizes are offered;
//! the chosen one is downloaded once and then works offline.

use crate::ai::AiAnswer;
use candle_core::{DType, Device, Tensor, D};
use candle_nn::VarBuilder;
use candle_transformers::models::clip::{self, text_model, vision_model, ClipConfig, ClipModel};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// One downloadable built-in model.
pub struct ModelSpec {
    pub id: &'static str,
    /// Plain name shown to the person.
    pub name: &'static str,
    /// The model's real name, for the curious.
    pub tech: &'static str,
    pub blurb: &'static str,
    pub mb: u64,
    /// Rough time per photo on a recent Mac, in seconds.
    pub secs: f32,
    url: &'static str,
    patch: usize,
    large: bool,
}

pub const MODELS: &[ModelSpec] = &[
    ModelSpec {
        id: "clip-vit-b32",
        name: "Fast",
        tech: "CLIP ViT-B/32",
        blurb: "Quick, good for big libraries",
        mb: 580,
        secs: 0.2,
        url: "https://huggingface.co/openai/clip-vit-base-patch32/resolve/refs%2Fpr%2F15/",
        patch: 32,
        large: false,
    },
    ModelSpec {
        id: "clip-vit-b16",
        name: "Balanced",
        tech: "CLIP ViT-B/16",
        blurb: "Notices more detail, still quick",
        mb: 570,
        secs: 0.5,
        url: "https://huggingface.co/openai/clip-vit-base-patch16/resolve/refs%2Fpr%2F10/",
        patch: 16,
        large: false,
    },
    ModelSpec {
        id: "clip-vit-l14",
        name: "Most accurate",
        tech: "CLIP ViT-L/14",
        blurb: "Best tags and judgement, slower",
        mb: 1630,
        secs: 1.5,
        url: "https://huggingface.co/openai/clip-vit-large-patch14/resolve/main/",
        patch: 14,
        large: true,
    },
];

const FILE_NAMES: &[&str] = &["tokenizer.json", "model.safetensors"];

/// The model with this id (the first one when unknown).
pub fn spec(id: &str) -> &'static ModelSpec {
    MODELS.iter().find(|m| m.id == id).unwrap_or(&MODELS[0])
}

fn config(m: &ModelSpec) -> ClipConfig {
    let mut c = ClipConfig::vit_base_patch32();
    c.vision_config.patch_size = m.patch;
    if m.large {
        c.text_config = text_model::ClipTextConfig {
            vocab_size: 49408,
            embed_dim: 768,
            activation: text_model::Activation::QuickGelu,
            intermediate_size: 3072,
            max_position_embeddings: 77,
            pad_with: None,
            num_hidden_layers: 12,
            num_attention_heads: 12,
            projection_dim: 768,
        };
        c.vision_config = vision_model::ClipVisionConfig {
            embed_dim: 1024,
            activation: text_model::Activation::QuickGelu,
            intermediate_size: 4096,
            num_hidden_layers: 24,
            num_attention_heads: 16,
            projection_dim: 768,
            num_channels: 3,
            image_size: 224,
            patch_size: 14,
        };
    }
    c
}

/// (tag, description the model compares the photo with)
pub const TAGS: &[(&str, &str)] = &[
    ("beach", "a photo of a beach"),
    ("mountains", "a photo of mountains"),
    ("city", "a photo of a city street"),
    ("nature", "a photo of a forest or nature"),
    ("food", "a photo of food on a plate"),
    ("dog", "a photo of a dog"),
    ("cat", "a photo of a cat"),
    ("people", "a photo of a group of people"),
    ("selfie", "a selfie of a person"),
    ("kids", "a photo of a child"),
    ("baby", "a photo of a baby"),
    ("party", "a photo of a party or celebration"),
    ("car", "a photo of a car"),
    ("sunset", "a photo of a sunset"),
    ("snow", "a photo of snow"),
    ("flowers", "a photo of flowers"),
    ("sport", "a photo of people doing sports"),
    ("concert", "a photo of a concert"),
    ("document", "a photo of a document with text"),
    ("receipt", "a photo of a receipt"),
    ("screenshot", "a screenshot of a phone screen"),
    ("meme", "a meme with text on it"),
    ("art", "a painting or artwork"),
    ("home", "a photo of a room inside a house"),
    ("travel", "a photo of a famous landmark"),
    ("water", "a photo of a lake or the sea"),
];

/// Good-photo descriptions first, then junk with the reason shown to the person.
pub const KEEP: &[&str] = &[
    "a beautiful photo",
    "a photo of friends or family",
    "a photo of a pet",
    "a photo of a landscape",
    "a photo of a special event",
    "a photo of a person smiling",
    "a scan of an important document or letter",
];
/// Junk kinds that can still matter (receipts, notes, screens): never more than "review".
const SOFT_JUNK: &[usize] = &[4, 6, 7];
pub const JUNK: &[(&str, &str)] = &[
    ("an accidental photo of the floor", "accidental shot of the floor or ground"),
    ("a blurry out of focus photo", "out of focus"),
    ("a completely black photo", "almost completely black"),
    ("a photo taken by accident inside a pocket", "taken by accident in a pocket or bag"),
    ("a photo of a receipt", "photo of a receipt, usually only needed briefly"),
    ("a photo of a parking garage sign", "photo of temporary information (parking spot)"),
    ("a photo of a whiteboard with notes", "photo of a whiteboard or notes"),
    ("a photo of a computer screen", "photo of a screen"),
    ("a meme image", "meme or forwarded picture"),
];

pub fn model_dir(id: &str) -> PathBuf {
    crate::storage::work_dir().join("models").join(spec(id).id)
}

/// Files only get their final name once fully downloaded, so being there is enough.
pub fn is_downloaded(id: &str) -> bool {
    FILE_NAMES.iter().all(|n| model_dir(id).join(n).is_file())
}

/// Delete a downloaded model to free its space.
pub fn remove(id: &str) -> Result<(), String> {
    std::fs::remove_dir_all(model_dir(id)).map_err(|e| e.to_string())
}

/// Download the model files with progress (bytes done, bytes total). A broken
/// download is simply started again.
pub fn download(id: &str, progress: &dyn Fn(u64, u64), cancel: &AtomicBool) -> Result<(), String> {
    let m = spec(id);
    let dir = model_dir(id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let agent = ureq::AgentBuilder::new().timeout_connect(std::time::Duration::from_secs(15)).build();
    let mut total = m.mb << 20;
    let mut done = 0u64;
    for name in FILE_NAMES {
        let dest = dir.join(name);
        if dest.is_file() {
            done += std::fs::metadata(&dest).map(|x| x.len()).unwrap_or(0);
            continue;
        }
        let resp = agent.get(&format!("{}{name}", m.url)).call().map_err(|e| format!("Download failed: {e}"))?;
        let expected: Option<u64> = resp.header("Content-Length").and_then(|v| v.parse().ok());
        if *name == "model.safetensors" {
            if let Some(len) = expected {
                total = done + len;
            }
        }
        let mut reader = resp.into_reader();
        let part = dir.join(format!("{name}.part"));
        let mut file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 1 << 16];
        let mut got = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(file);
                let _ = std::fs::remove_file(&part);
                return Err("Download cancelled".into());
            }
            let n = reader.read(&mut buf).map_err(|e| format!("Download interrupted: {e}"))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            got += n as u64;
            if got % (1 << 22) < n as u64 {
                progress(done + got, total.max(done + got));
            }
        }
        file.flush().map_err(|e| e.to_string())?;
        drop(file);
        if expected.map(|e| e != got).unwrap_or(got == 0) {
            let _ = std::fs::remove_file(&part);
            return Err(format!("{name}: the download was incomplete. Try again."));
        }
        std::fs::rename(&part, &dest).map_err(|e| e.to_string())?;
        done += got;
        progress(done, total.max(done));
    }
    Ok(())
}

pub struct LocalModel {
    model: ClipModel,
    device: Device,
    tag_emb: Tensor,
    judge_emb: Tensor,
    size: usize,
}

impl LocalModel {
    pub fn load(id: &str) -> Result<Self, String> {
        Self::load_from(&model_dir(id), id)
    }

    pub fn load_from(dir: &Path, id: &str) -> Result<Self, String> {
        let e = |x: candle_core::Error| x.to_string();
        let device = Device::Cpu;
        let config = config(spec(id));
        let weights = dir.join("model.safetensors");
        // SAFETY: the file is memory-mapped read-only and not changed while the app runs.
        let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[weights], DType::F32, &device) }.map_err(e)?;
        let model = ClipModel::new(vb, &config).map_err(e)?;
        let tokenizer = tokenizers::Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|x| x.to_string())?;

        let embed = |texts: Vec<&str>| -> Result<Tensor, String> {
            let ids = tokenize(&tokenizer, &texts, &device)?;
            let f = model.get_text_features(&ids).map_err(e)?;
            clip::div_l2_norm(&f).map_err(e)
        };
        let tag_emb = embed(TAGS.iter().map(|t| t.1).collect())?;
        let judge_emb = embed(KEEP.iter().copied().chain(JUNK.iter().map(|j| j.0)).collect())?;
        Ok(LocalModel { model, device, tag_emb, judge_emb, size: config.image_size })
    }

    fn image_tensor(&self, path: &Path) -> Result<Tensor, String> {
        let img = crate::scan::open_oriented(path).ok_or("Can't read this picture")?;
        let s = self.size as u32;
        let img = img.resize_to_fill(s, s, image::imageops::FilterType::Triangle).to_rgb8();
        let t = Tensor::from_vec(img.into_raw(), (self.size, self.size, 3), &self.device)
            .and_then(|t| t.permute((2, 0, 1)))
            .and_then(|t| t.to_dtype(DType::F32))
            .and_then(|t| t.affine(2. / 255., -1.))
            .and_then(|t| t.unsqueeze(0))
            .map_err(|e| e.to_string())?;
        Ok(t)
    }

    /// Probabilities of each description for this image (softmax over the set).
    fn probs(&self, img_emb: &Tensor, set: &Tensor) -> Result<Vec<f32>, String> {
        let logits = (img_emb.matmul(&set.t().map_err(|e| e.to_string())?).map_err(|e| e.to_string())? * 100.0).map_err(|e| e.to_string())?;
        let p = candle_nn::ops::softmax(&logits, D::Minus1).map_err(|e| e.to_string())?;
        p.squeeze(0).and_then(|t| t.to_vec1::<f32>()).map_err(|e| e.to_string())
    }

    pub fn analyse(&self, path: &Path) -> Result<AiAnswer, String> {
        let img = self.image_tensor(path)?;
        let f = self.model.get_image_features(&img).map_err(|e| e.to_string())?;
        let f = clip::div_l2_norm(&f).map_err(|e| e.to_string())?;
        let tag_p = self.probs(&f, &self.tag_emb)?;
        let judge_p = self.probs(&f, &self.judge_emb)?;
        Ok(interpret(&tag_p, &judge_p))
    }
}

/// Turn the model's probabilities into tags and a keep/delete/review verdict.
pub fn interpret(tag_p: &[f32], judge_p: &[f32]) -> AiAnswer {
    let mut order: Vec<usize> = (0..tag_p.len()).collect();
    order.sort_by(|a, b| tag_p[*b].total_cmp(&tag_p[*a]));
    let tags: Vec<String> = order
        .iter()
        .take(3)
        .filter(|&&i| tag_p[i] >= 0.12)
        .map(|&i| TAGS[i].0.to_string())
        .collect();
    let junk_p = &judge_p[KEEP.len()..];
    let junk_total: f32 = junk_p.iter().sum();
    let (top_j, top_p) = junk_p.iter().enumerate().fold((0, 0.0f32), |acc, (i, p)| if *p > acc.1 { (i, *p) } else { acc });
    let verdict = if junk_total > 0.7 && top_p > 0.35 && !SOFT_JUNK.contains(&top_j) {
        "delete"
    } else if junk_total > 0.5 {
        "review"
    } else {
        "keep"
    };
    let caption = if tags.is_empty() { String::new() } else { format!("Looks like: {}", tags.join(", ")) };
    AiAnswer {
        caption,
        tags,
        verdict: verdict.into(),
        reason: format!("{} ({:.0}% sure)", JUNK[top_j].1, junk_total * 100.0),
    }
}

fn tokenize(tok: &tokenizers::Tokenizer, texts: &[&str], device: &Device) -> Result<Tensor, String> {
    let pad = *tok.get_vocab(true).get("<|endoftext|>").ok_or("tokenizer has no end token")?;
    let mut rows = Vec::new();
    let mut max = 0;
    for t in texts {
        let ids = tok.encode(*t, true).map_err(|e| e.to_string())?.get_ids().to_vec();
        max = max.max(ids.len());
        rows.push(ids);
    }
    for r in rows.iter_mut() {
        r.resize(max, pad);
    }
    Tensor::new(rows, device).map_err(|e| e.to_string())
}
