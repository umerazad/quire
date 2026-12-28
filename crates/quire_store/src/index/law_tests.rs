//! Laws the index keeps whatever the notebook holds. They name no past bug, so they also catch
//! the next one of its kind: rows that go stale, double, or vanish between a save and its
//! analysis, queries that slow down as the notebook grows, and a changed table without a new
//! format.

use super::test_notebook::{Random, TODAY, TestNotebook, analysis, config, hash, title_of};
use super::*;
use crate::sync::format::page_id_for_path;
use libsqlite3_sys::{SQLITE_DBSTATUS_CACHE_MISS, SQLITE_DBSTATUS_CACHE_WRITE};
use quire_core::workspace::TaskView;
use sha2::{Digest as _, Sha256};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    ffi::{c_char, c_int, c_void},
    sync::Once,
};

/// The version of a page that one save or one unsaved edit makes: analysis generated from `seed`.
fn version(path: &str, seed: u32, paths: &[String]) -> PageIndex {
    analysis(&mut Random::new(seed ^ hash(path)), path, paths, 12)
}

fn id(path: &str) -> JsString {
    JsString::from(page_id_for_path(path).as_str())
}

/// A folder notebook whose files name their version, and an index over it.
struct Notebook {
    root: tempfile::TempDir,
    index: QueryIndex,
}

impl Notebook {
    fn new(saved: &BTreeMap<String, u32>) -> Result<Self> {
        let root = tempfile::tempdir()?;
        for (path, seed) in saved {
            write(root.path(), path, *seed)?;
        }
        let index = QueryIndex::open_folder(
            &root.path().join("notebook"),
            &root.path().join("state"),
            config(),
        )?;
        Ok(Self { root, index })
    }

    fn save(&self, path: &str, seed: u32) -> Result<()> {
        write(self.root.path(), path, seed)?;
        self.index.invalidate();
        self.index.refresh()?;
        Ok(())
    }

    /// Analyzes at most `limit` waiting pages, and returns their paths.
    fn analyze(&self, limit: usize, paths: &[String]) -> Result<Vec<String>> {
        let pending = self.index.pending(limit)?;
        for page in &pending {
            let path = page.path.to_lossy_string();
            let text = page.text.to_lossy_string();
            let seed = text.trim().rsplit(' ').next().unwrap().parse()?;
            self.index
                .put(&page.revision, &version(&path, seed, paths))?;
        }
        Ok(pending
            .iter()
            .map(|page| page.path.to_lossy_string())
            .collect())
    }

    fn open(&self, path: &str, seed: u32, paths: &[String]) -> Result<()> {
        self.index.set_overlay(
            &id(path),
            &Overlay {
                path: path.into(),
                title: title_of(path),
                index: version(path, seed, paths),
            },
        )
    }
}

fn write(root: &std::path::Path, path: &str, seed: u32) -> Result<()> {
    let file = root.join("notebook").join(path);
    std::fs::create_dir_all(file.parent().expect("pages sit in the notebook"))?;
    Ok(std::fs::write(file, format!("- version {seed}\n"))?)
}

/// The lines around the first one that differs, in both answers.
fn difference(answer: &str, fresh: &str) -> String {
    let same = answer
        .lines()
        .zip(fresh.lines())
        .take_while(|(answer, fresh)| answer == fresh)
        .count();
    let around = |text: &str| {
        text.lines()
            .skip(same.saturating_sub(6))
            .take(12)
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!("answered:\n{}\nfresh:\n{}", around(answer), around(fresh))
}

/// What each query answers, by name. Revisions are left out: an unsaved page has its own.
fn answers(index: &QueryIndex, paths: &[String]) -> Result<Vec<(String, String)>> {
    let revision = regex::Regex::new(r#"revision: "(?:[^"\\]|\\.)*"|page: JsString\([^)]*\)"#)?;
    let mut all = Vec::new();
    let mut add = |name: String, answer: String| {
        all.push((name, revision.replace_all(&answer, "revision").into_owned()))
    };
    add("pages".into(), format!("{:#?}", index.pages()?));
    add("tag_names".into(), format!("{:#?}", index.tag_names()?));
    for view in [TaskView::Due, TaskView::Next, TaskView::Done] {
        let query = TaskQuery {
            view,
            today: TODAY.into(),
            limit: 1000,
            ..Default::default()
        };
        add(
            format!("task_board {view:?}"),
            format!("{:#?}", index.task_board(&query)?),
        );
    }
    for tag in ["topic-1", "topic-7", "project"] {
        add(
            format!("tagged_blocks {tag}"),
            format!("{:#?}", index.tagged_blocks(tag)?),
        );
    }
    for word in ["budget", "storage", "ملاحظات"] {
        // Ranks weigh every row, and an open page's rows are weighed apart, so compare the hits.
        let hits: BTreeSet<String> = index
            .text_hits(word, 1000, 100_000)?
            .into_iter()
            .map(|hit| format!("{} {:?} {}", hit.source.path, hit.from, hit.snippet))
            .collect();
        add(format!("text_hits {word}"), format!("{hits:#?}"));
        let found: BTreeSet<String> = index
            .search(word)?
            .into_iter()
            .map(|hit| hit.source.path.to_string())
            .collect();
        add(format!("search {word}"), format!("{found:#?}"));
    }
    for path in paths {
        let page = id(path);
        add(
            format!("linked_references {path}"),
            format!("{:#?}", index.linked_references(&page, false)?),
        );
        add(
            format!("linked_tasks {path}"),
            format!("{:#?}", index.linked_tasks(&page_id_for_path(path))?),
        );
    }
    Ok(all)
}

/// Whatever order saves, unsaved edits, closes, and analysis come in, every query answers as an
/// index built fresh from what the person sees: an open page's unsaved text, and any other
/// page's last analyzed save.
#[test]
fn any_history_answers_as_a_fresh_index_does() -> Result<()> {
    let paths: Vec<String> = [
        "Projects/Launch.md",
        "Garden.md",
        "One/Same.md",
        "Two/Same.md",
        "daily/2024-02-10.md",
        "daily/2024-02-11.md",
        "Topic 0.md",
        "Topic 1.md",
    ]
    .map(String::from)
    .into();
    for seed in 1..=6 {
        let mut random = Random::new(seed);
        let mut next = 100 * seed;
        let saved: BTreeMap<String, u32> = paths.iter().map(|path| (path.clone(), seed)).collect();
        let notebook = Notebook::new(&saved)?;
        notebook.analyze(256, &paths)?;
        // What each query should read for a page: its analyzed save, its latest save, and its
        // unsaved text, kept after closing until the latest save is analyzed.
        let (mut analyzed, mut latest) = (saved.clone(), saved);
        let mut unsaved: BTreeMap<String, u32> = BTreeMap::new();
        let mut closing: BTreeSet<String> = BTreeSet::new();
        let mut history = Vec::new();
        for _ in 0..24 {
            let path = random.pick(&paths).to_owned();
            next += 1;
            match random.below(5) {
                0 => {
                    notebook.save(&path, next)?;
                    latest.insert(path.clone(), next);
                    history.push(format!("save {path}"));
                }
                1 | 2 => {
                    notebook.open(&path, next, &paths)?;
                    unsaved.insert(path.clone(), next);
                    closing.remove(&path);
                    history.push(format!("edit {path}"));
                }
                3 if unsaved.contains_key(&path) => {
                    let text = unsaved[&path];
                    notebook.save(&path, text)?;
                    latest.insert(path.clone(), text);
                    notebook.index.release_overlay(&id(&path))?;
                    closing.insert(path.clone());
                    history.push(format!("save and close {path}"));
                }
                _ => {
                    for path in notebook.analyze(1 + random.below(3), &paths)? {
                        analyzed.insert(path.clone(), latest[&path]);
                        history.push(format!("analyze {path}"));
                    }
                }
            }
            closing.retain(|path| {
                let waits = analyzed[path] != latest[path];
                if !waits {
                    unsaved.remove(path);
                }
                waits
            });
            let mut seen = analyzed.clone();
            seen.extend(unsaved.clone());
            let fresh = Notebook::new(&seen)?;
            fresh.analyze(256, &paths)?;
            let wanted = answers(&fresh.index, &paths)?;
            for ((name, answer), (_, wanted)) in
                answers(&notebook.index, &paths)?.into_iter().zip(wanted)
            {
                assert!(
                    answer == wanted,
                    "seed {seed}: {name} differs from a fresh index after {history:#?}\n{}",
                    difference(&answer, &wanted)
                );
            }
        }
    }
    Ok(())
}

thread_local! {
    /// Transactions committed.
    static COMMITS: Cell<u64> = const { Cell::new(0) };
    /// The connection SQLite opened last on this thread.
    static LAST_OPENED: Cell<*mut libsqlite3_sys::sqlite3> = const { Cell::new(std::ptr::null_mut()) };
    static STEPS: Cell<u64> = const { Cell::new(0) };
    static PREPARING: Cell<u64> = const { Cell::new(0) };
}

/// Counts, on every connection opened from here on, the steps SQLite's virtual machine takes on
/// this thread, in tens, and how often SQLite asks to authorize a table or column, which it does only
/// while preparing a statement. Both measure work, not time, so a busy machine changes nothing.
fn count_steps() {
    unsafe extern "C" fn count(_: *mut c_void) -> c_int {
        STEPS.with(|steps| steps.set(steps.get() + 1));
        0
    }
    unsafe extern "C" fn authorize(
        _: *mut c_void,
        _: c_int,
        _: *const c_char,
        _: *const c_char,
        _: *const c_char,
        _: *const c_char,
    ) -> c_int {
        PREPARING.with(|asked| asked.set(asked.get() + 1));
        libsqlite3_sys::SQLITE_OK
    }
    unsafe extern "C" fn commit(_: *mut c_void) -> c_int {
        COMMITS.with(|commits| commits.set(commits.get() + 1));
        0
    }
    unsafe extern "C" fn watch(
        connection: *mut libsqlite3_sys::sqlite3,
        _: *mut *mut c_char,
        _: *const libsqlite3_sys::sqlite3_api_routines,
    ) -> c_int {
        // SAFETY: SQLite passes the connection being opened, and neither callback takes a context.
        unsafe {
            // SQLite plans a statement again whenever its bound values change. Without that, only
            // the statements Quire prepares are counted.
            libsqlite3_sys::sqlite3_db_config(
                connection,
                libsqlite3_sys::SQLITE_DBCONFIG_ENABLE_QPSG,
                1 as c_int,
                std::ptr::null_mut::<c_int>(),
            );
            libsqlite3_sys::sqlite3_set_authorizer(
                connection,
                Some(authorize),
                std::ptr::null_mut(),
            );
            libsqlite3_sys::sqlite3_progress_handler(
                connection,
                10,
                Some(count),
                std::ptr::null_mut(),
            );
            libsqlite3_sys::sqlite3_commit_hook(connection, Some(commit), std::ptr::null_mut());
        };
        LAST_OPENED.set(connection);
        libsqlite3_sys::SQLITE_OK
    }
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: `watch` has the signature SQLite documents for extension entry points.
        let code = unsafe { libsqlite3_sys::sqlite3_auto_extension(Some(watch)) };
        assert_eq!(code, libsqlite3_sys::SQLITE_OK);
    });
}

#[derive(Clone, Copy, Debug)]
enum Growth {
    /// Costs what it returns: the same in a larger notebook.
    Flat,
    /// Reads each page or task about once.
    Linear,
}

/// Every query a keystroke, a caret move, or a save runs costs the same in a notebook four times
/// the size, and every whole-notebook list grows no faster than the notebook. None prepares more
/// statements in a larger notebook, as one run per name or page would.
#[test]
fn queries_do_not_slow_down_as_the_notebook_grows() -> Result<()> {
    use Growth::{Flat, Linear};
    count_steps();
    // Each runs the query and says how many items came back.
    type Query = fn(&TestNotebook) -> Result<usize>;
    let queries: [(&str, Growth, Query); 14] = [
        ("refresh", Flat, |n| n.index.refresh().map(|_| 1)),
        ("find_page", Flat, |n| {
            n.index.find_page("Topic 5").map(|_| 1)
        }),
        ("resolve_block", Flat, |n| {
            n.index.resolve_block("b1-1").map(|_| 1)
        }),
        ("block_preview", Flat, |n| {
            n.index.block_preview("b1-1").map(|_| 1)
        }),
        ("an edit of an open page", Flat, |n| {
            n.open("Topic 5.md", 9).map(|_| 1)
        }),
        ("backlinks", Flat, |n| {
            Ok(n.index.backlinks(&id("Topic 5.md"))?.len())
        }),
        ("linked_references", Flat, |n| {
            Ok(n.index.linked_references(&id("Topic 5.md"), false)?.len())
        }),
        ("linked_tasks", Flat, |n| {
            Ok(n.index.linked_tasks(&n.page("Topic 5.md"))?.len())
        }),
        ("tag_names while typing", Flat, |n| {
            n.open("Topic 5.md", 10)?;
            Ok(n.index.tag_names()?.len())
        }),
        ("pages", Linear, |n| n.index.pages().map(|_| 1)),
        ("search", Linear, |n| n.index.search("budget").map(|_| 1)),
        ("task_board", Linear, |n| {
            let board = n.index.task_board(&TaskQuery {
                view: TaskView::Waiting,
                today: TODAY.into(),
                limit: 20,
                ..Default::default()
            })?;
            Ok(board.rows.len() + board.projects.len())
        }),
        ("a list of tasks in a page", Linear, |n| {
            let list = n.index.task_list(&TaskListQuery {
                query: quire_core::task_query::TaskQuery::parse("next, page: [[Topic 5]]")
                    .expect("a task query"),
                here: n.page("Topic 5.md"),
                today: TODAY.into(),
            })?;
            Ok(list.shown())
        }),
        ("storing one save", Linear, |n| {
            n.save("Topic 6.md", "- again\n")?;
            n.analyze(77).map(|_| 1)
        }),
    ];
    let cost = |pages| -> Result<Vec<(u64, u64, u64)>> {
        let notebook = TestNotebook::new(pages, 5)?;
        notebook.index.tag_names()?;
        notebook.open("Topic 5.md", 8)?;
        queries
            .iter()
            .map(|(_, _, query)| {
                query(&notebook)?;
                STEPS.set(0);
                PREPARING.set(0);
                let items = query(&notebook)?.max(1) as u64;
                Ok((STEPS.get(), PREPARING.get(), items))
            })
            .collect()
    };
    let (small, large) = (cost(150)?, cost(600)?);
    let total = small
        .iter()
        .fold((0, 0), |sum, cost| (sum.0 + cost.0, sum.1 + cost.1));
    assert!(total.0 > 0 && total.1 > 0, "SQLite's work is counted");
    let mut slow = Vec::new();
    for ((name, growth, _), (small, large)) in queries.iter().zip(small.iter().zip(&large)) {
        let times = match growth {
            Flat => 2,
            Linear => 6,
        };
        // Reading more items may cost more, but no more for each.
        let more = |cost: u64| cost * large.2.max(small.2) / small.2;
        if large.0 > times * more(small.0) + 100 {
            slow.push(format!(
                "{name} should be {growth:?}, but took {}0 steps over 150 pages and {}0 over 600",
                small.0, large.0
            ));
        }
        if large.1 > small.1 + small.1 / 2 {
            slow.push(format!(
                "{name} prepares more statements in a larger notebook: {} lookups over 150 pages, {} over 600. Prepare once and rerun, or read the rows in one query",
                small.1, large.1
            ));
        }
    }
    assert!(
        slow.is_empty(),
        "these queries read more as the notebook grows; look for a scan or a view SQLite copies \
         (EXPLAIN QUERY PLAN):\n{}",
        slow.join("\n")
    );
    Ok(())
}

/// Database pages the connection opened last has written, or read into its cache, since the last call
/// for the same.
fn page_traffic(status: c_int) -> u64 {
    let (mut now, mut highest) = (0, 0);
    // SAFETY: the connection opened last on this thread is still open in the caller.
    let code = unsafe {
        libsqlite3_sys::sqlite3_db_status(LAST_OPENED.get(), status, &mut now, &mut highest, 1)
    };
    assert_eq!(code, libsqlite3_sys::SQLITE_OK);
    now as u64
}

#[derive(Debug)]
struct Costs {
    commits: u64,
    /// Database pages.
    written: u64,
    search_parts: u32,
    /// Steps and database pages read.
    opening: u64,
}

/// Storing pages together is one commit and shares its writes, and opening an index that was closed
/// reads none of it again.
#[test]
fn storing_and_opening_do_not_repeat_work_for_each_page() -> Result<()> {
    count_steps();
    let measure = |pages: usize| -> Result<Costs> {
        let notebook = TestNotebook::new(8, 5)?;
        let mut paths = notebook.paths.clone();
        paths.extend((0..pages).map(|n| format!("New {n}.md")));
        for path in &paths[8..] {
            notebook.save(path, "- new\n")?;
        }
        notebook.index.refresh()?;
        let pending = notebook.index.pending(1000)?;
        assert_eq!(pending.len(), pages);
        let analyses: Vec<PageIndex> = pending
            .iter()
            .map(|page| version(&page.path.to_lossy_string(), 3, &paths))
            .collect();
        let batch: Vec<(&str, &PageIndex)> = pending
            .iter()
            .zip(&analyses)
            .map(|(page, analysis)| (page.revision.as_str(), analysis))
            .collect();
        page_traffic(SQLITE_DBSTATUS_CACHE_WRITE);
        COMMITS.set(0);
        notebook.index.put_many(&batch)?;
        let (commits, written) = (COMMITS.get(), page_traffic(SQLITE_DBSTATUS_CACHE_WRITE));
        let parts: Option<u32> = notebook
            .index
            .connection
            .select_row("SELECT count(DISTINCT segid) FROM search_idx")?(
        )?;
        let TestNotebook { root, index, .. } = notebook;
        drop(index);
        STEPS.set(0);
        let _open = QueryIndex::open_folder(
            &root.path().join("notebook"),
            &root.path().join("state"),
            config(),
        )?;
        Ok(Costs {
            commits,
            written,
            search_parts: parts.unwrap_or(0),
            opening: STEPS.get() + page_traffic(SQLITE_DBSTATUS_CACHE_MISS),
        })
    };
    let (few, many) = (measure(16)?, measure(128)?);
    let costs = format!("{few:?} for 16 pages, {many:?} for 128");
    assert_eq!(
        (few.commits, many.commits),
        (1, 1),
        "a batch is one commit: {costs}"
    );
    assert!(
        few.search_parts <= 2 && many.search_parts <= 2,
        "a batch adds one part to the search index; write its search rows in one statement: {costs}"
    );
    assert!(
        many.written <= few.written * 8,
        "a page of a larger batch writes no more: {costs}"
    );
    assert!(
        few.opening > 0 && many.opening <= few.opening + few.opening / 4,
        "opening an index that was closed scans it; is it sealed on close, and the seal trusted? {costs}"
    );
    Ok(())
}

/// An index written with other tables must be rebuilt, which only a new format makes happen.
#[test]
fn a_changed_table_has_a_new_format() {
    let tables = Sha256::digest(schema::TABLES.join("\n"));
    let digest = format!("{tables:x}")[..16].to_owned();
    assert_eq!(
        (schema::FORMAT, digest.as_str()),
        (5, "5f0588d566d29edf"),
        "the index tables changed: raise FORMAT in index/schema.rs, then record the new pair here"
    );
}
