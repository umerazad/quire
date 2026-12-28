//! The only place Quire builds a [`FoldPlaceholder`], so each one keeps three rules that broke
//! before: its text is one character, or none, unless the caller asks for a label; its elements
//! never see the fold's ID, which every refold replaces (GPUI keeps a pending click under the
//! element's ID, so the click would be lost); and it never merges with a neighbour.
//! `tools/guardrails.ts` refuses the struct literal elsewhere.

use editor::FoldPlaceholder;
use gpui::{AnyElement, App, IntoElement as _, SharedString};
use multi_buffer::Anchor;
use std::{any::TypeId, ops::Range, sync::Arc};

/// Draws nothing in place of the folded text.
pub(crate) fn hidden(tag: TypeId) -> FoldPlaceholder {
    build(tag, "".into(), |_, _| gpui::Empty.into_any_element())
}

/// Draws an element over folded text that leaves no character behind, so columns stay those of
/// the hidden text. Zed's block map panics when a row with blocks below it folds to no text at
/// all; use [`glyph`] for a fold that can be a row's only text.
pub(crate) fn over_nothing(
    tag: TypeId,
    render: impl Fn(Range<Anchor>, &mut App) -> AnyElement + Send + Sync + 'static,
) -> FoldPlaceholder {
    build(tag, "".into(), render)
}

/// Draws an element that stands for `text` in the view's text.
pub(crate) fn glyph(
    tag: TypeId,
    text: char,
    render: impl Fn(Range<Anchor>, &mut App) -> AnyElement + Send + Sync + 'static,
) -> FoldPlaceholder {
    build(tag, text.to_string().into(), render)
}

/// Draws an element that stands for a whole label. Zed's wrap map keeps such a placeholder whole
/// only through our edit to it (`UPSTREAM.json`), so prefer [`glyph`].
pub(crate) fn label(
    tag: TypeId,
    text: SharedString,
    render: impl Fn(Range<Anchor>, &mut App) -> AnyElement + Send + Sync + 'static,
) -> FoldPlaceholder {
    build(tag, text, render)
}

fn build(
    tag: TypeId,
    text: SharedString,
    render: impl Fn(Range<Anchor>, &mut App) -> AnyElement + Send + Sync + 'static,
) -> FoldPlaceholder {
    FoldPlaceholder {
        collapsed_text: Some(text),
        constrain_width: false,
        merge_adjacent: false,
        type_tag: Some(tag),
        render: Arc::new(move |_, range, cx| render(range, cx)),
    }
}
