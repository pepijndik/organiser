//! Organiser: tidy up photos, videos and documents.
//!
//! The core (model, scan, rules, ops, ai) has no UI code, so a future Android
//! front end can reuse it as is. `app` and `thumbs` are the egui front end.

pub mod ai;
pub mod app;
pub mod clip;
pub mod demo;
pub mod model;
pub mod ops;
pub mod phone;
pub mod rules;
pub mod scan;
pub mod storage;
mod anim;
pub mod thumbs;
mod theme;

pub use app::run;
