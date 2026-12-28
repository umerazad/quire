//! The one way Quire answers an action in an editor.

use editor::Editor;
use gpui::{Action, App, Context, Entity, Window};

/// Runs `run` when `editor` gets `A`. When `run` returns false, the next binding for the key runs.
///
/// An embed passes on an action it declines, and the page around it gets that action next. It
/// leaves it alone: the key was pressed in the embed, and its own caret is somewhere else.
pub(crate) fn on_action<A: Action>(
    editor: &mut Editor,
    cx: &mut Context<Editor>,
    run: impl Fn(&Entity<Editor>, &A, &mut Window, &mut App) -> bool + 'static,
) {
    let handle = cx.entity().downgrade();
    editor
        .register_action(move |action: &A, window, cx| {
            let handled = handle.upgrade().is_some_and(|editor| {
                !crate::embeds::focus_is_inside(editor.read(cx), window, cx)
                    && run(&editor, action, window, cx)
            });
            if !handled {
                cx.propagate();
            }
        })
        .detach();
}
