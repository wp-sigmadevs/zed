//! Line-based `.env` syntax highlighter.
//!
//! `.env` files are line-oriented: a value ends at the newline, so nested or
//! unmatched quotes (such as `CRON_SECRET="node -e "console.log(...)""`) must
//! never bleed into subsequent lines.

use std::{ops::Range, time::Duration};

use editor::{Editor, EditorEvent, HighlightKey};
use gpui::{App, AppContext as _, Context, Task};
use language::{Anchor, BufferSnapshot};
use settings::SettingsStore;
use theme::ActiveTheme as _;
use util::ResultExt as _;

const MAX_HIGHLIGHT_BYTES: usize = 512 * 1024;
const TOKEN_NAMES: [&str; 6] = [
    "comment", "keyword", "variable", "operator", "string", "number",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum TokenClass {
    Comment = 0,
    Keyword = 1,
    Variable = 2,
    Operator = 3,
    String = 4,
    Number = 5,
}

pub fn init(cx: &mut App) {
    cx.observe_new(|editor: &mut Editor, _, cx| {
        if !editor.mode().is_full() {
            return;
        }
        install(editor, cx);
    })
    .detach();
}

fn is_env_editor(editor: &Editor, cx: &App) -> bool {
    let Some(buffer) = editor.buffer().read(cx).as_singleton() else {
        return false;
    };
    let buffer = buffer.read(cx);
    if buffer
        .language()
        .is_some_and(|language| language.name() == "Env")
    {
        return true;
    }
    buffer.file().is_some_and(|file| {
        let name = file.file_name(cx);
        name == ".env" || name.starts_with(".env.")
    })
}

fn install(editor: &Editor, cx: &mut Context<Editor>) {
    let mut pending = Task::ready(());
    cx.subscribe_self(move |editor, event: &EditorEvent, cx| {
        if matches!(event, EditorEvent::BufferEdited | EditorEvent::Reparsed(_)) {
            drop(std::mem::replace(
                &mut pending,
                schedule_highlight(editor, cx),
            ));
        }
    })
    .detach();
    let mut pending_theme = Task::ready(());
    cx.observe_global::<SettingsStore>(move |editor, cx| {
        drop(std::mem::replace(
            &mut pending_theme,
            schedule_highlight(editor, cx),
        ));
    })
    .detach();
    schedule_highlight(editor, cx).detach();
}

fn schedule_highlight(editor: &Editor, cx: &mut Context<Editor>) -> Task<()> {
    if !is_env_editor(editor, cx) {
        return Task::ready(());
    }
    let Some(buffer) = editor.buffer().read(cx).as_singleton() else {
        return Task::ready(());
    };
    let snapshot = buffer.read(cx).snapshot();
    cx.spawn(async move |editor, cx| {
        cx.background_executor()
            .timer(Duration::from_millis(40))
            .await;
        let (snapshot, spans) = cx
            .background_spawn(async move {
                let spans = if snapshot.len() > MAX_HIGHLIGHT_BYTES {
                    Vec::new()
                } else {
                    highlight_env_text(&snapshot.text())
                };
                (snapshot, spans)
            })
            .await;
        editor
            .update(cx, |editor, cx| {
                let anchors = spans
                    .into_iter()
                    .map(|(range, class)| {
                        (
                            snapshot.anchor_after(range.start)..snapshot.anchor_before(range.end),
                            class,
                        )
                    })
                    .collect();
                apply_highlights(editor, &snapshot, anchors, cx);
            })
            .log_err();
    })
}

fn apply_highlights(
    editor: &mut Editor,
    _snapshot: &BufferSnapshot,
    spans: Vec<(Range<Anchor>, TokenClass)>,
    cx: &mut Context<Editor>,
) {
    let syntax = cx.theme().syntax().clone();
    let multibuffer_snapshot = editor.buffer().read(cx).snapshot(cx);
    for (class_ix, name) in TOKEN_NAMES.iter().enumerate() {
        let key = HighlightKey::ZenithEnv(class_ix);
        let Some(style) = syntax.style_for_name(name) else {
            editor.clear_highlights(key, cx);
            continue;
        };
        let ranges: Vec<_> = spans
            .iter()
            .filter(|(_, class)| *class as usize == class_ix)
            .filter_map(|(range, _)| {
                let start = multibuffer_snapshot.anchor_in_excerpt(range.start)?;
                let end = multibuffer_snapshot.anchor_in_excerpt(range.end)?;
                Some(start..end)
            })
            .collect();
        if ranges.is_empty() {
            editor.clear_highlights(key, cx);
        } else {
            editor.highlight_text(key, ranges, style, cx);
        }
    }
}

fn highlight_env_text(text: &str) -> Vec<(Range<usize>, TokenClass)> {
    let mut spans = Vec::new();
    let mut offset = 0;
    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        highlight_env_line(line, offset, &mut spans);
        offset += raw_line.len() + 1;
    }
    spans
}

fn highlight_env_line(line: &str, base: usize, spans: &mut Vec<(Range<usize>, TokenClass)>) {
    let trimmed_start = line.len() - line.trim_start_matches([' ', '\t']).len();
    let rest = &line[trimmed_start..];
    if rest.is_empty() {
        return;
    }
    if rest.starts_with('#') {
        spans.push((base + trimmed_start..base + line.len(), TokenClass::Comment));
        return;
    }
    let mut cursor = trimmed_start;
    if let Some(after_export) = rest.strip_prefix("export")
        && after_export.starts_with([' ', '\t'])
    {
        spans.push((base + cursor..base + cursor + 6, TokenClass::Keyword));
        cursor += 6;
        let ws = after_export.len() - after_export.trim_start_matches([' ', '\t']).len();
        cursor += ws;
    }
    let after_prefix = &line[cursor..];
    let Some(eq_rel) = after_prefix.find('=') else {
        return;
    };
    let key_raw = &after_prefix[..eq_rel];
    let key_trimmed = key_raw.trim_end_matches([' ', '\t']);
    if !key_trimmed.is_empty() {
        spans.push((
            base + cursor..base + cursor + key_trimmed.len(),
            TokenClass::Variable,
        ));
    }
    let eq_pos = cursor + eq_rel;
    spans.push((base + eq_pos..base + eq_pos + 1, TokenClass::Operator));

    let val_raw = &line[eq_pos + 1..];
    let val_ws = val_raw.len() - val_raw.trim_start_matches([' ', '\t']).len();
    let val_start = eq_pos + 1 + val_ws;
    let val = &line[val_start..];
    if val.is_empty() {
        return;
    }
    if val.starts_with('"') || val.starts_with('\'') {
        let val_trimmed = val.trim_end_matches([' ', '\t']);
        if !val_trimmed.is_empty() {
            spans.push((
                base + val_start..base + val_start + val_trimmed.len(),
                TokenClass::String,
            ));
        }
        return;
    }
    // Unquoted value: an inline ` #` starts a trailing comment.
    let (value_part, comment_part) = split_inline_comment(val);
    let value_trimmed = value_part.trim_end_matches([' ', '\t']);
    if !value_trimmed.is_empty() {
        let class = if is_number(value_trimmed) {
            TokenClass::Number
        } else {
            TokenClass::String
        };
        spans.push((
            base + val_start..base + val_start + value_trimmed.len(),
            class,
        ));
    }
    if let Some((comment_rel, comment_len)) = comment_part {
        spans.push((
            base + val_start + comment_rel..base + val_start + comment_rel + comment_len,
            TokenClass::Comment,
        ));
    }
}

fn split_inline_comment(val: &str) -> (&str, Option<(usize, usize)>) {
    let bytes = val.as_bytes();
    for (ix, &byte) in bytes.iter().enumerate() {
        if byte == b'#' && ix > 0 && matches!(bytes[ix - 1], b' ' | b'\t') {
            return (&val[..ix], Some((ix, val.len() - ix)));
        }
    }
    (val, None)
}

fn is_number(val: &str) -> bool {
    let mut digits = false;
    let mut dot = false;
    for byte in val.bytes() {
        if byte.is_ascii_digit() {
            digits = true;
        } else if byte == b'.' && !dot {
            dot = true;
        } else {
            return false;
        }
    }
    digits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_quotes_do_not_bleed_into_following_lines() {
        let input = concat!(
            "DATABASE_URL=\"postgresql\"\n",
            "# Cron job authentication\n",
            "CRON_SECRET=\"node -e \"console.log(crypto.randomUUID())\"\"\n",
            "# Token encryption key\n",
            "ENCRYPTION_KEY=\"node -e \"console.log(require('crypto').randomBytes(32).toString('hex'))\"\"\n",
            "APP_BILLING_MODE=paid # default\n",
            "PORT=3000\n",
        );
        let spans = highlight_env_text(input);
        let text_of = |range: &Range<usize>| &input[range.clone()];
        let tokens: Vec<_> = spans
            .iter()
            .map(|(range, class)| (text_of(range), *class))
            .collect();

        assert!(tokens.contains(&("# Cron job authentication", TokenClass::Comment)));
        assert!(tokens.contains(&("CRON_SECRET", TokenClass::Variable)));
        assert!(tokens.contains(&(
            "\"node -e \"console.log(crypto.randomUUID())\"\"",
            TokenClass::String
        )));
        assert!(tokens.contains(&("# Token encryption key", TokenClass::Comment)));
        assert!(tokens.contains(&("ENCRYPTION_KEY", TokenClass::Variable)));
        assert!(tokens.contains(&("APP_BILLING_MODE", TokenClass::Variable)));
        assert!(tokens.contains(&("paid", TokenClass::String)));
        assert!(tokens.contains(&("# default", TokenClass::Comment)));
        assert!(tokens.contains(&("PORT", TokenClass::Variable)));
        assert!(tokens.contains(&("3000", TokenClass::Number)));
    }
}
