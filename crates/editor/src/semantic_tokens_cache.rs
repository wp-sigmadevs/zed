use std::{
    fs,
    path::{Path, PathBuf},
};

use gpui::{FontStyle, FontWeight, HighlightStyle, Hsla};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) struct CachedHighlightStyle {
    pub color: Option<(f32, f32, f32, f32)>,
    pub background_color: Option<(f32, f32, f32, f32)>,
    pub font_weight: Option<f32>,
    pub font_style: Option<u8>,
}

impl From<HighlightStyle> for CachedHighlightStyle {
    fn from(style: HighlightStyle) -> Self {
        Self {
            color: style.color.map(|c| (c.h, c.s, c.l, c.a)),
            background_color: style.background_color.map(|c| (c.h, c.s, c.l, c.a)),
            font_weight: style.font_weight.map(|w| w.0),
            font_style: style.font_style.map(|s| match s {
                FontStyle::Normal => 0,
                FontStyle::Italic => 1,
                FontStyle::Oblique => 2,
            }),
        }
    }
}

impl From<&CachedHighlightStyle> for HighlightStyle {
    fn from(cached: &CachedHighlightStyle) -> Self {
        let mut style = HighlightStyle::default();
        style.color = cached
            .color
            .map(|(h, s, l, a)| Hsla { h, s, l, a });
        style.background_color = cached
            .background_color
            .map(|(h, s, l, a)| Hsla { h, s, l, a });
        style.font_weight = cached.font_weight.map(FontWeight);
        style.font_style = cached.font_style.map(|s| match s {
            1 => FontStyle::Italic,
            2 => FontStyle::Oblique,
            _ => FontStyle::Normal,
        });
        style
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct CachedSemanticToken {
    pub start: u32,
    pub end: u32,
    pub style_idx: u32,
    pub precedence: u32,
}

#[derive(Serialize, Deserialize)]
pub(super) struct CachedBufferSemanticTokens {
    pub content_hash: u64,
    pub theme_name: String,
    pub styles: Vec<CachedHighlightStyle>,
    pub tokens: Vec<CachedSemanticToken>,
}

pub(super) fn fnv1a_64(chunks: impl Iterator<Item = impl AsRef<[u8]>>) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for chunk in chunks {
        for &byte in chunk.as_ref() {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash
}

pub(super) fn cache_path_for(abs_path: &Path) -> PathBuf {
    let path_hash = fnv1a_64(std::iter::once(abs_path.to_string_lossy().as_bytes()));
    paths::data_dir()
        .join("zenith_semantic_cache")
        .join(format!("{path_hash:016x}.json"))
}

pub(super) fn load_cached_tokens(
    abs_path: &Path,
    content_hash: u64,
    theme_name: &str,
) -> Option<CachedBufferSemanticTokens> {
    let path = cache_path_for(abs_path);
    let bytes = fs::read(path).ok()?;
    let cached: CachedBufferSemanticTokens = serde_json::from_slice(&bytes).ok()?;
    if cached.content_hash == content_hash && cached.theme_name == theme_name {
        Some(cached)
    } else {
        None
    }
}

pub(super) fn save_cached_tokens(abs_path: &Path, cached: &CachedBufferSemanticTokens) {
    let path = cache_path_for(abs_path);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(bytes) = serde_json::to_vec(cached) {
        let _ = fs::write(path, bytes);
    }
}
