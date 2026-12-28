//! Quire's own keys work wherever they apply. Vim and the editor bind many of the same keys, and
//! GPUI gives a tie to the binding nearest the focus, so a command can lose its key with no error.

use super::tests::{Notebook, draw, open_notebook, read, settle, wait_until};
use super::*;
use gpui::TestAppContext;
use rand::{Rng as _, rngs::StdRng, seq::IndexedRandom as _};

/// Commands of the text that take a Quire key on purpose: Shift-F10 on a page opens the menu for the
/// text at the caret, and elsewhere the menu of the focused row.
const SHARED: &[&str] = &["editor::OpenContextMenu"];

/// Every Quire key whose context holds in a focused page runs a Quire command there, in each of
/// Vim's modes and without Vim, whatever Vim or the editor bind to the same key.
#[gpui::test]
fn every_quire_key_that_applies_in_a_page_reaches_quire(cx: &mut TestAppContext) {
    let notebook = open_notebook(&[("a", "Alpha.md", "- one two\n- three\n")], "a", cx);
    wait_until(cx, "the first page", |cx| {
        read(&notebook, cx, |view, _| view.editor.is_some())
    });
    draw(&notebook, cx);
    let mut lost = Vec::new();
    let mut checked = 0;
    for mode in ["normal", "insert", "visual", "off"] {
        match mode {
            "insert" => cx.simulate_keystrokes(notebook.window.into(), "i"),
            "visual" => cx.simulate_keystrokes(notebook.window.into(), "escape v"),
            "off" => super::links_tests::set_vim(false, cx),
            _ => {}
        }
        draw(&notebook, cx);
        let stack = cx
            .update_window(notebook.window.into(), |_, window, _| {
                window.context_stack()
            })
            .unwrap();
        let (os, keymap) = cx.update(|cx| (cx.platform_info().os, cx.key_bindings()));
        let keymap = keymap.borrow();
        for binding in keymap.bindings() {
            let quire = |binding: &gpui::KeyBinding| binding.action().name().starts_with("quire");
            let applies = binding
                .predicate()
                .is_none_or(|predicate| predicate.depth_of(&stack).is_some());
            if !quire(binding) || !applies {
                continue;
            }
            checked += 1;
            let (found, _) = keymap.bindings_for_input(binding.keystrokes(), &stack);
            let runs = found.first().map(|found| found.action().name());
            if !found.first().is_some_and(quire) && !runs.is_some_and(|runs| SHARED.contains(&runs))
            {
                let keys: Vec<_> = binding
                    .keystrokes()
                    .iter()
                    .map(|key| key.unparse(os))
                    .collect();
                lost.push(format!(
                    "Vim {mode}: {} runs {} instead of {}",
                    keys.join(" "),
                    found
                        .first()
                        .map_or("nothing", |found| found.action().name()),
                    binding.action().name()
                ));
            }
        }
    }
    assert!(checked > 100, "only {checked} keys apply in a page");
    assert!(
        lost.is_empty(),
        "bind these after Vim's keymap, in the page editor's context, as \
         navigation::inside_pages does:\n{}",
        lost.join("\n")
    );
}

/// Commands that leave the window, which ends what the test below can check.
const LEAVES: &[&str] = &[
    "Quit",
    "CloseWindow",
    "Profile",
    "OpenNotebook",
    "Hide",
    "Minimize",
];

/// Whatever shortcuts are pressed, in whatever order, nothing crashes, the keyboard always has
/// somewhere to go, every open page is saved as it is shown, no two pages share a path, and the page
/// list shows what the index holds.
#[gpui::test(iterations = 4)]
fn any_shortcuts_in_any_order_keep_focus_and_save_what_is_shown(
    cx: &mut TestAppContext,
    mut rng: StdRng,
) {
    let notebook = open_notebook(
        &[
            (
                "a",
                "Alpha.md",
                "- [ ] one #tag ^a1\n  - two [[Beta]]\n- ((b1))\n",
            ),
            ("b", "Beta.md", "- three ^b1\n\n1. four\n2. five\n"),
            ("c", "Gamma.md", "- {{embed: ((b1))}}\n"),
            ("d", "Delta.md", "- ![[Beta]]\n- #tag\n"),
            ("e", "Epsilon.md", ""),
            ("f", "Zeta.md", "# Heading\n\ntext\n"),
        ],
        "a",
        cx,
    );
    if rng.random_bool(0.5) {
        super::links_tests::set_vim(false, cx);
    }
    wait_until(cx, "the first page", |cx| {
        read(&notebook, cx, |view, _| view.editor.is_some())
    });
    draw(&notebook, cx);
    let mut unopened = vec!["b", "c", "d", "e", "f"];
    let watchdog = crate::test_wait::Watchdog::new();
    for _ in 0..40 {
        // A key goes to the active window, which Settings or a file prompt may have been.
        super::tests::activate(notebook.window, cx);
        cx.run_until_parked();
        draw(&notebook, cx);
        let (os, keymap) = cx.update(|cx| (cx.platform_info().os, cx.key_bindings()));
        let stack = cx
            .update_window(notebook.window.into(), |_, window, _| {
                window.context_stack()
            })
            .unwrap();
        let shortcuts: Vec<(String, &str)> = keymap
            .borrow()
            .bindings()
            .filter(|binding| {
                let name = binding.action().name();
                !LEAVES.iter().any(|leaves| name.contains(leaves))
                    && binding
                        .predicate()
                        .is_none_or(|predicate| predicate.depth_of(&stack).is_some())
            })
            .map(|binding| {
                let keys: Vec<_> = binding
                    .keystrokes()
                    .iter()
                    .map(|key| key.unparse(os))
                    .collect();
                (keys.join(" "), binding.action().name())
            })
            .collect();
        let quire: Vec<_> = shortcuts
            .iter()
            .filter(|(_, name)| name.starts_with("quire"))
            .collect();
        let (keys, name) = match rng.random_range(0..4) {
            0 => ("a space b".to_owned(), "typing"),
            1 => shortcuts.choose(&mut rng).cloned().unwrap(),
            _ => quire
                .choose(&mut rng)
                .map(|found| (*found).clone())
                .unwrap(),
        };
        // Now and then a key follows before the page an earlier step opened has loaded.
        if let Some(page) = unopened.pop_if(|_| rng.random_bool(0.4)) {
            eprintln!("open {page}");
            notebook
                .window
                .update(cx, |view, window, cx| {
                    view.open_page(page.into(), false, window, cx)
                })
                .unwrap();
        } else if rng.random_bool(0.1) {
            cx.dispatch_action(notebook.window.into(), crate::navigation::DeletePage);
            cx.run_until_parked();
            draw(&notebook, cx);
        }
        let dialog = notebook
            .window
            .update(cx, |view, window, cx| {
                let dialog = view.nav.dialog.as_ref();
                dialog.is_some_and(|dialog| dialog.focus_handle(cx).contains_focused(window, cx))
            })
            .unwrap();
        let (keys, name) = match dialog && rng.random_bool(0.7) {
            true => (
                ["a", "i", "o", "x", "insert"]
                    .choose(&mut rng)
                    .unwrap()
                    .to_string(),
                "a key in a dialog",
            ),
            false => (keys, name),
        };
        eprintln!("{keys} ({name})");
        watchdog.step(format!("{keys} ({name})"));
        let opening = !read(&notebook, cx, |view, _| idle(view));
        // A delete or move confirmed by an earlier key closes its dialog when it is done.
        let working = read(&notebook, cx, |view, cx| {
            let dialog = view.nav.dialog.as_ref();
            dialog.is_some_and(|dialog| dialog.read(cx).is_busy())
        });
        cx.simulate_keystrokes(notebook.window.into(), &keys);
        let opening = opening || !read(&notebook, cx, |view, _| idle(view));
        // A menu that closes gives focus back a frame later.
        for _ in 0..3 {
            cx.run_until_parked();
            draw(&notebook, cx);
        }
        let focus = |cx: &mut TestAppContext| {
            notebook
                .window
                .update(cx, |view, window, cx| {
                    let focused = window.focused(cx);
                    let loading = focused.as_ref() == Some(&view.nav.loading_focus);
                    let in_page = view
                        .editor
                        .as_ref()
                        .is_some_and(|editor| holds_focus(editor, window, cx));
                    let root = &view.nav.loading_focus;
                    let on_screen = focused
                        .as_ref()
                        .is_some_and(|focused| root.contains(focused, window));
                    (
                        on_screen,
                        loading || in_page,
                        in_page,
                        view.page.entity_id(),
                    )
                })
                .unwrap()
        };
        let (focused, waiting, _, page) = focus(cx);
        assert!(focused, "{keys} ({name}) left the keyboard nowhere to go");
        let left = notebook
            .window
            .update(cx, |view, window, cx| {
                view.nav.dialog.as_ref().is_some_and(|dialog| {
                    let dialog = dialog.read(cx);
                    !dialog.is_changing() && !dialog.frame().contains_focused(window, cx)
                })
            })
            .unwrap();
        assert!(
            !left,
            "{keys} ({name}) left a dialog open over what has the keyboard"
        );
        if dialog && name == "a key in a dialog" {
            let open = read(&notebook, cx, |view, _| view.nav.dialog.is_some());
            assert!(open || opening || working, "{keys} closed the dialog");
        }
        wait_until(cx, "the shown page to load", |cx| {
            read(&notebook, cx, |view, _| view.editor.is_some())
        });
        // A command that opens a page once it is ready, such as Today, takes focus there.
        let (_, _, taken, shown) = focus(cx);
        assert!(
            waiting || opening || shown != page || !taken,
            "the page took focus by itself after {keys} ({name})"
        );
    }
    // Each wait below ends by itself and says what never came.
    drop(watchdog);
    wait_until(cx, "the page list to match the index", |cx| {
        let paths = |pages: &[quire_store::index::ListedPage]| -> Vec<String> {
            let mut paths: Vec<_> = pages
                .iter()
                .map(|listed| listed.page.path.clone())
                .collect();
            paths.sort();
            paths
        };
        let client = read(&notebook, cx, |view, cx| view.index_client(cx).unwrap());
        let indexed = paths(&futures::executor::block_on(client.pages().unwrap()).unwrap());
        let mut unique = indexed.clone();
        unique.dedup();
        assert_eq!(unique, indexed, "two pages share a path");
        read(&notebook, cx, |view, _| paths(&view.nav.pages)) == indexed
    });
    let open: Vec<String> = read(&notebook, cx, |view, cx| {
        let open = view.session.borrow().open_pages();
        open.iter()
            .filter(|page| page.read(cx).loaded().is_some())
            .map(|page| page.read(cx).id().to_owned())
            .collect()
    });
    for page in open {
        wait_until(cx, &format!("{page} to be saved as shown"), |cx| {
            super::embeds_tests::stored_text(&notebook, &page)
                == super::file_tests::buffer_text(&notebook, &page, cx)
        });
    }
}

/// Whether no command that opens a page once it is ready, such as Today, is still running.
fn idle(view: &StoredWindow) -> bool {
    view.nav.daily.task.is_none() && view.nav.creating.is_none() && view.links.idle()
}

/// 2026-10-30T12:00:00Z.
const NOW: i64 = 1_793_361_600_000;

/// Where the window is and what the notebook holds once nothing is running.
fn outcome(notebook: &Notebook, cx: &mut TestAppContext) -> (String, Option<String>, Vec<String>) {
    wait_until(cx, "the command to finish", |cx| {
        draw(notebook, cx);
        read(notebook, cx, |view, _| idle(view) && view.editor.is_some())
    });
    settle(notebook, cx);
    let client = read(notebook, cx, |view, cx| view.index_client(cx).unwrap());
    let pages = futures::executor::block_on(client.pages().unwrap()).unwrap();
    let mut paths: Vec<_> = pages.into_iter().map(|listed| listed.page.path).collect();
    paths.sort();
    read(notebook, cx, |view, cx| {
        (
            format!(
                "{:?}",
                view.nav
                    .workspace
                    .active
                    .as_ref()
                    .map(|active| view.destination_label(active, cx))
            ),
            view.nav.error.as_ref().map(ToString::to_string),
            paths,
        )
    })
}

/// A command that opens or creates something ends the same when its key is pressed again before the
/// first press is done: one page, shown, and no error.
#[gpui::test(iterations = 3)]
fn a_command_pressed_twice_ends_as_if_pressed_once(cx: &mut TestAppContext, mut rng: StdRng) {
    // A renamed page keeps the ID its old path gave it, so a new page there needs another one.
    let twin = quire_store::sync::format::page_id_for_path("Twin.md");
    let pages = [
        ("a", "Alpha.md", "- [[Twin]]\n"),
        ("b", "Beta.md", "- [[Other]]\n"),
        (twin.as_str(), "Renamed.md", "- once called Twin\n"),
    ];
    let commands: Vec<String> = cx.update(|cx| {
        init(cx).unwrap();
        cx.all_action_names()
            .iter()
            .filter(|name| {
                name.starts_with("quire_navigation::Show")
                    || **name == "quire_navigation::OpenToday"
            })
            .map(|name| (*name).to_owned())
            .collect()
    });
    assert!(commands.len() > 3, "only {commands:?} open something");
    let follow = |page: &str| (Some(page.to_owned()), "editor::GoToDefinition".to_owned());
    let steps: Vec<(Option<String>, String)> = [follow("a"), follow("b")]
        .into_iter()
        .chain(commands.into_iter().map(|name| (None, name)))
        .collect();
    let mut outcomes = Vec::new();
    for presses in [1, 2] {
        let notebook = super::tests::open_initialized(&pages, "a", cx);
        notebook
            .window
            .update(cx, |view, _, _| {
                view.nav.daily.now = std::rc::Rc::new(|| NOW);
            })
            .unwrap();
        let window = notebook.window.into();
        let mut ended = Vec::new();
        for (page, name) in &steps {
            if let Some(page) = page {
                notebook
                    .window
                    .update(cx, |view, window, cx| {
                        view.open_page(page.clone(), false, window, cx)
                    })
                    .unwrap();
                outcome(&notebook, cx);
                notebook
                    .window
                    .update(cx, |view, window, cx| view.focus_active(window, cx))
                    .unwrap();
                cx.simulate_keystrokes(window, "escape g g l l l l");
            }
            for press in 0..presses {
                if press > 0 && rng.random_bool(0.5) {
                    wait_until(cx, "the first press to get going", |cx| {
                        read(&notebook, cx, |view, _| {
                            view.nav.creating.is_some() || idle(view)
                        })
                    });
                }
                let action = cx.update(|cx| cx.build_action(name, None).unwrap());
                cx.update_window(window, |_, window, cx| window.dispatch_action(action, cx))
                    .unwrap();
            }
            ended.push((name.clone(), outcome(&notebook, cx)));
        }
        outcomes.push(ended);
    }
    let [once, twice] = &outcomes[..] else {
        unreachable!()
    };
    assert_eq!(once.last().unwrap().1.2.len(), 6, "{once:#?}");
    for (once, twice) in once.iter().zip(twice) {
        assert_eq!(once, twice, "pressed twice");
    }
}

/// However many creates of the same few titles start at once, each path gets one page: one create
/// makes it and the rest are told it exists. Letter case and Unicode form do not make another path.
#[gpui::test(iterations = 4)]
fn racing_creates_make_one_page_for_each_path(cx: &mut TestAppContext, mut rng: StdRng) {
    const TITLES: [(&str, &str); 5] = [
        ("Twin", "twin"),
        ("TWIN", "twin"),
        ("Caf\u{e9}", "caf\u{e9}"),
        ("Cafe\u{301}", "caf\u{e9}"),
        ("Other", "other"),
    ];
    const ROUNDS: usize = 10;
    let open = |renamed: bool, cx: &mut TestAppContext| {
        cx.update(|cx| init(cx).unwrap());
        // A renamed page keeps the ID its old path gave it, so a new page there needs another one.
        let twins: Vec<_> = (0..ROUNDS)
            .filter(|_| renamed)
            .map(|round| {
                let id = quire_store::sync::format::page_id_for_path(&format!("Twin {round}.md"));
                (id, format!("Renamed {round}.md"))
            })
            .collect();
        let mut pages = vec![("a", "Alpha.md", "- a\n")];
        pages.extend(
            twins
                .iter()
                .map(|(id, path)| (id.as_str(), path.as_str(), "- once called Twin\n")),
        );
        super::tests::open_initialized(&pages, "a", cx)
    };
    let folder = rng.random_bool(0.3);
    let opened =
        folder.then(|| super::folder_tests::open_folder(&[("Alpha.md", "- a\n")], "Alpha.md", cx));
    let store = (!folder).then(|| open(rng.random_bool(0.5), cx));
    let notebook = match (&opened, &store) {
        (Some(opened), _) => &opened.notebook,
        (_, Some(notebook)) => notebook,
        _ => unreachable!(),
    };
    let (storage, index) = read(notebook, cx, |view, cx| {
        (
            view.session.borrow().storage(),
            view.index_client(cx).unwrap(),
        )
    });
    let before = futures::executor::block_on(crate::query_index::ask(index.pages()))
        .unwrap()
        .len();
    let mut expected = before;
    for round in 0..ROUNDS {
        let picked: Vec<_> = (0..rng.random_range(2..6))
            .map(|_| *TITLES.choose(&mut rng).unwrap())
            .collect();
        let create = |title: &str| {
            crate::navigation::create_page(
                storage.clone(),
                index.clone(),
                format!("{title} {round}"),
                String::new(),
            )
        };
        // All at once, or each right after the last, before the index has read the page it made.
        let created: Vec<_> = match rng.random_bool(0.5) {
            true => futures::executor::block_on(futures::future::join_all(
                picked.iter().map(|(title, _)| create(title)),
            )),
            false => picked
                .iter()
                .map(|(title, _)| futures::executor::block_on(create(title)))
                .collect(),
        };
        let mut made = std::collections::BTreeMap::<&str, usize>::new();
        for ((_, path), result) in picked.iter().zip(&created) {
            *made.entry(*path).or_default() += usize::from(result.is_ok());
            if let Err(error) = result {
                assert!(error.contains("already exists"), "{error}");
            }
        }
        assert!(
            made.values().all(|count| *count == 1),
            "{picked:?} made {created:?}"
        );
        expected += made.len();
    }
    let after = match &opened {
        Some(opened) => std::fs::read_dir(opened.folder.path())
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_string_lossy().ends_with(".md")
            })
            .count(),
        None => {
            settle(notebook, cx);
            let pages = futures::executor::block_on(crate::query_index::ask(index.pages()));
            pages.unwrap().len()
        }
    };
    assert_eq!(after, expected, "a create that succeeded left no page");
}
