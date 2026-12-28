//! What one frame and one key cost must not grow with the notebook. Each case does the same thing
//! in a small notebook and in one eight times its size, and compares the memory allocated, which
//! does not depend on how busy the machine is (see [`crate::test_work`]). They name no past
//! slowdown, so they also catch the next one of its kind.

use super::tests::{Notebook, draw, open_notebook, read, wait_until};
use super::zoom_tests::caret_in_embed;
use crate::test_work::{allocations, least};
use gpui::{Action as _, AppContext as _, TestAppContext};

/// Allocations of a press of `key` and the frame that shows it.
fn key_work(notebook: &Notebook, key: &str, cx: &mut TestAppContext) -> u64 {
    least(7, |_| {
        allocations(|| {
            cx.simulate_keystrokes(notebook.window.into(), key);
            draw(notebook, cx);
        })
    })
}

/// The work of a caret move and of a typed letter in a notebook of `pages` pages in folders.
fn in_a_notebook(pages: usize, cx: &mut TestAppContext) -> [u64; 3] {
    let named: Vec<(String, String, String)> = (0..pages)
        .map(|n| {
            let folder = n % 7;
            (
                format!("p{n}"),
                format!("Folder {folder}/Page {n}.md"),
                format!("- page {n} #topic\n- links [[Page {}]]\n", (n + 1) % pages),
            )
        })
        .collect();
    let mut all: Vec<(&str, &str, &str)> = named
        .iter()
        .map(|(id, path, text)| (id.as_str(), path.as_str(), text.as_str()))
        .collect();
    all.push((
        "open",
        "Open.md",
        "- first line\n- second line\n- third line\n",
    ));
    let notebook = open_notebook(&all, "open", cx);
    super::links_tests::set_vim(false, cx);
    notebook
        .window
        .update(cx, |view, window, cx| {
            for folder in 0..7 {
                view.nav
                    .workspace
                    .toggle_expanded(&format!("Folder {folder}"));
            }
            view.focus_active(window, cx);
        })
        .unwrap();
    wait_until(cx, "every page in the list", |cx| {
        draw(&notebook, cx);
        read(&notebook, cx, |view, _| view.nav.pages.len() == pages + 1)
    });
    let client = read(&notebook, cx, |view, cx| view.index_client(cx).unwrap());
    wait_until(cx, "a quiet index", |_| {
        futures::executor::block_on(client.unanalyzed().unwrap()).unwrap() == 0
    });
    cx.run_until_parked();
    draw(&notebook, cx);
    let frame = least(7, |_| {
        allocations(|| {
            cx.update_window(notebook.window.into(), |_, window, _| window.refresh())
                .unwrap();
            draw(&notebook, cx);
        })
    });
    [
        frame,
        key_work(&notebook, "right", cx),
        key_work(&notebook, "q", cx),
    ]
}

/// The work of a letter typed in an embed of a block with `inside` children, on a page with
/// `outside` other lines.
fn in_an_embed(inside: usize, outside: usize, cx: &mut TestAppContext) -> u64 {
    let children: String = (0..inside).map(|n| format!("  - inner {n}\n")).collect();
    let rest: String = (0..outside).map(|n| format!("- line {n}\n")).collect();
    let source = format!("- Root ^r\n  - child\n{children}{rest}");
    let around = "- intro\n- {{embed: ((r))}}\n- outro\n";
    let caret = source.find("child").unwrap();
    let (notebook, _, _) = caret_in_embed(&source, around, caret, (800., 700.), false, cx);
    cx.run_until_parked();
    key_work(&notebook, "q", cx)
}

#[gpui::test]
fn frames_and_keys_cost_the_same_in_a_larger_notebook(cx: &mut TestAppContext) {
    let (small, large) = (in_a_notebook(40, cx), in_a_notebook(320, cx));
    let mut cases: Vec<(&str, u64, u64, u64)> = ["a frame", "a caret move", "a typed letter"]
        .into_iter()
        .zip(small.into_iter().zip(large))
        .map(|(what, (small, large))| (what, small, large, small + small / 50))
        .collect();
    // The longer page itself is parsed again after an edit, which costs a little for each line, and
    // about half as much again when the parse does not finish at once on a busy machine.
    let embed = in_an_embed(40, 40, cx);
    for (what, larger, per_line) in [
        (
            "a letter typed in an embed of a longer page",
            in_an_embed(40, 320, cx),
            80,
        ),
        (
            "a letter typed in a longer embed",
            in_an_embed(320, 40, cx),
            90,
        ),
    ] {
        cases.push((what, embed, larger, embed + 280 * per_line));
    }
    for (what, small, large, _) in &cases {
        eprintln!("{what}: {small} allocations, {large} at eight times the size");
    }
    let over: Vec<&str> = cases
        .iter()
        .filter(|(_, _, large, limit)| large > limit)
        .map(|(what, ..)| *what)
        .collect();
    assert!(
        over.is_empty(),
        "these cost more in a larger notebook: {over:?}. Keep what they compute until its inputs \
         change, or compute it only for the rows drawn"
    );
}

/// A pane open beside the page keeps what it drew while someone types in the page: it costs less
/// than half of what the key itself does.
#[gpui::test]
fn typing_costs_the_same_with_a_pane_open_beside_the_page(cx: &mut TestAppContext) {
    let notebook = open_notebook(&[("a", "Alpha.md", "- one\n- two\n- three\n")], "a", cx);
    super::links_tests::set_vim(false, cx);
    wait_until(cx, "the first page", |cx| {
        read(&notebook, cx, |view, _| view.editor.is_some())
    });
    let typed = |cx: &mut TestAppContext| {
        notebook
            .window
            .update(cx, |view, window, cx| view.focus_active(window, cx))
            .unwrap();
        cx.run_until_parked();
        draw(&notebook, cx);
        key_work(&notebook, "q", cx)
    };
    let mut before = typed(cx);
    let mut over = Vec::new();
    for (pane, open) in [
        ("Help", crate::help::OpenHelp.boxed_clone()),
        ("the answer pane", crate::ai::AskNotebook.boxed_clone()),
    ] {
        cx.update_window(notebook.window.into(), |_, window, cx| {
            window.dispatch_action(open, cx)
        })
        .unwrap();
        cx.run_until_parked();
        let beside = typed(cx);
        eprintln!("a letter: {before} allocations, {beside} beside {pane}");
        if beside > before + before / 2 {
            over.push(pane);
        }
        before = beside;
    }
    assert!(
        over.is_empty(),
        "typing beside {over:?} draws it again at every key. Show the pane's view with `cached`, as \
         Zed's docks do"
    );
}
