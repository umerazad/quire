//! Whatever people, other applications and crashes do to a folder notebook, in any order, no text
//! is lost: a save replaces only the version it was made from, on a note that may be written, and
//! keeps that version in history; a refused save changes nothing; unsaved work waits until someone
//! who saw it replaces it; and refresh reports every change made outside Quire.

use super::tests::{Fixture, edit, fixture};
use super::*;
use crate::index::test_notebook::Random;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

const PATHS: [&str; 4] = ["A.md", "B.md", "Folder/C.md", "Folder/D.md"];

/// What a notebook holds: each note's text and each unsaved draft.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Held {
    notes: BTreeMap<String, String>,
    drafts: BTreeMap<String, Draft>,
}

/// One editor's view of a note: the version it started from, and its text.
#[derive(Clone)]
struct Editing {
    base: Vec<String>,
    text: String,
    stamp: DraftStamp,
}

struct World {
    fixture: Fixture,
    random: Random,
    editors: BTreeMap<String, Editing>,
    /// Every version of each note anyone made, for writes that bring an old one back.
    versions: BTreeMap<String, Vec<String>>,
    /// Notes changed outside Quire since the last refresh, with their text when it last looked.
    seen: BTreeMap<String, String>,
    session: usize,
    count: usize,
    log: Vec<String>,
}

impl World {
    fn new(seed: u32) -> Self {
        let files: Vec<_> = PATHS[..3].iter().map(|path| (*path, "- start")).collect();
        let fixture = fixture(&files);
        let notes: BTreeMap<_, _> = files
            .iter()
            .map(|(path, text)| (path.to_string(), text.to_string()))
            .collect();
        let world = Self {
            fixture,
            random: Random::new(seed),
            editors: BTreeMap::new(),
            versions: BTreeMap::new(),
            seen: notes,
            session: 0,
            count: 0,
            log: Vec::new(),
        };
        let paths = PATHS.map(str::to_owned);
        world.fixture.notebook.refresh(&paths).unwrap();
        world
    }

    fn held(&self) -> Held {
        let notebook = &self.fixture.notebook;
        let text = |path: &str| fs::read_to_string(self.fixture.folder.join(path)).ok();
        Held {
            notes: PATHS
                .iter()
                .filter_map(|path| Some((path.to_string(), text(path)?)))
                .collect(),
            drafts: PATHS
                .iter()
                .filter_map(|path| {
                    let draft = notebook.draft(&page_id_for_path(path)).unwrap()?;
                    Some((path.to_string(), draft))
                })
                .collect(),
        }
    }

    fn path(&mut self) -> String {
        PATHS[self.random.below(PATHS.len())].to_owned()
    }

    /// New text, or now and then a version the note had before.
    fn text(&mut self, path: &str) -> String {
        if let Some(old) = self.versions.get(path)
            && self.random.chance(20)
        {
            return self.random.pick(old).to_owned();
        }
        self.count += 1;
        let text = format!("- text {}", self.count);
        let versions = self.versions.entry(path.to_owned()).or_default();
        versions.push(text.clone());
        text
    }

    fn read_only(&self, path: &str) -> bool {
        fs::metadata(self.fixture.folder.join(path)).is_ok_and(|data| data.permissions().readonly())
    }

    fn write_outside(folder: &Path, path: &str, text: &str) {
        let file = folder.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        // Another application replaces the file, whatever its permissions.
        let staged = folder.join("outside.txt");
        fs::write(&staged, text).unwrap();
        #[cfg(windows)]
        if let Ok(data) = fs::metadata(&file) {
            let mut permissions = data.permissions();
            #[expect(
                clippy::permissions_set_readonly_false,
                reason = "Windows has only the one read-only flag"
            )]
            permissions.set_readonly(false);
            fs::set_permissions(&file, permissions).unwrap();
        }
        fs::rename(&staged, &file).unwrap();
    }

    /// Opens `path` in the current session: it takes a draft left there, or else the disk version.
    fn open(&mut self, path: &str) -> Editing {
        if let Some(editing) = self.editors.get(path) {
            return editing.clone();
        }
        let notebook = &self.fixture.notebook;
        let page = page_id_for_path(path);
        let draft = notebook.draft(&page).unwrap();
        let stamp = DraftStamp {
            session: format!("session-{}", self.session),
            version: 1,
        };
        let editing = match draft {
            Some(draft) => {
                let taken = Draft {
                    stamp: stamp.clone(),
                    ..draft.clone()
                };
                notebook.put_draft(&taken, Some(&draft.stamp)).unwrap();
                Editing {
                    base: draft.base,
                    text: draft.text,
                    stamp,
                }
            }
            None => {
                let checkout = notebook.checkout(&page, None).unwrap();
                Editing {
                    base: checkout.heads,
                    text: checkout
                        .selected
                        .and_then(|record| record.root().field("text").as_str().map(str::to_owned))
                        .unwrap_or_default(),
                    stamp,
                }
            }
        };
        self.editors.insert(path.to_owned(), editing.clone());
        editing
    }

    fn type_in(&mut self, path: &str) {
        let before = self.open(path);
        let mut editing = before.clone();
        editing.text = self.text(path);
        editing.stamp.version += 1;
        let draft = Draft {
            page: page_id_for_path(path),
            path: path.into(),
            text: editing.text.clone(),
            base: editing.base.clone(),
            stamp: editing.stamp.clone(),
            created: 1,
        };
        self.log.push(format!("type in {path}: {}", editing.text));
        self.fixture.notebook.put_draft(&draft, None).unwrap();
        self.editors.insert(path.to_owned(), editing);
    }

    /// Saves what the editor of `path` holds, while another application may write the note.
    fn save(&mut self, path: &str) {
        let editing = self.open(path);
        let meanwhile = self.random.chance(20).then(|| self.text(path));
        let before = self.held();
        let locked = self.read_only(path);
        let edit = Edit {
            recovery: Some(editing.stamp.clone()),
            ..edit(path, &editing.text, &editing.base)
        };
        let folder = self.fixture.folder.clone();
        let wrote = std::cell::Cell::new(false);
        let result = self.fixture.notebook.save_with(&edit, &|| {
            if let Some(text) = &meanwhile {
                Self::write_outside(&folder, path, text);
                wrote.set(true);
            }
            Ok(())
        });
        let mut disk = before.clone();
        if wrote.get() {
            disk.notes.insert(path.into(), meanwhile.unwrap());
        }
        self.log.push(format!(
            "save {path}: {} over {:?}: {:?}",
            editing.text,
            disk.notes.get(path),
            result.as_ref().map(|_| ()).map_err(ToString::to_string)
        ));
        match result {
            Ok(ack) => {
                self.check_replaced(&disk, path, &editing.base, &editing.text, locked);
                let editor = self.editors.get_mut(path).unwrap();
                editor.base = ack.heads;
                self.saw(path);
            }
            Err(_) => {
                let after = self.held();
                assert_eq!(
                    after.notes,
                    disk.notes,
                    "a refused save wrote: {}",
                    self.told()
                );
                let kept = after.drafts.get(path).map(|draft| &draft.text);
                assert!(
                    kept == Some(&editing.text) || !before.drafts.contains_key(path) && locked,
                    "a refused save left {kept:?} in recovery: {}",
                    self.told()
                );
            }
        }
    }

    /// Changes several notes at once, as a rename that follows links does, without opening them.
    fn save_many(&mut self) {
        let mut paths: Vec<String> = (0..1 + self.random.below(3)).map(|_| self.path()).collect();
        paths.sort();
        paths.dedup();
        let edits: Vec<Edit> = paths
            .iter()
            .map(|path| {
                let base = self
                    .fixture
                    .notebook
                    .heads(&page_id_for_path(path))
                    .unwrap();
                Edit {
                    recovery: None,
                    ..edit(path, &self.text(path), &base)
                }
            })
            .collect();
        // The change was planned from these versions; others may write before it is applied.
        if self.random.chance(30) {
            self.change_outside();
        }
        let before = self.held();
        let locked: Vec<bool> = paths.iter().map(|path| self.read_only(path)).collect();
        let result = self.fixture.notebook.save_many_if_heads(&edits);
        self.log.push(format!(
            "change {paths:?} together: {:?}",
            result
                .as_ref()
                .map(|saves| matches!(saves, CheckedSaves::Saved(_)))
                .map_err(ToString::to_string)
        ));
        if matches!(result, Ok(CheckedSaves::Saved(_))) {
            for (edit, locked) in edits.iter().zip(locked) {
                self.check_replaced(&before, &edit.path, &edit.base, &edit.text, locked);
                self.saw(&edit.path);
            }
        } else {
            assert_eq!(
                self.held(),
                before,
                "a refused change wrote: {}",
                self.told()
            );
        }
    }

    /// Checks a save that succeeded over `before`.
    fn check_replaced(&self, before: &Held, path: &str, base: &[String], text: &str, locked: bool) {
        let after = self.held();
        assert_eq!(after.notes.get(path).map(String::as_str), Some(text));
        if let Some(old) = before.notes.get(path)
            && old != text
        {
            assert!(!locked, "a read-only note was replaced: {}", self.told());
            assert_eq!(
                base,
                [revision(old)],
                "unseen text was replaced: {}",
                self.told()
            );
            let history = self.fixture.notebook.revisions(path).unwrap();
            assert!(
                history.iter().any(|entry| entry.revision == revision(old)),
                "the replaced version is not in history: {}",
                self.told()
            );
        }
        let ours = self.editors.get(path);
        for (path, draft) in &before.drafts {
            let settled = after.notes.get(path) == Some(&draft.text)
                || ours.is_some_and(|editing| editing.stamp.session == draft.stamp.session);
            assert!(
                settled || after.drafts.get(path) == Some(draft),
                "unsaved work in {path} was lost: {}",
                self.told()
            );
        }
    }

    fn change_outside(&mut self) {
        let path = self.path();
        let folder = &self.fixture.folder.clone();
        if self.random.chance(20) {
            fs::remove_file(folder.join(&path)).ok();
            self.log.push(format!("{path} is removed outside"));
        } else {
            let text = self.text(&path);
            self.log.push(format!("{path} is written outside: {text}"));
            Self::write_outside(folder, &path, &text);
        }
    }

    /// Quire's own save needs no report.
    fn saw(&mut self, path: &str) {
        let text = fs::read_to_string(self.fixture.folder.join(path)).unwrap();
        self.seen.insert(path.to_owned(), text);
    }

    fn refresh(&mut self) {
        let now = self.held().notes;
        let expected: BTreeSet<String> = PATHS
            .iter()
            .filter(|path| now.get(**path) != self.seen.get(**path))
            .map(|path| page_id_for_path(path))
            .collect();
        let paths = PATHS.map(str::to_owned);
        let changes = self.fixture.notebook.refresh(&paths).unwrap();
        let reported: BTreeSet<String> = changes.iter().map(|it| it.page().to_owned()).collect();
        self.log.push("refresh".into());
        assert!(
            expected.is_subset(&reported),
            "refresh reported {reported:?} of {expected:?}: {}",
            self.told()
        );
        self.seen = now;
    }

    fn crash(&mut self) {
        let before = self.held();
        self.session += 1;
        self.editors.clear();
        self.fixture.notebook =
            FolderNotebook::open(&self.fixture.folder, &self.fixture.state).unwrap();
        self.log.push("crash and reopen".into());
        assert_eq!(self.held(), before, "reopening lost text: {}", self.told());
        self.seen = before.notes;
        let paths = PATHS.map(str::to_owned);
        self.fixture.notebook.refresh(&paths).unwrap();
    }

    fn step(&mut self) {
        let path = self.path();
        match self.random.below(12) {
            0..=2 => self.type_in(&path),
            3 | 4 => self.save(&path),
            5 | 6 => self.save_many(),
            7 => self.change_outside(),
            8 => self.refresh(),
            9 => {
                let page = page_id_for_path(&path);
                self.log.push(format!("read {path}"));
                self.fixture.notebook.heads(&page).unwrap();
                self.fixture.notebook.checkout(&page, None).unwrap();
            }
            10 => self.crash(),
            _ => {
                let file = self.fixture.folder.join(&path);
                if let Ok(data) = fs::metadata(&file) {
                    let mut permissions = data.permissions();
                    permissions.set_readonly(true);
                    fs::set_permissions(&file, permissions).unwrap();
                    self.log.push(format!("{path} is made read-only"));
                }
            }
        }
    }

    fn told(&self) -> String {
        format!("\n{}", self.log.join("\n"))
    }
}

#[test]
fn no_text_is_lost_whatever_happens_to_a_folder() {
    let first: u32 = std::env::var("SEED").map_or(1, |seed| seed.parse().unwrap());
    let runs: u32 = std::env::var("ITERATIONS").map_or(40, |runs| runs.parse().unwrap());
    for seed in first..first + runs {
        let mut world = World::new(seed.wrapping_mul(2_654_435_761));
        world.log.push(format!("SEED={seed}"));
        for _ in 0..40 {
            world.step();
        }
    }
}
