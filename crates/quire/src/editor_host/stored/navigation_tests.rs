use super::super::*;
use crate::navigation::palette::PaletteItem;
use gpui::{TestAppContext, WindowHandle};
use quire_core::workspace::Destination;
use quire_store::notebook::{Edit, NotebookStore};
use std::time::Duration;

pub(super) struct Notebook {
    pub _root: tempfile::TempDir,
    pub path: PathBuf,
    pub window: WindowHandle<StoredWindow>,
}

pub(super) fn key(name: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("cmd-{name}")
    } else {
        format!("ctrl-{name}")
    }
}

pub(super) fn save(store: &NotebookStore, page: &str, path: &str, text: &str) {
    store
        .save(&Edit {
            page: page.into(),
            base: store.heads(page).unwrap(),
            path: path.into(),
            text: text.into(),
            deleted: false,
            created: 1,
            recovery: None,
        })
        .unwrap();
}

/// Runs the executor until `done` holds, letting the storage and index threads answer.
pub(super) fn wait_until(
    cx: &mut TestAppContext,
    what: &str,
    done: impl FnMut(&mut TestAppContext) -> bool,
) {
    cx.executor().allow_parking();
    crate::test_wait::until(
        cx,
        Duration::from_millis(2),
        crate::test_wait::advance(Duration::from_millis(200)),
        done,
        |_| what.to_owned(),
    );
}

pub(super) fn open_notebook(
    pages: &[(&str, &str, &str)],
    first: &str,
    cx: &mut TestAppContext,
) -> Notebook {
    cx.update(|cx| init(cx).unwrap());
    open_initialized(pages, first, cx)
}

/// Opens a notebook in an app whose editor host is already initialized.
pub(super) fn open_initialized(
    pages: &[(&str, &str, &str)],
    first: &str,
    cx: &mut TestAppContext,
) -> Notebook {
    open_configured(pages, first, |_| {}, cx)
}

/// Opens a notebook whose window `configure` adjusts before its settings and index load.
pub(super) fn open_configured(
    pages: &[(&str, &str, &str)],
    first: &str,
    configure: impl FnOnce(&mut StoredWindow),
    cx: &mut TestAppContext,
) -> Notebook {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local.sqlite");
    let store = NotebookStore::open(&path, "nb", "local").unwrap();
    for (page, file, text) in pages {
        save(&store, page, file, text);
    }
    drop(store);
    let mut session = NotebookSession::open(path.clone(), "nb".into(), "local".into()).unwrap();
    let page = cx.update(|cx| session.open_page(first.into(), cx));
    let window = show(cx, |window, cx| {
        let mut view =
            StoredWindow::new(session, page.clone(), path.clone(), "nb".into(), window, cx);
        configure(&mut view);
        view
    });
    let notebook = Notebook {
        _root: root,
        path,
        window,
    };
    settle(&notebook, cx);
    notebook
}

/// Opens a notebook window as a person sees it, the active one. Tests open theirs only here.
pub(in crate::editor_host::stored) fn show(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut gpui::Context<StoredWindow>) -> StoredWindow,
) -> gpui::WindowHandle<StoredWindow> {
    let window = cx.add_window(build);
    activate(window, cx);
    window
}

/// Makes `window` the active one, as a window a person uses is. A test window starts inactive, and
/// GPUI reports focus moving only in an active window.
pub(super) fn activate(window: gpui::WindowHandle<StoredWindow>, cx: &mut TestAppContext) {
    window
        .update(cx, |_, window, _| window.activate_window())
        .unwrap();
}

/// Puts `window` in the background. Its caret stops blinking there, so a test can skip hours of the
/// fake clock without two frames for every second of them.
pub(super) fn deactivate(window: gpui::WindowHandle<StoredWindow>, cx: &mut TestAppContext) {
    gpui::VisualTestContext::from_window(window.into(), cx).deactivate_window();
}

pub(super) fn settle(notebook: &Notebook, cx: &mut TestAppContext) {
    wait_until(cx, "the index to start", |cx| {
        read(notebook, cx, |view, cx| view.index_client(cx).is_some())
    });
    let client = read(notebook, cx, |view, cx| view.index_client(cx).unwrap());
    wait_until(cx, "indexing", |_| {
        futures::executor::block_on(client.unanalyzed().unwrap()).unwrap() == 0
    });
    // Views re-run their queries when the index sync announces the analyzed pages, which can
    // come a step after the index itself has none left.
    let (generation, ()) =
        futures::executor::block_on(client.with_generation(|_| Ok(())).unwrap()).unwrap();
    wait_until(cx, "the index sync to announce the analyzed pages", |cx| {
        read(notebook, cx, |view, cx| {
            view.index
                .as_ref()
                .is_ok_and(|index| index.read(cx).announced_generation() >= generation)
        })
    });
    notebook
        .window
        .update(cx, |view, _, cx| view.refresh_catalogue(cx))
        .unwrap();
    wait_until(cx, "the page list", |cx| {
        read(notebook, cx, |view, _| view.nav.catalogue.is_none())
    });
    draw(notebook, cx);
}

pub(super) fn draw(notebook: &Notebook, cx: &mut TestAppContext) {
    cx.update_window(notebook.window.into(), |_, window, cx| {
        window.draw(cx).clear(cx)
    })
    .unwrap();
}

pub(super) fn read<T>(
    notebook: &Notebook,
    cx: &mut TestAppContext,
    f: impl FnOnce(&StoredWindow, &App) -> T,
) -> T {
    notebook
        .window
        .update(cx, |view, _, cx| f(view, cx))
        .unwrap()
}

pub(super) fn active(notebook: &Notebook, cx: &mut TestAppContext) -> String {
    read(notebook, cx, |view, cx| view.page.read(cx).id().to_owned())
}

/// The text after the caret on its line in the Write editor of the main page, or of the side
/// pane when `side`.
pub(super) fn caret_text(notebook: &Notebook, side: bool, cx: &mut TestAppContext) -> String {
    wait_until(cx, "the page's editor", |cx| {
        read(notebook, cx, |view, _| match side {
            true => view
                .nav
                .side
                .as_ref()
                .is_some_and(|side| side.editor.is_some()),
            false => view.editor.is_some(),
        })
    });
    let editor = read(notebook, cx, |view, cx| {
        let window = match side {
            true => view.nav.side.as_ref().and_then(|side| side.editor.clone()),
            false => view.editor.clone(),
        };
        window.map(|window| window.read(cx).source.clone())
    })
    .expect("the page's editor is showing");
    editor.update(cx, |editor, cx| {
        let caret = editor
            .selections
            .newest::<editor::MultiBufferOffset>(&editor.display_snapshot(cx))
            .head();
        let text = editor.text(cx);
        text[caret.0..]
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    })
}

pub(super) fn palette_items(notebook: &Notebook, cx: &mut TestAppContext) -> Vec<PaletteItem> {
    read(notebook, cx, |view, cx| {
        view.nav
            .palette
            .as_ref()
            .map(|picker| picker.read(cx).delegate.items().to_vec())
            .unwrap_or_default()
    })
}

pub(super) fn type_in_palette(notebook: &Notebook, text: &str, cx: &mut TestAppContext) {
    cx.simulate_input(notebook.window.into(), text);
    let expected = text.to_owned();
    wait_until(cx, "palette results", |cx| {
        read(notebook, cx, |view, cx| {
            view.nav.palette.as_ref().is_some_and(|picker| {
                let picker = picker.read(cx);
                picker.query(cx) == expected && picker.delegate.settled()
            })
        })
    });
}

pub(super) const PAGES: [(&str, &str, &str); 4] = [
    ("a", "Alpha.md", "- apple pie\n"),
    ("b", "Beta.md", "- banana bread with apple\n"),
    ("d", "Daily/2026-10-30.md", "- worked\n"),
    (
        "n",
        "roam/js/clock.md",
        "---\ntitle: roam/js/clock\n---\n- tick\n",
    ),
];

#[gpui::test]
fn find_palette_filters_titles_and_text_then_opens_the_choice(cx: &mut TestAppContext) {
    let notebook = open_notebook(&PAGES, "a", cx);
    wait_until(cx, "the first page", |cx| {
        read(&notebook, cx, |view, _| view.editor.is_some())
    });
    cx.simulate_keystrokes(notebook.window.into(), &key("k"));
    draw(&notebook, cx);
    assert!(read(&notebook, cx, |view, _| view.nav.palette.is_some()));
    type_in_palette(&notebook, "apple", cx);
    let items = palette_items(&notebook, cx);
    assert!(
        matches!(&items[0], PaletteItem::Hit { page, .. } if page == "a" || page == "b"),
        "{items:?}"
    );
    assert!(
        items
            .iter()
            .all(|item| !matches!(item, PaletteItem::Page { .. }))
    );
    cx.simulate_keystrokes(notebook.window.into(), "escape");
    cx.run_until_parked();
    assert!(read(&notebook, cx, |view, _| view.nav.palette.is_none()));

    cx.simulate_keystrokes(notebook.window.into(), &key("k"));
    type_in_palette(&notebook, "bet", cx);
    assert_eq!(
        palette_items(&notebook, cx)[0],
        PaletteItem::Page {
            page: "b".into(),
            title: "Beta".into(),
            path: "Beta.md".into()
        }
    );
    cx.simulate_keystrokes(notebook.window.into(), "enter");
    wait_until(cx, "Beta to open", |cx| active(&notebook, cx) == "b");
    read(&notebook, cx, |view, _| {
        assert!(view.nav.palette.is_none());
        assert_eq!(view.nav.workspace.recent[0], Destination::page("b"));
        assert_eq!(view.nav.workspace.recent[1], Destination::page("a"));
    });

    cx.simulate_keystrokes(notebook.window.into(), &key("k"));
    type_in_palette(&notebook, "2026-10-30", cx);
    assert!(matches!(
        &palette_items(&notebook, cx)[0],
        PaletteItem::Page { page, .. } if page == "d"
    ));
    cx.simulate_keystrokes(notebook.window.into(), "shift-enter");
    wait_until(cx, "the side pane", |cx| {
        read(&notebook, cx, |view, _| {
            view.nav
                .side
                .as_ref()
                .is_some_and(|side| side.editor.is_some())
        })
    });
    assert_eq!(active(&notebook, cx), "b");
}

#[gpui::test]
fn find_palette_lists_blocks_holding_the_typed_text_unsaved_text_included(cx: &mut TestAppContext) {
    let notebook = open_notebook(&PAGES, "a", cx);
    wait_until(cx, "the first page", |cx| {
        read(&notebook, cx, |view, _| view.editor.is_some())
    });
    let editor = read(&notebook, cx, |view, cx| {
        view.editor.as_ref().unwrap().read(cx).source.clone()
    });
    cx.update_window(notebook.window.into(), |_, window, cx| {
        editor.update(cx, |editor, cx| {
            editor.move_to_end(&editor::actions::MoveToEnd, window, cx);
            editor.insert("- a quokka sleeps\n", window, cx);
        })
    })
    .unwrap();
    let client = read(&notebook, cx, |view, cx| view.index_client(cx).unwrap());
    cx.executor().advance_clock(Duration::from_millis(200));
    wait_until(cx, "the unsaved block in the index", |_| {
        futures::executor::block_on(
            client
                .with_generation(|index| index.text_hits("okka sl", 8, 40))
                .unwrap(),
        )
        .unwrap()
        .1
        .len()
            == 1
    });

    cx.simulate_keystrokes(notebook.window.into(), &key("k"));
    type_in_palette(&notebook, "nana bre", cx);
    assert_eq!(
        palette_items(&notebook, cx),
        [
            PaletteItem::Hit {
                page: "b".into(),
                title: "Beta".into(),
                snippet: "banana bread with apple".into(),
                block: None,
                from: Some(0),
            },
            PaletteItem::Create {
                title: "nana bre".into()
            }
        ],
        "the middle of a word matches, which full-text prefixes do not"
    );
    cx.simulate_keystrokes(notebook.window.into(), "escape");
    cx.run_until_parked();

    cx.simulate_keystrokes(notebook.window.into(), &key("k"));
    type_in_palette(&notebook, "okka SL", cx);
    let items = palette_items(&notebook, cx);
    assert!(
        matches!(&items[..], [PaletteItem::Hit { page, snippet, from: Some(_), .. }, PaletteItem::Create { .. }]
            if page == "a" && snippet == "a quokka sleeps"),
        "unsaved text is found: {items:?}"
    );
    cx.simulate_keystrokes(notebook.window.into(), "enter");
    wait_until(cx, "the caret at the found block", |cx| {
        read(&notebook, cx, |view, _| view.nav.palette.is_none())
            && caret_text(&notebook, false, cx).contains("a quokka sleeps")
    });
}

#[gpui::test]
fn palette_creates_a_missing_page_and_refuses_a_taken_name(cx: &mut TestAppContext) {
    let notebook = open_notebook(&PAGES, "a", cx);
    cx.simulate_keystrokes(notebook.window.into(), &key("n"));
    type_in_palette(&notebook, "Gamma Notes", cx);
    assert_eq!(
        palette_items(&notebook, cx),
        [PaletteItem::Create {
            title: "Gamma Notes".into()
        }]
    );
    cx.simulate_keystrokes(notebook.window.into(), "enter");
    wait_until(cx, "the new page", |cx| {
        read(&notebook, cx, |view, cx| {
            view.page
                .read(cx)
                .loaded()
                .is_some_and(|page| page.path.as_deref() == Some("Gamma Notes.md"))
                && view.editor.is_some()
        })
    });
    let created = active(&notebook, cx);
    let store = NotebookStore::open(&notebook.path, "nb", "local").unwrap();
    let checkout = store.checkout(&created, None).unwrap();
    assert_eq!(
        checkout.selected.unwrap().root().field("text").as_str(),
        Some(crate::navigation::NEW_PAGE_TEXT)
    );
    assert_eq!(
        created,
        quire_store::sync::format::page_id_for_path("Gamma Notes.md")
    );

    cx.simulate_keystrokes(notebook.window.into(), &key("n"));
    type_in_palette(&notebook, "alpha", cx);
    assert!(palette_items(&notebook, cx).is_empty());
    cx.simulate_keystrokes(notebook.window.into(), "escape");
    notebook
        .window
        .update(cx, |view, window, cx| {
            view.create("ALPHA".into(), String::new(), false, window, cx)
        })
        .unwrap();
    wait_until(cx, "the refusal", |cx| {
        read(&notebook, cx, |view, _| view.nav.error.is_some())
    });
    assert!(
        read(&notebook, cx, |view, _| view.nav.error.clone().unwrap())
            .contains("ALPHA.md already exists")
    );
    notebook
        .window
        .update(cx, |view, window, cx| {
            view.create("bad/name".into(), String::new(), false, window, cx)
        })
        .unwrap();
    wait_until(cx, "the name refusal", |cx| {
        read(&notebook, cx, |view, _| {
            view.nav
                .error
                .as_ref()
                .is_some_and(|error| error.contains("cannot be used"))
        })
    });
}

#[gpui::test]
fn palette_rejects_results_from_superseded_queries(cx: &mut TestAppContext) {
    let notebook = open_notebook(&PAGES, "a", cx);
    cx.simulate_keystrokes(notebook.window.into(), &key("k"));
    type_in_palette(&notebook, "be", cx);
    let picker = read(&notebook, cx, |view, _| view.nav.palette.clone().unwrap());
    picker.update(cx, |picker, _| {
        let delegate = &mut picker.delegate;
        let current = delegate.requested();
        let stale = crate::navigation::palette::Results {
            pages: Vec::new(),
            found: None,
            live: Vec::new(),
            hits: Vec::new(),
        };
        assert!(!delegate.apply(current - 1, u64::MAX, "b", Ok(stale)));
        let older = crate::navigation::palette::Results {
            pages: Vec::new(),
            found: None,
            live: Vec::new(),
            hits: Vec::new(),
        };
        assert!(!delegate.apply(current, 0, "be", Ok(older)));
        assert!(
            delegate
                .items()
                .iter()
                .any(|item| matches!(item, PaletteItem::Page { page, .. } if page == "b"))
        );
    });
}

fn page_text(notebook: &Notebook, cx: &mut TestAppContext) -> String {
    let page = read(notebook, cx, |view, _| view.page.clone());
    cx.update(|cx| {
        let analysis = page.read(cx).loaded().unwrap().analysis.clone();
        analysis.read(cx).source.read(cx).text()
    })
}

fn editor_focused(notebook: &Notebook, cx: &mut TestAppContext) -> bool {
    notebook
        .window
        .update(cx, |view, window, cx| {
            view.editor
                .as_ref()
                .is_some_and(|editor| super::holds_focus(editor, window, cx))
        })
        .unwrap()
}

#[gpui::test]
fn vim_insert_keys_outside_a_text_field_go_to_the_page_editor(cx: &mut TestAppContext) {
    let notebook = open_notebook(&PAGES, "a", cx);
    wait_until(cx, "the first page", |cx| {
        read(&notebook, cx, |view, _| view.editor.is_some())
    });
    cx.simulate_keystrokes(notebook.window.into(), &key("shift-r"));
    draw(&notebook, cx);
    assert!(!editor_focused(&notebook, cx));
    cx.simulate_keystrokes(notebook.window.into(), "shift-a");
    cx.run_until_parked();
    assert!(editor_focused(&notebook, cx), "Insert keys reach the page");
    cx.simulate_input(notebook.window.into(), "!");
    assert_eq!(page_text(&notebook, cx), "- apple pie!\n");

    cx.simulate_keystrokes(notebook.window.into(), "escape");
    cx.simulate_keystrokes(notebook.window.into(), &key("k"));
    draw(&notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "i");
    cx.run_until_parked();
    assert!(
        !editor_focused(&notebook, cx),
        "a text field keeps its own typing"
    );
}

/// Two creates of one title that start before either is saved, as from two quick New page
/// confirmations, make one page: the second is refused instead of adding a page at the same path
/// or a second version of the first.
#[gpui::test]
fn simultaneous_creates_of_one_title_make_one_page(cx: &mut TestAppContext) {
    let notebook = open_notebook(&PAGES, "a", cx);
    let (storage, index) = read(&notebook, cx, |view, cx| {
        (
            view.session.borrow().storage(),
            view.index_client(cx).unwrap(),
        )
    });
    let create = || {
        crate::navigation::create_page(storage.clone(), index.clone(), "Twin".into(), String::new())
    };
    let (first, second) = futures::executor::block_on(futures::future::join(create(), create()));
    let (created, refused) = match (first, second) {
        (Ok(page), Err(error)) | (Err(error), Ok(page)) => (page, error),
        other => panic!("one create must succeed and one be refused: {other:?}"),
    };
    assert!(refused.contains("Twin.md already exists"), "{refused}");
    settle(&notebook, cx);
    let pages = futures::executor::block_on(crate::query_index::ask(index.pages())).unwrap();
    let twins: Vec<_> = pages
        .iter()
        .filter(|listed| listed.page.path == "Twin.md")
        .collect();
    assert_eq!(twins.len(), 1, "{twins:?}");
    assert_eq!(twins[0].page.page.to_lossy_string(), created);
    let store = NotebookStore::open(&notebook.path, "nb", "local").unwrap();
    assert_eq!(store.heads(&created).unwrap().len(), 1, "one version");
}

/// When a renamed page keeps the identity a title's path derives, two simultaneous creates of
/// that title both take fresh identities; the store still lets only one live page hold the path.
#[gpui::test]
fn simultaneous_creates_beside_a_renamed_page_make_one_page(cx: &mut TestAppContext) {
    let derived = quire_store::sync::format::page_id_for_path("Twin.md");
    let notebook = open_notebook(
        &[
            ("a", "Apple.md", "- apple pie\n"),
            (&derived, "Renamed.md", "- once called Twin\n"),
        ],
        "a",
        cx,
    );
    let (storage, index) = read(&notebook, cx, |view, cx| {
        (
            view.session.borrow().storage(),
            view.index_client(cx).unwrap(),
        )
    });
    let create = || {
        crate::navigation::create_page(storage.clone(), index.clone(), "Twin".into(), String::new())
    };
    let (first, second) = futures::executor::block_on(futures::future::join(create(), create()));
    let (created, refused) = match (first, second) {
        (Ok(page), Err(error)) | (Err(error), Ok(page)) => (page, error),
        other => panic!("one create must succeed and one be refused: {other:?}"),
    };
    assert_ne!(created, derived, "the renamed page keeps its identity");
    assert!(refused.contains("Twin.md already exists"), "{refused}");
    let store = NotebookStore::open(&notebook.path, "nb", "local").unwrap();
    assert_eq!(
        store.page_at("Twin.md").unwrap().map(|(page, _)| page),
        Some(created)
    );
    settle(&notebook, cx);
    let pages = futures::executor::block_on(crate::query_index::ask(index.pages())).unwrap();
    let paths: Vec<_> = pages
        .iter()
        .map(|listed| listed.page.path.as_str())
        .filter(|path| *path != "Apple.md")
        .collect();
    assert_eq!(paths, ["Renamed.md", "Twin.md"]);
}

/// rt leaves keys in a dialog to the dialog, so an Insert key in the Delete dialog, which has
/// no text field, keeps focus there instead of starting Insert mode in the page.
#[gpui::test]
fn vim_insert_keys_in_a_dialog_stay_in_the_dialog(cx: &mut TestAppContext) {
    let notebook = open_notebook(&PAGES, "a", cx);
    wait_until(cx, "the first page", |cx| {
        read(&notebook, cx, |view, _| view.editor.is_some())
    });
    cx.dispatch_action(notebook.window.into(), crate::navigation::DeletePage);
    wait_until(cx, "the Delete dialog", |cx| {
        read(&notebook, cx, |view, cx| {
            view.nav
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.read(cx).can_confirm())
        })
    });
    draw(&notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "a");
    cx.run_until_parked();
    assert!(!editor_focused(&notebook, cx), "the dialog keeps focus");
    assert!(read(&notebook, cx, |view, _| view.nav.dialog.is_some()));
    assert_eq!(page_text(&notebook, cx), "- apple pie\n");
}

#[gpui::test]
fn notebook_ctrl_keys_win_over_vim_inside_a_page(cx: &mut TestAppContext) {
    let notebook = open_notebook(&PAGES, "a", cx);
    cx.update(|cx| cx.bind_keys(crate::navigation::inside_pages(false)));
    wait_until(cx, "the first page", |cx| {
        read(&notebook, cx, |view, _| view.editor.is_some())
    });
    draw(&notebook, cx);
    assert!(editor_focused(&notebook, cx));
    cx.simulate_keystrokes(notebook.window.into(), "ctrl-k");
    draw(&notebook, cx);
    assert!(
        read(&notebook, cx, |view, _| view.nav.palette.is_some()),
        "Ctrl-K finds a page instead of Vim's digraph"
    );
    cx.simulate_keystrokes(notebook.window.into(), "escape");
    draw(&notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "ctrl-\\");
    wait_until(cx, "the side pane", |cx| {
        read(&notebook, cx, |view, _| view.nav.side.is_some())
    });
    notebook
        .window
        .update(cx, |view, window, cx| view.focus_active(window, cx))
        .unwrap();
    super::file_tests::visit(&notebook, Destination::page("b"), cx);
    wait_until(cx, "Beta's editor", |cx| {
        read(&notebook, cx, |view, _| view.editor.is_some())
    });
    draw(&notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "i ctrl-w");
    draw(&notebook, cx);
    assert_eq!(
        active(&notebook, cx),
        "a",
        "Ctrl-W closes the tab in Insert mode instead of deleting a word"
    );
}

/// A page left zoomed takes the keyboard in its zoom when it is shown again, and a jump to a block
/// the zoom hides shows the whole page.
#[gpui::test]
fn a_zoomed_page_takes_the_keyboard_where_it_shows(cx: &mut TestAppContext) {
    let pages = [
        ("z", "Zoomed.md", "- Parent ^p\n  - Child ^c\n- Last ^l\n"),
        ("b", "Beta.md", "- banana\n"),
    ];
    let notebook = open_notebook(&pages, "z", cx);
    super::fold_tests::show_written(&notebook, cx);
    let visit = |page: &str, jump: Option<crate::navigation::Jump>, cx: &mut TestAppContext| {
        notebook
            .window
            .update(cx, |view, window, cx| {
                view.open_page_at(page.into(), jump, false, window, cx)
            })
            .unwrap();
        wait_until(cx, "the page", |cx| {
            draw(&notebook, cx);
            read(&notebook, cx, |view, cx| {
                view.page.read(cx).id() == page && view.editor.is_some()
            })
        });
    };
    let shown = |cx: &mut TestAppContext| {
        notebook
            .window
            .update(cx, |view, window, cx| {
                let editor = view.editor.clone().unwrap();
                let editor = editor.read(cx);
                (
                    editor.zooms[0].is_some(),
                    editor.shown_focus(cx).is_focused(window),
                )
            })
            .unwrap()
    };
    notebook
        .window
        .update(cx, |view, window, cx| view.focus_active(window, cx))
        .unwrap();
    draw(&notebook, cx);
    cx.dispatch_action(notebook.window.into(), crate::outline::ZoomIn);
    wait_until(cx, "the zoom", |cx| shown(cx) == (true, true));
    visit("b", None, cx);
    visit("z", None, cx);
    assert_eq!(shown(cx), (true, true), "the hidden page took the keyboard");
    visit("z", Some(crate::navigation::Jump::block("l")), cx);
    wait_until(cx, "the whole page", |cx| shown(cx) == (false, true));
}

/// Focus goes back only to something on screen: Help outlives the palette it was opened over, and
/// the side pane closes while a browser, not the page, is shown.
#[gpui::test]
fn focus_returns_to_what_is_on_screen(cx: &mut TestAppContext) {
    let notebook = open_notebook(&PAGES, "a", cx);
    wait_until(cx, "the first page", |cx| {
        read(&notebook, cx, |view, _| view.editor.is_some())
    });
    let run = |action: &dyn gpui::Action, cx: &mut TestAppContext| {
        cx.update_window(notebook.window.into(), |_, window, cx| {
            window.dispatch_action(action.boxed_clone(), cx)
        })
        .unwrap();
        for _ in 0..3 {
            cx.run_until_parked();
            draw(&notebook, cx);
        }
    };
    let on_screen = |cx: &mut TestAppContext| {
        notebook
            .window
            .update(cx, |view, window, cx| {
                window
                    .focused(cx)
                    .is_some_and(|focused| view.nav.loading_focus.contains(&focused, window))
            })
            .unwrap()
    };
    run(&crate::navigation::FindPage, cx);
    run(&crate::help::OpenHelp, cx);
    assert!(read(&notebook, cx, |view, _| view.nav.palette.is_none()));
    cx.simulate_keystrokes(notebook.window.into(), "escape");
    draw(&notebook, cx);
    assert!(read(&notebook, cx, |view, _| view.help.is_none()));
    assert!(on_screen(cx), "Help gave focus back to the closed palette");
    run(&crate::navigation::ToggleSidePane, cx);
    run(&crate::navigation::ShowTasks, cx);
    run(&crate::navigation::ToggleSidePane, cx);
    assert!(
        on_screen(cx),
        "the closing side pane focused the hidden page"
    );
}
