use super::super::*;
use super::file_tests::{dialog_error, rename_to, summary, visit};
use super::tests::{Notebook, active, draw, read, settle, wait_until};
use crate::page_persistence::PagePersistence;
use gpui::TestAppContext;
use quire_core::workspace::Destination;
use quire_store::sync::format::page_id_for_path;
use std::{fs, time::Duration};

pub(super) struct FolderNotebook {
    pub(super) notebook: Notebook,
    pub(super) folder: tempfile::TempDir,
    /// Stands in for the system Trash: deleted items move here, numbered in order.
    bin: tempfile::TempDir,
}

impl FolderNotebook {
    fn file(&self, path: &str) -> std::path::PathBuf {
        self.folder.path().join(path)
    }

    fn trashed(&self, item: usize) -> std::path::PathBuf {
        self.bin.path().join(item.to_string())
    }
}

pub(super) fn open_folder(
    files: &[(&str, &str)],
    first: &str,
    cx: &mut TestAppContext,
) -> FolderNotebook {
    open_folder_with(files, &[], first, cx)
}

/// Opens a folder whose Quire state folder already holds `state_files`, as a crash leaves it.
fn open_folder_with(
    files: &[(&str, &str)],
    state_files: &[(&str, &str)],
    first: &str,
    cx: &mut TestAppContext,
) -> FolderNotebook {
    open_prepared(files, first, |_, state| write_files(state, state_files), cx)
}

fn write_files(root: &std::path::Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let target = root.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, text).unwrap();
    }
}

/// Opens a folder after `prepare` sets up the notebook folder and Quire's state folder.
fn open_prepared(
    files: &[(&str, &str)],
    first: &str,
    prepare: impl FnOnce(&std::path::Path, &std::path::Path),
    cx: &mut TestAppContext,
) -> FolderNotebook {
    cx.update(|cx| init(cx).unwrap());
    let folder = tempfile::tempdir().unwrap();
    write_files(folder.path(), files);
    let state = tempfile::tempdir().unwrap();
    prepare(folder.path(), state.path());
    let bin = tempfile::tempdir().unwrap();
    let into = bin.path().to_owned();
    let trash: quire_store::folder_notebook::Trash = std::sync::Arc::new(move |path| {
        let next = fs::read_dir(&into)?.count();
        Ok(fs::rename(path, into.join(next.to_string()))?)
    });
    let mut session =
        NotebookSession::open_folder(folder.path().into(), state.path().into(), Some(trash))
            .unwrap();
    let page = cx.update(|cx| session.open_page(page_id_for_path(first), cx));
    let database = state.path().join("folder.sqlite");
    let window = super::tests::show(cx, |window, cx| {
        StoredWindow::new(
            session,
            page.clone(),
            database.clone(),
            "folder".into(),
            window,
            cx,
        )
    });
    let notebook = Notebook {
        _root: state,
        path: database,
        window,
    };
    settle(&notebook, cx);
    FolderNotebook {
        notebook,
        folder,
        bin,
    }
}

fn persistence(notebook: &Notebook, cx: &mut TestAppContext) -> Entity<PagePersistence> {
    read(notebook, cx, |view, cx| {
        view.page.read(cx).persistence().cloned().unwrap()
    })
}

fn text(notebook: &Notebook, cx: &mut TestAppContext) -> String {
    let persistence = persistence(notebook, cx);
    cx.update(|cx| persistence.read(cx).buffer().read(cx).text())
}

fn changed(notebook: &Notebook, paths: &[&str], cx: &mut TestAppContext) {
    let paths = paths.iter().map(|path| path.to_string()).collect();
    notebook
        .window
        .update(cx, |view, _, cx| view.folder_changed(Some(paths), cx))
        .unwrap();
}

fn search(notebook: &Notebook, query: &str, cx: &mut TestAppContext) -> Vec<String> {
    let client = read(notebook, cx, |view, cx| view.index_client(cx).unwrap());
    futures::executor::block_on(client.search(query.into()).unwrap())
        .unwrap()
        .into_iter()
        .map(|hit| hit.source.path)
        .collect()
}

#[gpui::test]
fn folder_notebooks_index_their_files_and_follow_outside_edits(cx: &mut TestAppContext) {
    let opened = open_folder(
        &[
            ("Alpha.md", "- links to [[Beta]]\n"),
            ("Beta.md", "- bee\n"),
            (".hidden/Gamma.md", "- hidden\n"),
        ],
        "Alpha.md",
        cx,
    );
    let notebook = &opened.notebook;
    let titles = read(notebook, cx, |view, _| {
        view.nav
            .pages
            .iter()
            .map(|listed| listed.page.title.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(titles, ["Alpha", "Beta"]);
    assert_eq!(search(notebook, "bee", cx), ["Beta.md"]);

    fs::write(opened.file("Alpha.md"), "- reloaded [[Beta]]\n").unwrap();
    changed(notebook, &["Alpha.md"], cx);
    wait_until(cx, "the open page to reload", |cx| {
        text(notebook, cx) == "- reloaded [[Beta]]\n"
    });
    fs::write(opened.file("Beta.md"), "- wasp\n").unwrap();
    changed(notebook, &["Beta.md"], cx);
    wait_until(cx, "the closed page to be reindexed", |cx| {
        search(notebook, "wasp", cx) == ["Beta.md"]
    });
    assert!(search(notebook, "bee", cx).is_empty());

    let page = persistence(notebook, cx);
    page.update(cx, |page, cx| {
        page.buffer()
            .update(cx, |buffer, cx| buffer.edit([(0..0, "- mine\n")], None, cx))
    });
    fs::write(opened.file("Alpha.md"), "- theirs\n").unwrap();
    changed(notebook, &["Alpha.md"], cx);
    wait_until(cx, "the conflict", |cx| {
        read(notebook, cx, |view, cx| view.conflicted(cx).is_some())
    });
    draw(notebook, cx);
    assert_eq!(text(notebook, cx), "- mine\n- reloaded [[Beta]]\n");
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    assert_eq!(
        fs::read_to_string(opened.file("Alpha.md")).unwrap(),
        "- theirs\n",
        "autosave never overwrites the changed file"
    );

    notebook
        .window
        .update(cx, |view, window, cx| view.save_conflict_copy(window, cx))
        .unwrap();
    wait_until(cx, "the copy to open", |cx| {
        active(notebook, cx) != page_id_for_path("Alpha.md")
    });
    let copy = fs::read_dir(opened.folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with("Alpha (recovered"))
        .expect("the copy is a new note in the folder");
    assert_eq!(
        fs::read_to_string(opened.file(&copy)).unwrap(),
        "- mine\n- reloaded [[Beta]]\n"
    );
    wait_until(cx, "the disk version", |cx| {
        page.read_with(cx, |page, cx| {
            page.conflict().is_none() && page.buffer().read(cx).text() == "- theirs\n"
        })
    });
    assert_eq!(
        fs::read_to_string(opened.file("Alpha.md")).unwrap(),
        "- theirs\n"
    );
}

#[gpui::test]
fn the_folder_watcher_reloads_an_open_page_edited_elsewhere(cx: &mut TestAppContext) {
    let opened = open_folder(&[("Note.md", "- one\n")], "Note.md", cx);
    let notebook = &opened.notebook;
    notebook
        .window
        .update(cx, |view, _, cx| view.watch_folder(cx))
        .unwrap();
    let mut attempts = 0;
    wait_until(cx, "the watcher to reload the page", |cx| {
        // The watcher starts asynchronously; keep editing until it reports a change.
        if attempts % 25 == 0 {
            fs::write(opened.file("Note.md"), format!("- edited {attempts}\n")).unwrap();
        }
        attempts += 1;
        text(notebook, cx).starts_with("- edited")
    });
}

#[gpui::test]
fn deleting_a_folder_page_moves_it_to_the_trash_and_forgets_it(cx: &mut TestAppContext) {
    let opened = open_folder(
        &[
            ("Keep.md", "- keep\n"),
            ("Old.md", "- Original\n"),
            ("Links.md", "- [[Old]]\n"),
        ],
        "Keep.md",
        cx,
    );
    let notebook = &opened.notebook;
    let old = page_id_for_path("Old.md");
    visit(notebook, Destination::page(&old), cx);
    notebook
        .window
        .update(cx, |view, _, cx| view.toggle_favorite(cx))
        .unwrap();
    wait_until(cx, "Old's editor", |cx| {
        read(notebook, cx, |view, cx| {
            view.editor.is_some() && view.page.read(cx).id() == old
        })
    });
    draw(notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "i x escape");
    cx.dispatch_action(notebook.window.into(), crate::navigation::DeletePage);
    let (heading, detail, _) = summary(notebook, cx);
    assert_eq!(heading, "Delete Old?");
    assert_eq!(
        detail,
        "1 link from other pages will point to a missing page. The files go to the system Trash, where you can restore them."
    );
    draw(notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "enter");
    wait_until(cx, "the deletion", |cx| {
        read(notebook, cx, |view, _| view.nav.dialog.is_none())
    });
    assert!(!opened.file("Old.md").exists());
    assert_eq!(
        fs::read_to_string(opened.trashed(0)).unwrap(),
        "x- Original\n",
        "unsaved typing is saved before the note goes to the Trash"
    );
    read(notebook, cx, |view, cx| {
        let gone = Destination::page(&old);
        assert!(!view.nav.workspace.tabs.contains(&gone));
        assert!(!view.nav.workspace.favorites.contains(&gone));
        assert!(!view.nav.workspace.recent.contains(&gone));
        assert!(
            view.session
                .borrow()
                .open_pages()
                .iter()
                .all(|page| page.read(cx).id() != old)
        );
    });
    assert_eq!(active(notebook, cx), page_id_for_path("Keep.md"));
    wait_until(cx, "the page list without Old", |cx| {
        read(notebook, cx, |view, _| {
            view.nav.catalogue.is_none() && view.nav.title(&old).is_none()
        })
    });
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert!(!opened.file("Old.md").exists(), "nothing revives the note");
}

#[gpui::test]
fn deleting_a_folder_moves_it_whole_unless_a_page_appeared_or_changed(cx: &mut TestAppContext) {
    let opened = open_folder(
        &[
            ("Keep.md", "- keep\n"),
            ("Projects/A.md", "- a\n"),
            ("Projects/Deep/B.md", "- b\n"),
            ("Projects/photo.png", "png"),
        ],
        "Keep.md",
        cx,
    );
    let notebook = &opened.notebook;
    let ask = |cx: &mut TestAppContext| {
        notebook
            .window
            .update(cx, |view, window, cx| {
                view.ask_delete(
                    crate::file_actions::Target::Folder("Projects".into()),
                    window,
                    cx,
                )
            })
            .unwrap();
        summary(notebook, cx)
    };
    let (heading, detail, listed) = ask(cx);
    assert_eq!(
        heading,
        "Delete Projects with its 2 pages and 1 other file?"
    );
    assert_eq!(
        detail,
        "No other page links here. The files go to the system Trash, where you can restore them."
    );
    assert_eq!(listed, ["Projects/A.md", "Projects/Deep/B.md"]);
    fs::write(opened.file("Projects/Late.md"), "- late\n").unwrap();
    draw(notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "enter");
    wait_until(cx, "the refusal", |cx| dialog_error(notebook, cx).is_some());
    assert_eq!(
        dialog_error(notebook, cx).unwrap(),
        "Projects/Late.md appeared in Projects after you chose to delete it. Nothing was deleted; try again."
    );
    cx.simulate_keystrokes(notebook.window.into(), "escape");
    fs::remove_file(opened.file("Projects/Late.md")).unwrap();

    ask(cx);
    fs::write(opened.file("Projects/A.md"), "- edited elsewhere\n").unwrap();
    draw(notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "enter");
    wait_until(cx, "the stale refusal", |cx| {
        dialog_error(notebook, cx).is_some()
    });
    assert_eq!(
        dialog_error(notebook, cx).unwrap(),
        crate::file_actions::STALE_DELETION
    );
    assert!(!opened.trashed(0).exists());
    cx.simulate_keystrokes(notebook.window.into(), "escape");

    ask(cx);
    draw(notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "enter");
    wait_until(cx, "the folder deletion", |cx| {
        read(notebook, cx, |view, _| view.nav.dialog.is_none())
    });
    assert!(!opened.file("Projects").exists());
    assert_eq!(
        fs::read_to_string(opened.trashed(0).join("photo.png")).unwrap(),
        "png"
    );
    assert_eq!(
        fs::read_to_string(opened.trashed(0).join("A.md")).unwrap(),
        "- edited elsewhere\n"
    );
    assert!(opened.file("Keep.md").exists());
}

/// The Quire-notebook rename fixture (`file_tests::RENAMED`) as files.
const RENAMED: [(&str, &str); 4] = [
    (
        "Old name.md",
        "---\ntags: [x]\ntitle: \"Old name\"\n---\n- Body ^stable [[Old name]]\n",
    ),
    (
        "Links.md",
        "- [[Old name]] and [[Old name#Part|alias]] and ![[Old name#^stable]]\r\n- `[[Old name]]` [x](Old%20name.md) [[Keep]]\r\n",
    ),
    ("Notes/Plan.md", "- see [[Old name]]\n"),
    ("Keep.md", "- keep\n"),
];

#[gpui::test]
fn renaming_a_folder_page_moves_its_file_rewrites_links_and_keeps_its_tabs(
    cx: &mut TestAppContext,
) {
    let opened = open_folder(&RENAMED, "Notes/Plan.md", cx);
    let notebook = &opened.notebook;
    let (old, new) = (
        page_id_for_path("Old name.md"),
        page_id_for_path("New name.md"),
    );
    wait_until(cx, "Plan's editor", |cx| {
        read(notebook, cx, |view, _| view.editor.is_some())
    });
    draw(notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "i y escape");
    visit(notebook, Destination::page(&old), cx);
    notebook
        .window
        .update(cx, |view, _, cx| view.toggle_favorite(cx))
        .unwrap();
    wait_until(cx, "Old name's editor", |cx| {
        read(notebook, cx, |view, cx| {
            view.editor.is_some() && view.page.read(cx).id() == old
        })
    });
    cx.dispatch_action(notebook.window.into(), crate::navigation::RenamePage);
    rename_to(notebook, "New name", cx);
    wait_until(cx, "the rename", |cx| {
        read(notebook, cx, |view, _| view.nav.dialog.is_none())
    });
    // The same text the Quire-notebook rename writes, through `quire_core::relocate`.
    assert_eq!(
        fs::read_to_string(opened.file("New name.md")).unwrap(),
        "---\ntags: [x]\ntitle: \"New name\"\n---\n- Body ^stable [[New name]]\n"
    );
    assert_eq!(
        fs::read_to_string(opened.file("Links.md")).unwrap(),
        "- [[New name]] and [[New name#Part|alias]] and ![[New name#^stable]]\r\n- `[[Old name]]` [x](New%20name.md) [[Keep]]\r\n"
    );
    assert_eq!(
        fs::read_to_string(opened.file("Notes/Plan.md")).unwrap(),
        "y- see [[New name]]\n"
    );
    assert!(!opened.file("Old name.md").exists());
    let state = notebook.path.parent().unwrap().to_owned();
    let archived: Vec<String> = fs::read_dir(state.join("retired"))
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(archived, [RENAMED[0].1], "the old file is archived");
    assert_eq!(fs::read_dir(state.join("transactions")).unwrap().count(), 0);

    wait_until(cx, "the new page to open", |cx| active(notebook, cx) == new);
    read(notebook, cx, |view, _| {
        let renamed = Destination::page(&new);
        assert!(view.nav.workspace.favorites.contains(&renamed));
        assert!(view.nav.workspace.tabs.contains(&renamed));
        assert!(!view.nav.workspace.tabs.contains(&Destination::page(&old)));
    });
    wait_until(cx, "the page list with the new name", |cx| {
        read(notebook, cx, |view, _| {
            view.nav.renamed.is_empty()
                && view.nav.title(&new) == Some("New name")
                && view.nav.title(&old).is_none()
        })
    });
    wait_until(cx, "the renamed page's editor", |cx| {
        read(notebook, cx, |view, cx| {
            view.editor.is_some() && view.page.read(cx).id() == new
        })
    });
    draw(notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "i z escape");
    cx.simulate_keystrokes(notebook.window.into(), &super::tests::key("s"));
    wait_until(cx, "the save after renaming", |_| {
        fs::read_to_string(opened.file("New name.md"))
            .unwrap()
            .starts_with('z')
    });
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert!(
        !opened.file("Old name.md").exists(),
        "no later save revives the old file"
    );
}

#[gpui::test]
fn renaming_a_folder_page_refuses_taken_names_and_files_created_meanwhile(cx: &mut TestAppContext) {
    let opened = open_folder(&RENAMED, "Old name.md", cx);
    let notebook = &opened.notebook;
    wait_until(cx, "Old name's editor", |cx| {
        read(notebook, cx, |view, _| view.editor.is_some())
    });
    cx.dispatch_action(notebook.window.into(), crate::navigation::RenamePage);
    rename_to(notebook, "keep", cx);
    wait_until(cx, "the refusal", |cx| dialog_error(notebook, cx).is_some());
    assert_eq!(
        dialog_error(notebook, cx).unwrap(),
        quire_core::relocate::TAKEN
    );
    // A file the index has not seen yet is still never replaced.
    fs::write(opened.file("fresh.md"), "- someone else's\n").unwrap();
    rename_to(notebook, "Fresh", cx);
    wait_until(cx, "the second refusal", |cx| {
        dialog_error(notebook, cx).is_some_and(|error| error.contains("already exists"))
    });
    assert_eq!(
        fs::read_to_string(opened.file("fresh.md")).unwrap(),
        "- someone else's\n"
    );
    for (path, text) in RENAMED {
        assert_eq!(fs::read_to_string(opened.file(path)).unwrap(), text);
    }
}

#[gpui::test]
fn a_rename_interrupted_by_a_crash_finishes_on_open_and_says_so(cx: &mut TestAppContext) {
    let old = "- old [[Old]]\n";
    let journal = serde_json::json!({
        "edits": [
            {
                "path": "New.md",
                "text": "- old [[New]]\n",
                "expectedRevision": null,
                "historyFrom": "Old.md",
            },
            {
                "path": "Old.md",
                "text": "",
                "expectedRevision": quire_store::folder_notebook::revision(old),
                "remove": true,
                "retirement": "0123456789abcdef0123456789abcdef",
            },
        ],
        "createdAt": 1,
    })
    .to_string();
    let opened = open_folder_with(
        &[("Old.md", old), ("Keep.md", "- keep\n")],
        &[("transactions/interrupted.json", &journal)],
        "Keep.md",
        cx,
    );
    let notebook = &opened.notebook;
    notebook
        .window
        .update(cx, |view, _, cx| view.load_folder_notices(cx))
        .unwrap();
    wait_until(cx, "the notice", |cx| {
        read(notebook, cx, |view, _| !view.folder.notices.is_empty())
    });
    let notices = read(notebook, cx, |view, _| view.folder.notices.clone());
    assert_eq!(notices.len(), 1);
    assert!(notices[0].starts_with("Finished an interrupted change"));
    draw(notebook, cx);
    assert_eq!(
        fs::read_to_string(opened.file("New.md")).unwrap(),
        "- old [[New]]\n"
    );
    assert!(!opened.file("Old.md").exists());
}

/// A rename journal whose old note changed before the next open, so the change stays stuck.
fn open_stuck(cx: &mut TestAppContext) -> FolderNotebook {
    let old = "- old [[Old]]\n";
    let journal = serde_json::json!({
        "edits": [
            {
                "path": "New.md",
                "text": "- old [[New]]\n",
                "expectedRevision": null,
                "historyFrom": "Old.md",
            },
            {
                "path": "Old.md",
                "text": "",
                "expectedRevision": quire_store::folder_notebook::revision(old),
                "remove": true,
                "retirement": "0123456789abcdef0123456789abcdef",
            },
        ],
        "createdAt": 1,
    })
    .to_string();
    let opened = open_folder_with(
        &[
            ("Old.md", "- edited after the crash\n"),
            ("Keep.md", "- keep\n"),
        ],
        &[("transactions/interrupted.json", &journal)],
        "Keep.md",
        cx,
    );
    opened
        .notebook
        .window
        .update(cx, |view, _, cx| view.load_folder_notices(cx))
        .unwrap();
    wait_until(cx, "the stuck change", |cx| {
        read(&opened.notebook, cx, |view, _| {
            !view.folder.stuck.is_empty()
        })
    });
    opened
}

fn resolve(
    notebook: &Notebook,
    resolution: super::folder::Resolution,
    cx: &mut TestAppContext,
) -> Vec<String> {
    let before = read(notebook, cx, |view, _| view.folder.notices.len());
    notebook
        .window
        .update(cx, |view, _, cx| {
            view.resolve_stuck("interrupted.json".into(), resolution, cx)
        })
        .unwrap();
    wait_until(cx, "the resolution", |cx| {
        read(notebook, cx, |view, _| {
            view.folder.resolving.is_none()
                && (view.folder.notices.len() > before || view.folder.error.is_some())
        })
    });
    read(notebook, cx, |view, _| {
        view.folder
            .notices
            .iter()
            .skip(before)
            .map(|notice| notice.to_string())
            .chain(view.folder.error.iter().map(|error| error.to_string()))
            .collect()
    })
}

#[gpui::test]
fn a_stuck_change_is_listed_and_finishes_on_retry_once_its_note_is_put_back(
    cx: &mut TestAppContext,
) {
    let opened = open_stuck(cx);
    let notebook = &opened.notebook;
    let summary = read(notebook, cx, |view, _| view.folder.stuck[0].summary());
    assert_eq!(
        summary,
        "Changed since the change was planned: Old.md. Already updated: New.md."
    );
    draw(notebook, cx);
    let refused = resolve(notebook, super::folder::Resolution::Retry, cx);
    assert_eq!(refused.len(), 1);
    assert!(refused[0].contains("Old.md"), "{refused:?}");
    assert!(refused[0].ends_with("Put the note back or set the change aside."));
    assert_eq!(
        fs::read_to_string(opened.file("Old.md")).unwrap(),
        "- edited after the crash\n",
        "a retry never overwrites the newer note"
    );

    fs::write(opened.file("Old.md"), "- old [[Old]]\n").unwrap();
    notebook
        .window
        .update(cx, |view, _, _| view.folder.error = None)
        .unwrap();
    assert_eq!(
        resolve(notebook, super::folder::Resolution::Retry, cx),
        ["Finished the interrupted change. Its notes and links are now saved."]
    );
    assert!(!opened.file("Old.md").exists());
    assert_eq!(
        fs::read_to_string(opened.file("New.md")).unwrap(),
        "- old [[New]]\n"
    );
    assert!(read(notebook, cx, |view, _| view.folder.stuck.is_empty()));
}

#[gpui::test]
fn a_stuck_change_set_aside_leaves_both_notes_and_keeps_its_journal(cx: &mut TestAppContext) {
    let opened = open_stuck(cx);
    let notebook = &opened.notebook;
    draw(notebook, cx);
    let notices = resolve(notebook, super::folder::Resolution::SetAside, cx);
    assert_eq!(notices.len(), 1);
    let kept = notebook
        .path
        .parent()
        .unwrap()
        .join("transactions/set-aside/interrupted.json");
    assert_eq!(
        notices[0],
        format!(
            "Set the interrupted change aside. Its notes stay as they are now; every version it planned is kept in {}.",
            kept.display()
        )
    );
    assert!(kept.exists());
    assert_eq!(
        fs::read_to_string(opened.file("Old.md")).unwrap(),
        "- edited after the crash\n"
    );
    assert!(opened.file("New.md").exists());
    assert!(read(notebook, cx, |view, _| view.folder.stuck.is_empty()));
}

#[gpui::test]
fn reference_drafts_are_offered_for_review_and_settle_only_on_their_base(cx: &mut TestAppContext) {
    use quire_store::folder_notebook::revision;
    let opened = open_prepared(
        &[("A.md", "- a\n"), ("B.md", "- b changed\n")],
        "A.md",
        |folder, _| {
            // The reference app's device database, as `VaultFiles` creates it.
            let device = folder.join(".quire/devices/6f1c2b3a-0d4e-4f5a-8b9c-0123456789ab");
            fs::create_dir_all(&device).unwrap();
            let database =
                quire_store::database::open_writable(&device.join("durability.sqlite")).unwrap();
            database
                .exec("CREATE TABLE pending (path TEXT PRIMARY KEY, text TEXT NOT NULL, expected_revision TEXT, saved_at INTEGER NOT NULL)")
                .unwrap()()
            .unwrap();
            for (path, text, base) in [
                ("A.md", "- a from rt\n", "- a\n"),
                ("B.md", "- b from rt\n", "- b\n"),
            ] {
                database
                    .exec_bound("INSERT INTO pending VALUES (?,?,?,?)")
                    .unwrap()((path, text, revision(base), 5_i64))
                .unwrap();
            }
        },
        cx,
    );
    let notebook = &opened.notebook;
    notebook
        .window
        .update(cx, |view, _, cx| view.load_folder_notices(cx))
        .unwrap();
    wait_until(cx, "the recovered drafts", |cx| {
        read(notebook, cx, |view, _| view.folder.recovered.len() == 2)
    });
    let notices = read(notebook, cx, |view, _| view.folder.notices.clone());
    assert!(
        notices[0].starts_with("Recovered 2 unsaved drafts from the reference app: A.md, B.md")
    );
    draw(notebook, cx);

    // The page shown at open settles its draft: its base is the file's current version.
    wait_until(cx, "A's draft to be saved", |_| {
        fs::read_to_string(opened.file("A.md")).unwrap() == "- a from rt\n"
    });
    let b = page_id_for_path("B.md");
    notebook
        .window
        .update(cx, |view, window, cx| {
            view.open_page(b.clone(), false, window, cx)
        })
        .unwrap();
    wait_until(cx, "B's conflict", |cx| {
        read(notebook, cx, |view, cx| {
            view.page.read(cx).id() == b && view.conflicted(cx).is_some()
        })
    });
    assert_eq!(text(notebook, cx), "- b from rt\n");
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    assert_eq!(
        fs::read_to_string(opened.file("B.md")).unwrap(),
        "- b changed\n",
        "a draft made from another version never overwrites the file"
    );
}

#[gpui::test]
fn a_change_the_watcher_missed_is_reread_periodically_and_on_activating_the_window(
    cx: &mut TestAppContext,
) {
    let opened = open_folder(&[("Note.md", "- one\n")], "Note.md", cx);
    let notebook = &opened.notebook;
    wait_until(cx, "Note's editor", |cx| {
        read(notebook, cx, |view, _| view.editor.is_some())
    });
    notebook
        .window
        .update(cx, |view, window, cx| {
            view.rescan_folder_backstop(window, cx)
        })
        .unwrap();
    fs::write(opened.file("Note.md"), "- two\n").unwrap();
    cx.executor().advance_clock(Duration::from_secs(29));
    cx.run_until_parked();
    assert_eq!(text(notebook, cx), "- one\n", "nothing told Quire yet");
    cx.executor().advance_clock(Duration::from_secs(1));
    wait_until(cx, "the periodic reread", |cx| {
        text(notebook, cx) == "- two\n"
    });

    fs::write(opened.file("Note.md"), "- three\n").unwrap();
    let mut window = gpui::VisualTestContext::from_window(notebook.window.into(), cx);
    window.deactivate_window();
    assert_eq!(text(notebook, cx), "- two\n");
    notebook
        .window
        .update(cx, |_, window, _| window.activate_window())
        .unwrap();
    // Without advancing the clock, so the periodic reread cannot be what finds the change.
    crate::test_wait::until(
        cx,
        Duration::from_millis(2),
        crate::test_wait::park,
        |cx| text(notebook, cx) == "- three\n",
        |_| "the reread on activating the window".into(),
    );
}

#[gpui::test]
fn reference_history_is_taken_in_after_the_first_page_loads(cx: &mut TestAppContext) {
    use quire_store::folder_notebook::revision;
    const VERSIONS: i64 = 600;
    let opened = open_prepared(
        &[("Note.md", "- now\n")],
        "Note.md",
        |folder, _| {
            let device = folder.join(".quire/devices/6f1c2b3a-0d4e-4f5a-8b9c-0123456789ab");
            fs::create_dir_all(&device).unwrap();
            let database =
                quire_store::database::open_writable(&device.join("durability.sqlite")).unwrap();
            for sql in [
                "CREATE TABLE contents (hash TEXT PRIMARY KEY, codec TEXT NOT NULL, data BLOB NOT NULL)",
                "CREATE TABLE history (id INTEGER PRIMARY KEY, path TEXT NOT NULL, content TEXT NOT NULL, revision TEXT NOT NULL, saved_at INTEGER NOT NULL)",
                "BEGIN",
            ] {
                database.exec(sql).unwrap()().unwrap();
            }
            for day in 0..VERSIONS {
                let text = format!("- version {day}\n");
                let hash = quire_store::sync::format::sha256(&text);
                database
                    .exec_bound("INSERT INTO contents VALUES (?,'raw',?)")
                    .unwrap()((hash.as_str(), text.as_bytes()))
                .unwrap();
                database
                    .exec_bound("INSERT INTO history(path,content,revision,saved_at) VALUES ('Note.md',?,?,?)")
                    .unwrap()((hash.as_str(), revision(&text).as_str(), day * 86_400_000))
                .unwrap();
            }
            database.exec("COMMIT").unwrap()().unwrap();
        },
        cx,
    );
    let notebook = &opened.notebook;
    wait_until(cx, "Note's editor", |cx| {
        read(notebook, cx, |view, _| view.editor.is_some())
    });
    let folder = read(notebook, cx, |view, _| {
        view.session.borrow().storage().folder().cloned().unwrap()
    });
    let kept = || {
        futures::executor::block_on(folder.revisions("Note.md".into()).unwrap())
            .unwrap()
            .len()
    };
    assert_eq!(kept(), 0, "opening leaves the history for later");
    notebook
        .window
        .update(cx, |view, _, cx| view.import_reference_history(cx))
        .unwrap();
    wait_until(cx, "every saved version", |_| kept() == VERSIONS as usize);
    wait_until(cx, "the progress line to clear", |cx| {
        read(notebook, cx, |view, _| {
            view.folder.history_progress.is_none()
        })
    });
    assert_eq!(
        read(notebook, cx, |view, _| view
            .folder
            .history_progress_shown
            .clone()),
        [
            "Taking in the reference app's saved history: 0 of 600 versions…",
            "Taking in the reference app's saved history: 250 of 600 versions…",
            "Taking in the reference app's saved history: 500 of 600 versions…",
        ],
        "a progress line for each step of 250 until all is in"
    );
}

/// `.quire/notebook.json` as the reference `writeNotebookSettings` writes it.
const RT_SETTINGS: &str = "{\n  \"version\": 1,\n  \"daily\": {\n    \"folder\": \"Journal\",\n    \"title\": \"{DD}.{MM}.{YYYY}\"\n  }\n}\n";

fn save_layout(notebook: &Notebook, folder: &str, title: &str, cx: &mut TestAppContext) {
    let (folder, title) = (folder.to_owned(), title.to_owned());
    notebook
        .window
        .update(cx, |view, window, cx| {
            view.edit_layout(window, cx);
            let [folder_field, title_field] = view.nav.daily.editing.clone().unwrap();
            folder_field.update(cx, |editor, cx| editor.set_text(folder, window, cx));
            title_field.update(cx, |editor, cx| editor.set_text(title, window, cx));
            view.save_layout(cx);
        })
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
fn folder_notebooks_use_and_save_the_reference_daily_layout(cx: &mut TestAppContext) {
    let opened = open_folder(
        &[("Note.md", "- a\n"), (".quire/notebook.json", RT_SETTINGS)],
        "Note.md",
        cx,
    );
    let notebook = &opened.notebook;
    let layout = read(notebook, cx, |view, _| {
        assert!(view.nav.daily.read_only.is_none());
        view.nav.daily.layout.clone()
    });
    assert_eq!(
        layout,
        quire_core::daily::DailyLayout {
            folder: "Journal".into(),
            title: "{DD}.{MM}.{YYYY}".into(),
        }
    );

    save_layout(notebook, "Daily/{YYYY}", "{YYYY}-{MM}-{DD}", cx);
    wait_until(cx, "the saved layout", |cx| {
        read(notebook, cx, |view, _| view.nav.daily.editing.is_none())
    });
    let saved = RT_SETTINGS
        .replace("Journal", "Daily/{YYYY}")
        .replace("{DD}.{MM}.{YYYY}", "{YYYY}-{MM}-{DD}");
    assert_eq!(
        fs::read_to_string(opened.file(".quire/notebook.json")).unwrap(),
        saved
    );

    fs::write(opened.file(".quire/notebook.json"), RT_SETTINGS).unwrap();
    save_layout(notebook, "Elsewhere", "{YYYY}-{MM}-{DD}", cx);
    wait_until(cx, "the refusal", |cx| {
        read(notebook, cx, |view, _| view.nav.error.clone())
            .is_some_and(|error| error.contains("changed in another application"))
    });
    assert_eq!(
        fs::read_to_string(opened.file(".quire/notebook.json")).unwrap(),
        RT_SETTINGS,
        "a layout saved elsewhere is never overwritten"
    );
}

#[gpui::test]
fn newer_reference_settings_stay_read_only_and_unchanged(cx: &mut TestAppContext) {
    let newer = "{\"version\":2,\"daily\":{\"folder\":\"X\"}}";
    let opened = open_folder(
        &[("Note.md", "- a\n"), (".quire/notebook.json", newer)],
        "Note.md",
        cx,
    );
    read(&opened.notebook, cx, |view, _| {
        assert_eq!(
            view.nav.daily.layout,
            quire_core::daily::DailyLayout::default()
        );
        assert!(
            view.nav
                .daily
                .read_only
                .as_ref()
                .unwrap()
                .contains("newer Quire")
        );
    });
    save_layout(&opened.notebook, "Daily", "{YYYY}-{MM}-{DD}", cx);
    assert_eq!(
        fs::read_to_string(opened.file(".quire/notebook.json")).unwrap(),
        newer
    );
}

const PROJECT: [(&str, &str); 7] = [
    ("Projects/A.md", "- a [[B]] [b](B.md) ![i](img.png)\n"),
    ("Projects/B.md", "- b [[Projects/A]]\n"),
    ("Projects/img.png", "png"),
    ("Projects/Scans/receipt.pdf", "pdf"),
    ("Top.md", "- [[Projects/A]] [p](Projects/B.md) [[A]]\n"),
    (
        "Gallery.md",
        "- ![i](Projects/img.png) ![[Projects/Scans/receipt.pdf]]\n",
    ),
    ("Projects2/Z.md", "- z [[Projects/B]]\n"),
];

/// rt renames a moved folder (`VaultFiles.rename`), so its attachments move with its notes and
/// links to them from elsewhere follow.
#[gpui::test]
fn moving_a_folder_moves_it_whole_with_its_attachments_and_keeps_tabs(cx: &mut TestAppContext) {
    use super::move_tests::{preview, select_file, update};
    let opened = open_folder(&PROJECT, "Projects/A.md", cx);
    let notebook = &opened.notebook;
    let (old, new) = (
        page_id_for_path("Projects/A.md"),
        page_id_for_path("Work/A.md"),
    );
    wait_until(cx, "A's editor", |cx| {
        read(notebook, cx, |view, _| view.editor.is_some())
    });
    draw(notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "i y escape");
    select_file(notebook, "Projects", cx);
    cx.simulate_keystrokes(notebook.window.into(), "f2");
    rename_to(notebook, "Work", cx);
    assert_eq!(
        preview(notebook, cx),
        (
            "Projects → Work".into(),
            "2 pages and 2 other files move. 3 other pages need link updates. Saved history keeps the text of every note the move rewrites.".into(),
            vec!["Gallery.md".into(), "Projects2/Z.md".into(), "Top.md".into()],
            vec![
                update(
                    "Gallery.md",
                    "![[Projects/Scans/receipt.pdf]]",
                    "![[Work/Scans/receipt.pdf]]"
                ),
                update("Gallery.md", "Projects/img.png", "Work/img.png"),
                update("Projects/B.md", "[[Projects/A]]", "[[Work/A]]"),
                update("Projects2/Z.md", "[[Projects/B]]", "[[Work/B]]"),
                update("Top.md", "[[Projects/A]]", "[[Work/A]]"),
                update("Top.md", "Projects/B.md", "Work/B.md"),
            ]
        )
    );
    cx.simulate_keystrokes(notebook.window.into(), "enter");
    wait_until(cx, "the folder move", |cx| {
        read(notebook, cx, |view, _| view.nav.dialog.is_none())
    });
    for (path, text) in [
        ("Work/A.md", "y- a [[B]] [b](B.md) ![i](img.png)\n"),
        ("Work/B.md", "- b [[Work/A]]\n"),
        ("Work/img.png", "png"),
        ("Work/Scans/receipt.pdf", "pdf"),
        ("Top.md", "- [[Work/A]] [p](Work/B.md) [[A]]\n"),
        (
            "Gallery.md",
            "- ![i](Work/img.png) ![[Work/Scans/receipt.pdf]]\n",
        ),
        ("Projects2/Z.md", "- z [[Work/B]]\n"),
    ] {
        assert_eq!(
            fs::read_to_string(opened.file(path)).unwrap(),
            text,
            "{path}"
        );
    }
    assert!(!opened.file("Projects").exists(), "nothing stays behind");
    let state = notebook.path.parent().unwrap().to_owned();
    assert!(!state.join("retired").exists());
    assert_eq!(fs::read_dir(state.join("transactions")).unwrap().count(), 0);
    wait_until(cx, "the moved page to open", |cx| {
        active(notebook, cx) == new
    });
    read(notebook, cx, |view, _| {
        assert!(view.nav.workspace.tabs.contains(&Destination::page(&new)));
        assert!(!view.nav.workspace.tabs.contains(&Destination::page(&old)));
    });
    wait_until(cx, "the page list with the moved pages", |cx| {
        read(notebook, cx, |view, _| view.nav.renamed.is_empty())
    });
}

#[gpui::test]
fn renaming_a_folder_page_in_place_from_files_follows_links_and_escape_keeps_it(
    cx: &mut TestAppContext,
) {
    // rt tests/e2e/editor.spec.ts "renames a page in place from the Files menu and its links
    // follow", with F2 in Files opening the rename dialog.
    use super::move_tests::select_file;
    let opened = open_folder(
        &[
            ("Old name.md", "- Linked page\n"),
            (
                "Welcome.md",
                "A place for thoughts.\n\n- See [[Old name]] ^seed\n",
            ),
        ],
        "Welcome.md",
        cx,
    );
    let notebook = &opened.notebook;
    select_file(notebook, "Old name.md", cx);
    cx.simulate_keystrokes(notebook.window.into(), "f2");
    wait_until(cx, "the rename field", |cx| {
        read(notebook, cx, |view, cx| {
            view.nav
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.read(cx).name(cx) == Some("Old name".into()))
        })
    });
    rename_to(notebook, "New name", cx);
    wait_until(cx, "the rename", |cx| {
        read(notebook, cx, |view, _| view.nav.dialog.is_none())
    });
    assert_eq!(
        fs::read_to_string(opened.file("New name.md")).unwrap(),
        "- Linked page\n"
    );
    assert_eq!(
        fs::read_to_string(opened.file("Welcome.md")).unwrap(),
        "A place for thoughts.\n\n- See [[New name]] ^seed\n"
    );
    wait_until(cx, "Files to list the new name", |cx| {
        read(notebook, cx, |view, _| {
            view.file_rows().iter().any(|row| row.path == "New name.md")
        })
    });
    // Escape leaves the name alone.
    select_file(notebook, "New name.md", cx);
    cx.simulate_keystrokes(notebook.window.into(), "f2");
    wait_until(cx, "the rename field", |cx| {
        read(notebook, cx, |view, cx| {
            view.nav
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.read(cx).name(cx) == Some("New name".into()))
        })
    });
    cx.simulate_keystrokes(notebook.window.into(), "escape");
    assert!(read(notebook, cx, |view, _| view.nav.dialog.is_none()));
    assert!(opened.file("New name.md").exists());
    assert!(read(notebook, cx, |view, _| {
        view.file_rows().iter().any(|row| row.path == "New name.md")
    }));
}

#[gpui::test]
fn folder_page_history_restores_an_earlier_file_and_keeps_the_replaced_one(
    cx: &mut TestAppContext,
) {
    let opened = open_folder(&[("Note.md", "- disk\n")], "Note.md", cx);
    let notebook = &opened.notebook;
    wait_until(cx, "Note's editor", |cx| {
        read(notebook, cx, |view, _| view.editor.is_some())
    });
    draw(notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "i x escape");
    cx.simulate_keystrokes(notebook.window.into(), &super::tests::key("s"));
    wait_until(cx, "the save", |_| {
        fs::read_to_string(opened.file("Note.md")).unwrap() == "x- disk\n"
    });
    cx.dispatch_action(notebook.window.into(), crate::navigation::ShowPageHistory);
    wait_until(cx, "the saved version", |cx| {
        read(notebook, cx, |view, cx| {
            view.nav
                .page_history
                .as_ref()
                .is_some_and(|history| history.read(cx).can_restore())
        })
    });
    let history = read(notebook, cx, |view, _| view.nav.page_history.clone()).unwrap();
    assert_eq!(
        history.read_with(cx, |history, _| history.labels().len()),
        1
    );
    assert_eq!(
        history.read_with(cx, |history, _| history.preview_text().map(str::to_owned)),
        Some("- disk\n".into())
    );
    draw(notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "enter");
    wait_until(cx, "the restore", |cx| {
        read(notebook, cx, |view, _| view.nav.page_history.is_none())
    });
    assert_eq!(
        fs::read_to_string(opened.file("Note.md")).unwrap(),
        "- disk\n"
    );
    wait_until(cx, "the open page to show it", |cx| {
        text(notebook, cx) == "- disk\n"
    });
    cx.dispatch_action(notebook.window.into(), crate::navigation::ShowPageHistory);
    wait_until(cx, "the longer history", |cx| {
        read(notebook, cx, |view, cx| {
            view.nav
                .page_history
                .as_ref()
                .is_some_and(|history| history.read(cx).labels().len() == 2)
        })
    });
}

#[gpui::test]
fn renaming_a_folder_page_from_the_files_menu_writes_what_f2_writes(cx: &mut TestAppContext) {
    // rt tests/e2e/editor.spec.ts "renames a page in place from the Files menu and its links
    // follow", started from the right-click menu.
    use super::menu_tests::{choose, menu, right_click_file};
    let opened = open_folder(
        &[
            ("Old name.md", "- Linked page\n"),
            (
                "Welcome.md",
                "A place for thoughts.\n\n- See [[Old name]] ^seed\n",
            ),
        ],
        "Welcome.md",
        cx,
    );
    let notebook = &opened.notebook;
    right_click_file(notebook, "Old name.md", cx);
    assert_eq!(
        menu(notebook, cx),
        Some((
            "Page actions for Old name".into(),
            [
                "Open",
                "Open beside",
                "Copy link",
                "Add to favorites",
                "-",
                "New note here",
                "New folder here",
                "-",
                "Rename",
                "Move to…",
                "Reveal in Finder / Explorer",
                "-",
                "Delete page…",
            ]
            .map(str::to_owned)
            .to_vec()
        ))
    );
    choose(notebook, "Rename", cx);
    wait_until(cx, "the rename field", |cx| {
        read(notebook, cx, |view, cx| {
            view.nav
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.read(cx).name(cx) == Some("Old name".into()))
        })
    });
    rename_to(notebook, "New name", cx);
    wait_until(cx, "the rename", |cx| {
        read(notebook, cx, |view, _| view.nav.dialog.is_none())
    });
    assert_eq!(
        fs::read_to_string(opened.file("New name.md")).unwrap(),
        "- Linked page\n"
    );
    assert_eq!(
        fs::read_to_string(opened.file("Welcome.md")).unwrap(),
        "A place for thoughts.\n\n- See [[New name]] ^seed\n"
    );
    assert!(!opened.file("Old name.md").exists());
    wait_until(cx, "Files to list the new name", |cx| {
        read(notebook, cx, |view, _| {
            view.file_rows().iter().any(|row| row.path == "New name.md")
        })
    });
    let revealed = Rc::new(std::cell::RefCell::new(Vec::new()));
    let recorder = revealed.clone();
    cx.update(|cx| {
        cx.set_global(super::menu_views::RevealFiles(Rc::new(move |path| {
            recorder.borrow_mut().push(path.to_owned())
        })))
    });
    right_click_file(notebook, "New name.md", cx);
    choose(notebook, "Reveal in Finder / Explorer", cx);
    assert_eq!(*revealed.borrow(), [opened.file("New name.md")]);
}

#[gpui::test]
fn the_hourly_backup_of_a_folder_notebook_waits_for_a_change_such_as_an_external_edit(
    cx: &mut TestAppContext,
) {
    use crate::backups::{INTERVAL, UNCHANGED};
    use quire_store::backup::{self, Source};
    let opened = open_folder(&[("A.md", "- alpha\n")], "A.md", cx);
    let notebook = &opened.notebook;
    super::tests::deactivate(notebook.window, cx);
    let backups = read(notebook, cx, |view, _| view.backups.clone());
    let destination = tempfile::tempdir().unwrap();
    backups.update(cx, |backups, cx| {
        backups.set_destination(destination.path(), cx)
    });
    let source = Source::Folder {
        root: opened.folder.path().to_owned(),
        state: notebook.path.parent().unwrap().to_owned(),
    };
    let after = |wait: Duration, cx: &mut TestAppContext| {
        cx.executor().advance_clock(wait);
        wait_until(cx, "backup work to finish", |cx| {
            backups.read_with(cx, |backups, _| !backups.is_running())
        });
        let message = backups.read_with(cx, |backups, _| backups.message().unwrap_or_default());
        let count = backup::list(&source, destination.path()).unwrap().len();
        (count, message.to_string())
    };
    let hour = INTERVAL + Duration::from_secs(61);
    assert_eq!(after(Duration::from_secs(61), cx).0, 1);
    assert_eq!(after(hour, cx), (1, UNCHANGED.to_owned()));
    fs::write(opened.file("A.md"), "- changed elsewhere\n").unwrap();
    let (count, message) = after(hour, cx);
    assert_eq!(count, 2, "{message}");
    assert_eq!(after(hour, cx), (2, UNCHANGED.to_owned()));
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn notebook_windows_draw_the_hidden_inset_title_bar_at_the_top(cx: &mut TestAppContext) {
    let opened = open_folder(&[("A.md", "- alpha\n")], "A.md", cx);
    draw(&opened.notebook, cx);
    let bounds = gpui::VisualTestContext::from_window(opened.notebook.window.into(), cx)
        .debug_bounds("quire-title-bar")
        .expect("the title bar is drawn");
    assert_eq!(bounds.origin.y, gpui::px(0.));
    assert_eq!(bounds.size.height, crate::title_bar::HEIGHT);
}

#[gpui::test]
fn files_shows_a_folder_notebooks_empty_folders_and_attachments(cx: &mut TestAppContext) {
    let opened = open_prepared(
        &[("Keep.md", "- keep\n"), ("attachments/pic.png", "png")],
        "Keep.md",
        |root, _| fs::create_dir_all(root.join("Empty/Inner")).unwrap(),
        cx,
    );
    let notebook = &opened.notebook;
    let rows = |cx: &mut TestAppContext| {
        read(notebook, cx, |view, _| {
            view.file_rows()
                .iter()
                .map(|row| row.path.clone())
                .collect::<Vec<_>>()
        })
    };
    wait_until(cx, "the folder's other items", |cx| {
        rows(cx).contains(&"Empty".to_owned())
    });
    assert_eq!(rows(cx), ["attachments", "Empty", "Keep.md"]);
    notebook
        .window
        .update(cx, |view, _, cx| {
            view.nav.workspace.toggle_expanded("attachments");
            view.nav.workspace.toggle_expanded("Empty");
            cx.notify();
        })
        .unwrap();
    assert_eq!(
        rows(cx),
        [
            "attachments",
            "attachments/pic.png",
            "Empty",
            "Empty/Inner",
            "Keep.md"
        ]
    );
    draw(notebook, cx);

    fs::write(opened.file("Empty/notes.pdf"), "pdf").unwrap();
    notebook
        .window
        .update(cx, |view, _, cx| view.refresh_catalogue(cx))
        .unwrap();
    wait_until(cx, "the new attachment", |cx| {
        rows(cx).contains(&"Empty/notes.pdf".to_owned())
    });
}

#[gpui::test]
fn renaming_a_folder_without_notes_moves_it_with_its_files(cx: &mut TestAppContext) {
    let opened = open_folder(
        &[
            ("Keep.md", "- keep\n"),
            ("Scans/2024/receipt.pdf", "pdf"),
            ("Taken/photo.png", "png"),
        ],
        "Keep.md",
        cx,
    );
    let notebook = &opened.notebook;
    wait_until(cx, "the scans folder", |cx| {
        read(notebook, cx, |view, _| {
            view.file_rows().iter().any(|row| row.path == "Scans")
        })
    });
    super::move_tests::select_file(notebook, "Scans", cx);
    cx.simulate_keystrokes(notebook.window.into(), "f2");
    rename_to(notebook, "Taken", cx);
    wait_until(cx, "the refusal", |cx| {
        dialog_error(notebook, cx).is_some_and(|error| error.contains("already exists"))
    });
    assert!(
        !read(notebook, cx, |view, cx| view
            .nav
            .dialog
            .as_ref()
            .unwrap()
            .read(cx)
            .is_busy()),
        "a refused move leaves the dialog ready for another name"
    );
    assert!(opened.file("Scans/2024/receipt.pdf").exists());
    rename_to(notebook, "Archive", cx);
    wait_until(cx, "the folder move", |cx| {
        read(notebook, cx, |view, _| view.nav.dialog.is_none())
    });
    assert!(!opened.file("Scans").exists());
    assert_eq!(
        fs::read_to_string(opened.file("Archive/2024/receipt.pdf")).unwrap(),
        "pdf"
    );
    wait_until(cx, "Files to show the moved folder", |cx| {
        read(notebook, cx, |view, _| {
            let rows = view.file_rows();
            rows.iter().any(|row| row.path == "Archive")
                && !rows.iter().any(|row| row.path == "Scans")
        })
    });

    super::move_tests::select_file(notebook, "Archive", cx);
    cx.simulate_keystrokes(notebook.window.into(), "delete");
    let (heading, _, _) = summary(notebook, cx);
    assert!(heading.contains("Archive"), "{heading}");
    cx.simulate_keystrokes(notebook.window.into(), "enter");
    wait_until(cx, "the folder to go to the Trash", |_| {
        !opened.file("Archive").exists()
    });
    assert_eq!(
        fs::read_to_string(opened.trashed(0).join("2024/receipt.pdf")).unwrap(),
        "pdf"
    );
}

/// Moves focus from the Files tree back `stops` controls and presses Enter there.
fn press_files_heading_button(notebook: &Notebook, stops: usize, cx: &mut TestAppContext) {
    cx.dispatch_action(notebook.window.into(), crate::navigation::FocusFiles);
    for _ in 0..stops {
        super::template_tests::press(notebook, "shift-tab", cx);
    }
    super::template_tests::press(notebook, "enter", cx);
    cx.run_until_parked();
}

fn type_folder(notebook: &Notebook, name: &str, cx: &mut TestAppContext) {
    notebook
        .window
        .update(cx, |view, window, cx| {
            let dialog = view.nav.dialog.clone().unwrap();
            dialog.update(cx, |dialog, cx| dialog.select_name(window, cx));
        })
        .unwrap();
    cx.simulate_input(notebook.window.into(), name);
    cx.simulate_keystrokes(notebook.window.into(), "enter");
}

#[gpui::test]
fn the_files_heading_new_folder_creates_the_folder_on_disk(cx: &mut TestAppContext) {
    let opened = open_folder(
        &[("Welcome.md", "- hi\n"), ("Scans/receipt.pdf", "pdf")],
        "Welcome.md",
        cx,
    );
    let notebook = &opened.notebook;
    wait_until(cx, "Files to list the folder of attachments", |cx| {
        read(notebook, cx, |view, _| {
            view.nav.browsers.on_disk.folders == ["Scans"]
        })
    });

    press_files_heading_button(notebook, 2, cx);
    let typed = read(notebook, cx, |view, cx| {
        view.nav
            .dialog
            .as_ref()
            .and_then(|dialog| dialog.read(cx).name(cx))
    });
    assert_eq!(typed.as_deref(), Some(""), "New folder starts at the root");
    type_folder(notebook, "scans", cx);
    assert_eq!(
        dialog_error(notebook, cx).as_deref(),
        Some("scans already exists. Choose another name for the new folder."),
        "an empty folder on disk is taken"
    );

    fs::create_dir(opened.file("Late")).unwrap();
    type_folder(notebook, "Late", cx);
    wait_until(cx, "the refusal from disk", |cx| {
        dialog_error(notebook, cx).is_some_and(|error| error.contains("Late already exists"))
    });

    type_folder(notebook, "Ideas/Later", cx);
    wait_until(cx, "the new folder", |cx| {
        read(notebook, cx, |view, _| view.nav.dialog.is_none())
    });
    assert!(opened.file("Ideas/Later").is_dir());
    wait_until(cx, "Files to show the new folder", |cx| {
        read(notebook, cx, |view, _| {
            view.nav
                .browsers
                .on_disk
                .folders
                .contains(&"Ideas/Later".to_owned())
                && view.file_rows().iter().any(|row| row.path == "Ideas")
        })
    });
}

#[gpui::test]
fn the_files_heading_new_page_asks_for_a_page_at_the_root(cx: &mut TestAppContext) {
    let opened = open_folder(&[("Projects/A.md", "- a\n")], "Projects/A.md", cx);
    let notebook = &opened.notebook;
    super::move_tests::select_file(notebook, "Projects", cx);
    press_files_heading_button(notebook, 3, cx);
    assert!(read(notebook, cx, |view, _| view.nav.palette.is_some()));
    cx.simulate_input(notebook.window.into(), "Fresh");
    wait_until(cx, "the create row", |cx| {
        read(notebook, cx, |view, cx| {
            view.nav.palette.as_ref().is_some_and(|picker| {
                let picker = picker.read(cx);
                picker.query(cx) == "Fresh" && picker.delegate.settled()
            })
        })
    });
    draw(notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "enter");
    wait_until(cx, "the new page at the root", |_| {
        opened.file("Fresh.md").exists()
    });
}
