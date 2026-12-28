//! Laws every view of a page keeps, checked with random keys: a page, its zoom, and the page opened
//! again show the same collapsed blocks, and keys pressed in an embed stay in the embed, with its
//! caret in sight. They name no past bug, so they also catch the next one of its kind.

use super::fold_tests::{saved_folds, show_written, write_editor};
use super::tests::{Notebook, draw, key, open_notebook, read, wait_until};
use super::workspace_tests::reopen;
use super::zoom_tests::{caret_in_embed, caret_shown};
use editor::Editor;
use gpui::{Entity, Focusable as _, TestAppContext};
use rand::{Rng as _, rngs::StdRng, seq::IndexedRandom as _};
use std::ops::Range;

const TREE: &str = "- Top ^t\n  - Kid\n    - Grand one\n  - Kid two ^k\n    - Grand two\n- Parent ^p\n  - Child ^c\n    - Grand ^g\n      - Great\n  - Other child\n    - Last grand\n- Last\n";

fn collapsed(editor: &Entity<Editor>, cx: &mut TestAppContext) -> Vec<Range<usize>> {
    let mut folds = editor.update(cx, |editor, cx| {
        crate::outline::folds::collapsed_source(editor, cx)
    });
    folds.sort_by_key(|fold| (fold.start, fold.end));
    // Folding a block again where it is already folded shows nothing new.
    folds.dedup();
    folds
}

/// The lines whose children are collapsed. An ID given to a block moves offsets, never lines.
fn collapsed_lines(editor: &Entity<Editor>, cx: &mut TestAppContext) -> Vec<usize> {
    let folds = collapsed(editor, cx);
    let text = cx.update(|cx| editor.read(cx).text(cx));
    folds
        .into_iter()
        .map(|fold| text[..fold.start].matches('\n').count())
        .collect()
}

fn zoomed(notebook: &Notebook, cx: &mut TestAppContext) -> Option<Entity<Editor>> {
    read(notebook, cx, |view, cx| {
        let page = view.editor.as_ref()?.read(cx);
        page.zooms
            .iter()
            .flatten()
            .next()
            .map(|zoom| zoom.editor.clone())
    })
}

/// A block collapsed or expanded in any view of its page is so in all of them at once, and when the
/// page opens again. A zoom always shows the children of the block it zooms.
#[gpui::test(iterations = 4)]
fn every_view_of_a_page_agrees_on_its_folds(cx: &mut TestAppContext, mut rng: StdRng) {
    let notebook = open_notebook(&[("s", "Source.md", TREE)], "s", cx);
    show_written(&notebook, cx);
    let page = write_editor(&notebook, cx);
    notebook
        .window
        .update(cx, |view, window, cx| {
            view.focus_active(window, cx);
            window.focus(&page.focus_handle(cx), cx);
        })
        .unwrap();
    draw(&notebook, cx);
    let mut pressed = Vec::new();
    for _ in 0..24 {
        let keys = match rng.random_range(0..10) {
            0 | 1 => key("."),
            2 => key("shift-."),
            _ => [
                "z c",
                "z c",
                "z o",
                "z shift-m",
                "z shift-r",
                "j",
                "j",
                "k",
                "g g",
            ]
            .choose(&mut rng)
            .unwrap()
            .to_string(),
        };
        cx.simulate_keystrokes(notebook.window.into(), &keys);
        cx.run_until_parked();
        draw(&notebook, cx);
        pressed.push(keys);
        let Some(zoom) = zoomed(&notebook, cx) else {
            continue;
        };
        // Zooming an item without an ID gives it one, so the page is read again.
        let (shown, text) = cx.update(|cx| (zoom.read(cx).text(cx), page.read(cx).text(cx)));
        let start = text.find(&shown).expect("a zoom shows part of its page");
        let within = |folds: Vec<Range<usize>>| -> Vec<Range<usize>> {
            let first_line = start + shown.find('\n').unwrap_or(shown.len());
            folds
                .into_iter()
                .filter(|fold| first_line < fold.start && fold.end <= start + shown.len())
                .collect()
        };
        assert_eq!(
            within(collapsed(&zoom, cx)),
            within(collapsed(&page, cx)),
            "the zoom and its page show other folds after {pressed:?}"
        );
    }
    let folds = collapsed_lines(&page, cx);
    wait_until(cx, "the saved folds", |_| {
        saved_folds(&notebook).matches("\"path\"").count() == folds.len()
    });
    let notebook = reopen(notebook, "s", cx);
    show_written(&notebook, cx);
    let page = write_editor(&notebook, cx);
    wait_until(
        cx,
        &format!("the folds on lines {folds:?} to come back after {pressed:?}"),
        |cx| collapsed_lines(&page, cx) == folds,
    );
}

/// Whatever keys are pressed with the caret in an embed, the page around it keeps its text, and
/// while the caret stays in the embed it stays in sight.
#[gpui::test(iterations = 4)]
fn keys_in_an_embed_leave_the_page_around_it_alone(cx: &mut TestAppContext, mut rng: StdRng) {
    let vim = rng.random_bool(0.5);
    let caret = rng.random_range(0..30);
    let keys: Vec<String> = if vim {
        [
            "x",
            "o n e w escape",
            "shift-o n e w escape",
            "d d",
            "p",
            "shift-j",
            "tab",
            "shift-tab",
            "i backspace escape",
            "a enter escape",
            "j",
            "k",
            "g g",
            "shift-g",
            "u",
            "> >",
            "< <",
            "y y p",
            ".",
        ]
        .map(String::from)
        .into()
    } else {
        let mut keys: Vec<String> = [
            "x",
            "enter",
            "backspace",
            "delete",
            "tab",
            "shift-tab",
            "up",
            "down",
            "home",
            "end",
            "pageup",
            "pagedown",
            "alt-up",
            "alt-down",
        ]
        .map(String::from)
        .into();
        keys.extend(["enter", "z", "backspace"].map(key));
        keys
    };
    let pressed: Vec<String> = (0..30)
        .map(|_| keys.choose(&mut rng).unwrap().clone())
        .collect();
    press_in_an_embed(vim, caret, &pressed, cx);
}

/// Key sequences the law above failed on, kept as they were found.
#[gpui::test]
fn key_sequences_that_broke_an_embed_stay_fixed(cx: &mut TestAppContext) {
    // A top-level item pasted under a line ended the embed's block above the caret, which stayed
    // on text the embed no longer had.
    let outside = [
        "j",
        "i backspace escape",
        "shift-tab",
        "shift-tab",
        "u",
        "shift-tab",
        "tab",
        "> >",
        "shift-tab",
        "shift-o n e w escape",
        "y y p",
        "g g",
        "i backspace escape",
        "a enter escape",
        "j",
        "tab",
        ".",
        "d d",
        "g g",
        "y y p",
        "u",
        "a enter escape",
        "tab",
        "u",
        "shift-o n e w escape",
        "shift-o n e w escape",
        "p",
        "shift-j",
        "x",
    ];
    press_in_an_embed(true, 20, &outside.map(String::from), cx);
    // Undo put the caret back before the embed showed its line again.
    let (undo, word) = (key("z"), key("backspace"));
    let undone = [
        "end",
        "pageup",
        &undo,
        &undo,
        &word,
        "end",
        "alt-down",
        "x",
        "backspace",
        "enter",
        &undo,
    ];
    press_in_an_embed(false, 28, &undone.map(String::from), cx);
}

/// Presses `keys` in an embed of 30 children, from the child numbered `caret`, checking after each
/// that the page around it keeps its text, no row is hidden, and the caret is in sight.
fn press_in_an_embed(vim: bool, caret: usize, keys: &[String], cx: &mut TestAppContext) {
    let children: String = (0..30)
        .map(|n| format!("  - child {n}\n    - grand {n}\n"))
        .collect();
    let source = format!("- Root ^r\n{children}- After ^a\n");
    let around = "- intro\n- {{embed: ((r))}}\n- outro\n";
    let caret = source.find(&format!("child {caret}")).unwrap();
    let (notebook, host, embed) = caret_in_embed(&source, around, caret, (800., 700.), vim, cx);
    let (_, _, mut visible) = caret_shown(&notebook, &host, &embed, cx);
    for (at, next) in keys.iter().enumerate() {
        let pressed = &keys[..=at];
        cx.simulate_keystrokes(notebook.window.into(), next);
        // The page scrolls to a caret once a frame has measured the embed.
        for _ in 0..3 {
            cx.run_until_parked();
            draw(&notebook, cx);
        }
        assert_eq!(
            cx.update(|cx| host.read(cx).text(cx)),
            around,
            "keys in the embed changed the page around it: {pressed:?}"
        );
        assert!(
            host.update(cx, |host, cx| crate::embeds::fitted(host, cx)),
            "the embed hides rows after {pressed:?}"
        );
        let inside = notebook
            .window
            .update(cx, |_, window, cx| {
                embed.focus_handle(cx).is_focused(window)
            })
            .unwrap();
        if !inside {
            break;
        }
        let (_, shown, now) = caret_shown(&notebook, &host, &embed, cx);
        // A notice that takes room from the page does not scroll it.
        assert!(
            shown || now < visible,
            "the caret left the window after {pressed:?}"
        );
        if shown {
            visible = now;
        }
    }
}

/// While an embed cannot show its block it takes no edits, and the keys that make them stop there.
#[gpui::test]
fn an_embed_that_lost_its_block_keeps_edit_keys_from_the_page_around_it(cx: &mut TestAppContext) {
    let around = "- intro\n- {{embed: ((r))}}\n- outro\n";
    let task = key("enter");
    for keys in [
        "tab",
        "enter",
        "backspace",
        "delete",
        "shift-tab",
        "x",
        &task,
    ] {
        let source = "- Root ^r\n  - child\n- After ^a\n";
        let (notebook, host, embed) = caret_in_embed(source, around, 2, (800., 700.), false, cx);
        let page = cx.update(|cx| embed.read(cx).buffer().read(cx).all_buffers());
        page.iter().next().unwrap().update(cx, |page, cx| {
            page.edit([("- Root".len().."- Root ^r".len(), "")], None, cx)
        });
        cx.run_until_parked();
        draw(&notebook, cx);
        cx.simulate_keystrokes(notebook.window.into(), keys);
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| host.read(cx).text(cx)), around, "{keys}");
    }
}

/// An embed grows with a line that wraps, whether typing or a narrower window makes it. It kept its
/// height until the next edit, which hid its last rows and left the caret below the window.
#[gpui::test]
fn an_embed_grows_when_its_lines_wrap(cx: &mut TestAppContext) {
    let words = "several words in a row ".repeat(6);
    let source = format!("- Root ^r\n  - {words}\n  - last\n");
    let around = "- intro\n- {{embed: ((r))}}\n- outro\n";
    let caret = source.find("last").unwrap();
    let (notebook, host, embed) = caret_in_embed(&source, around, caret, (1600., 700.), false, cx);
    let settle = |cx: &mut TestAppContext| {
        for _ in 0..3 {
            cx.run_until_parked();
            draw(&notebook, cx);
        }
        let rows = embed.update(cx, |embed, cx| embed.max_point(cx).row().0);
        let fitted = host.update(cx, |host, cx| crate::embeds::fitted(host, cx));
        (rows, fitted)
    };
    let (wide, fitted) = settle(cx);
    assert!(fitted);
    cx.simulate_window_resize(
        notebook.window.into(),
        gpui::size(gpui::px(700.), gpui::px(700.)),
    );
    let (narrow, fitted) = settle(cx);
    assert!(narrow > wide, "the line wraps in a narrower window");
    assert!(fitted, "the embed grew with the wrapped line");
    cx.simulate_input(notebook.window.into(), &words);
    let (typed, fitted) = settle(cx);
    assert!(typed > narrow, "the typed line wraps");
    assert!(fitted, "the embed grew with the typed line");
}
