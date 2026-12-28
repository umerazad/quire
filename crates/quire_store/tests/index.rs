use anyhow::Result;
use quire_core::daily::{DailyCalendar, DailyLayout};
use quire_store::{
    index::{
        IndexConfig, IndexedBlock, IndexedLink, IndexedTag, IndexedTask, PageIndex, QueryIndex,
    },
    notebook::{Edit, NotebookStore},
    sync::json::JsString,
};
use std::path::Path;

fn save(store: &NotebookStore, page: &str, path: &str, text: &str) -> Result<String> {
    let base = store.heads(page)?;
    let ack = store.save(&Edit {
        page: page.into(),
        path: path.into(),
        text: text.into(),
        base,
        deleted: false,
        created: 1,
        recovery: None,
    })?;
    Ok(ack.revision_id().to_owned())
}

fn config(analyzer: i64) -> IndexConfig {
    IndexConfig {
        analyzer,
        layout: DailyLayout {
            folder: "daily".into(),
            title: "{YYYY}-{MM}-{DD}".into(),
        },
        calendar: DailyCalendar::utc(),
    }
}

fn link(kind: &str, target: &str, from: u32) -> IndexedLink {
    IndexedLink {
        kind: kind.into(),
        syntax: "wiki".into(),
        target: target.into(),
        from,
        to: from + target.len() as u32 + 4,
        text: format!("about {target}"),
        ..Default::default()
    }
}

fn block(id: Option<&str>, from: u32) -> IndexedBlock {
    IndexedBlock {
        key: id.map_or(format!("at-{from}"), str::to_owned),
        id: id.map(str::to_owned),
        from,
        to: from + 4,
        kind: "list".into(),
        text: "item".into(),
        ..Default::default()
    }
}

fn analyze_all(index: &QueryIndex, analyses: &[(&str, PageIndex)]) -> Result<()> {
    for pending in index.pending(256)? {
        let path = pending.path.as_str().unwrap().to_owned();
        let analysis = analyses
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, analysis)| analysis.clone())
            .unwrap_or_default();
        assert!(index.put(&pending.revision, &analysis)?);
    }
    assert_eq!(index.unanalyzed()?, 0);
    Ok(())
}

fn paths(links: &[quire_store::index::Backlink]) -> Vec<(String, u32)> {
    links
        .iter()
        .map(|link| (link.source.path.clone(), link.link.from))
        .collect()
}

fn open(root: &Path) -> Result<(NotebookStore, std::path::PathBuf)> {
    let database = root.join("local.sqlite");
    Ok((NotebookStore::open(&database, "nb", "local")?, database))
}

#[test]
fn the_catalogue_follows_selected_heads_and_never_writes_the_notebook() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    let first = save(&store, "a", "Alpha.md", "one")?;
    save(&store, "b", "Beta.md", "two")?;
    let index = QueryIndex::open(&database, config(1))?;
    let pending = index.pending(256)?;
    assert_eq!(pending.len(), 2);
    assert!(pending[0].text.as_str().is_some());
    analyze_all(&index, &[])?;
    let second = save(&store, "a", "Alpha.md", "one more")?;
    assert_ne!(first, second);
    let pending = index.pending(256)?;
    assert_eq!(
        pending
            .iter()
            .map(|page| page.revision.as_str())
            .collect::<Vec<_>>(),
        [second.as_str()]
    );
    assert!(
        !index.put(&first, &PageIndex::default())?,
        "a superseded revision is dropped"
    );
    let before = std::fs::read(&database)?;
    analyze_all(&index, &[])?;
    assert_eq!(
        std::fs::read(&database)?,
        before,
        "the index must not write the notebook"
    );
    Ok(())
}

#[test]
fn find_page_prefers_names_then_unique_titles_then_dates() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "n", "Notes/Plan.md", "---\ntitle: Roadmap\n---\n")?;
    save(&store, "s1", "One.md", "---\ntitle: Shared\n---\n")?;
    save(&store, "s2", "Two.md", "---\ntitle: Shared\n---\n")?;
    save(&store, "d1", "2026-10-30.md", "")?;
    save(&store, "d2", "daily/2026-10-30.md", "")?;
    let index = QueryIndex::open(&database, config(1))?;
    let found = |target: &str| -> Result<Option<String>> {
        Ok(index.find_page(target)?.map(|page| page.path))
    };
    assert_eq!(found("notes/plan.MD")?, Some("Notes/Plan.md".into()));
    assert_eq!(found("Roadmap#^x")?, Some("Notes/Plan.md".into()));
    assert_eq!(
        found("shared")?,
        None,
        "a title shared by two pages is ambiguous"
    );
    assert_eq!(found("One")?, Some("One.md".into()));
    assert_eq!(
        found("daily/2026-10-30")?,
        Some("daily/2026-10-30.md".into())
    );
    assert_eq!(
        found("2026-10-30")?,
        Some("2026-10-30.md".into()),
        "an exact name wins over the date"
    );
    assert_eq!(
        found("October 30th, 2026")?,
        Some("daily/2026-10-30.md".into()),
        "the daily folder wins for dates"
    );
    assert_eq!(found("Missing")?, None);
    Ok(())
}

#[test]
fn backlinks_mentions_tags_and_block_references_follow_the_reference_rules() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(
        &store,
        "t",
        "Target.md",
        "---\ntitle: Goal\n---\n- x ^tid\n",
    )?;
    save(&store, "x", "b/Source.md", "")?;
    save(&store, "y", "a/Other.md", "")?;
    save(&store, "z", "Dup.md", "")?;
    save(&store, "day", "daily/2026-10-30.md", "")?;
    let index = QueryIndex::open(&database, config(1))?;
    analyze_all(
        &index,
        &[
            (
                "Target.md",
                PageIndex {
                    blocks: vec![block(Some("tid"), 2), block(Some("dup"), 9)],
                    ..Default::default()
                },
            ),
            (
                "b/Source.md",
                PageIndex {
                    links: vec![
                        link("page", "Target", 30),
                        link("page", "goal", 10),
                        link("block", "tid", 50),
                        link("block", "Target#^tid", 60),
                        link("block", "dup", 70),
                        link("embed", "Target", 80),
                        link("page", "2026-10-30", 90),
                        link("page", "Nowhere", 95),
                    ],
                    tagged: vec![IndexedTag {
                        tag: "#Plan".into(),
                        from: 3,
                        block_id: None,
                        snippet: "s".into(),
                    }],
                    ..Default::default()
                },
            ),
            (
                "a/Other.md",
                PageIndex {
                    links: vec![
                        link("page", "target.md", 5),
                        link("page", "October 30th, 2026", 6),
                    ],
                    tagged: vec![IndexedTag {
                        tag: "#plan".into(),
                        from: 1,
                        block_id: Some("q".into()),
                        snippet: "o".into(),
                    }],
                    ..Default::default()
                },
            ),
            (
                "Dup.md",
                PageIndex {
                    blocks: vec![block(Some("dup"), 0)],
                    ..Default::default()
                },
            ),
        ],
    )?;
    let target = JsString::from("t");
    assert_eq!(
        paths(&index.backlinks(&target)?),
        [
            ("a/Other.md".into(), 5),
            ("b/Source.md".into(), 10),
            ("b/Source.md".into(), 30),
            ("b/Source.md".into(), 50),
            ("b/Source.md".into(), 60),
            ("b/Source.md".into(), 80),
        ],
        "an ambiguous block ID is not a backlink"
    );
    assert_eq!(
        paths(&index.backlinks(&JsString::from("day"))?),
        [("a/Other.md".into(), 6), ("b/Source.md".into(), 90)]
    );
    assert_eq!(
        paths(&index.mentions("Nowhere")?),
        [("b/Source.md".into(), 95)]
    );
    assert_eq!(index.resolve_block("dup")?, None);
    assert_eq!(
        index.resolve_block("Dup#^dup")?.map(|page| page.path),
        Some("Dup.md".into())
    );
    let tagged = index.tagged_blocks("PLAN")?;
    assert_eq!(
        tagged
            .iter()
            .map(|hit| hit.source.path.as_str())
            .collect::<Vec<_>>(),
        ["a/Other.md", "b/Source.md"]
    );
    let names = index.tag_names()?;
    assert_eq!(names.len(), 1);
    assert_eq!((names[0].label.as_str(), names[0].count), ("#plan", 2));
    Ok(())
}

#[test]
fn damaged_foreign_or_outdated_indexes_rebuild_without_touching_notes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "a", "A.md", "text")?;
    let index = QueryIndex::open(&database, config(1))?;
    analyze_all(&index, &[])?;
    drop(index);
    let index = QueryIndex::open(&database, config(1))?;
    assert_eq!(index.unanalyzed()?, 0, "a matching index is reused");
    drop(index);
    let index = QueryIndex::open(&database, config(2))?;
    assert_eq!(index.unanalyzed()?, 1, "a new analyzer version rebuilds");
    drop(index);
    std::fs::write(root.path().join("query-index.sqlite"), b"not a database")?;
    let _ = std::fs::remove_file(root.path().join("query-index.sqlite-wal"));
    let index = QueryIndex::open(&database, config(2))?;
    assert_eq!(index.unanalyzed()?, 1, "a damaged file is replaced");
    assert!(store.get(&store.heads("a")?[0])?.is_some());
    Ok(())
}

#[test]
fn overlays_shadow_committed_rows_and_release_after_the_final_analysis() -> Result<()> {
    use quire_store::index::Overlay;
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "s", "Source.md", "old")?;
    save(&store, "x", "X.md", "")?;
    save(&store, "y", "Y.md", "")?;
    let index = QueryIndex::open(&database, config(1))?;
    let to = |target: &str| PageIndex {
        links: vec![link("page", target, 2)],
        ..Default::default()
    };
    analyze_all(&index, &[("Source.md", to("X"))])?;
    let count = |page: &str| -> Result<usize> { Ok(index.backlinks(&JsString::from(page))?.len()) };
    assert_eq!((count("x")?, count("y")?), (1, 0));
    let generation = index.generation();
    let overlay = |target: &str| Overlay {
        path: "Source.md".into(),
        title: "Source".into(),
        index: to(target),
    };
    index.set_overlay(&JsString::from("s"), &overlay("Y"))?;
    assert!(index.generation() > generation);
    assert_eq!(
        (count("x")?, count("y")?),
        (0, 1),
        "the overlay replaces, never adds"
    );
    index.set_overlay(&JsString::from("s"), &overlay("Y"))?;
    assert_eq!(count("y")?, 1, "replacing an overlay does not duplicate it");

    index.set_overlay(
        &JsString::from("new"),
        &Overlay {
            path: "Fresh.md".into(),
            title: "Fresh".into(),
            index: to("X"),
        },
    )?;
    assert_eq!(
        index.find_page("fresh")?.map(|page| page.path),
        Some("Fresh.md".into())
    );
    assert_eq!(count("x")?, 1, "an unsaved page links like a saved one");
    index.release_overlay(&JsString::from("new"))?;
    assert_eq!(
        index.find_page("fresh")?,
        None,
        "a never-saved page leaves on release"
    );

    save(&store, "s", "Source.md", "new")?;
    index.release_overlay(&JsString::from("s"))?;
    assert_eq!(index.unanalyzed()?, 1);
    assert_eq!(
        count("y")?,
        1,
        "the overlay stays until the final save is analyzed"
    );
    analyze_all(&index, &[("Source.md", to("Y"))])?;
    assert_eq!(count("y")?, 1);
    let source = index.find_page("Source")?.unwrap();
    assert!(
        !source.revision.starts_with("overlay:"),
        "committed rows took over"
    );
    Ok(())
}

fn task(text: &str, state: &str, dates: quire_core::tasks::DateSources) -> IndexedTask {
    IndexedTask {
        key: text.into(),
        raw: format!("[ ] {text}"),
        text: text.into(),
        state: state.into(),
        dates,
        ..Default::default()
    }
}

fn due_by_link(target: &str) -> quire_core::tasks::DateSources {
    quire_core::tasks::DateSources {
        links: vec![target.into()],
        ..Default::default()
    }
}

#[test]
fn task_rows_keep_date_sources_through_layout_changes_and_overlays() -> Result<()> {
    use quire_store::index::{Overlay, TaskQuery};
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "w", "Work.md", "tasks")?;
    save(&store, "d", "daily/28.10.2026.md", "daily")?;
    let analyses = [
        (
            "Work.md",
            PageIndex {
                tasks: vec![
                    task("Dotted", "next", due_by_link("30.10.2026")),
                    task("Iso", "next", due_by_link("2026-10-31")),
                ],
                ..Default::default()
            },
        ),
        (
            "daily/28.10.2026.md",
            PageIndex {
                tasks: vec![task("On the day", "inbox", Default::default())],
                ..Default::default()
            },
        ),
    ];
    let dues = |index: &QueryIndex| -> Result<Vec<(String, Option<String>)>> {
        Ok(index
            .tasks()?
            .into_iter()
            .map(|task| (task.text, task.due))
            .collect())
    };
    {
        let index = QueryIndex::open(&database, config(1))?;
        analyze_all(&index, &analyses)?;
        assert_eq!(
            dues(&index)?,
            [
                ("On the day".into(), None),
                ("Dotted".into(), None),
                ("Iso".into(), Some("2026-10-31".into())),
            ]
        );
    }
    let dotted = IndexConfig {
        layout: DailyLayout {
            folder: "daily".into(),
            title: "{DD}.{MM}.{YYYY}".into(),
        },
        ..config(1)
    };
    let index = QueryIndex::open(&database, dotted)?;
    assert_eq!(index.unanalyzed()?, 0, "a layout change reparses nothing");
    assert_eq!(
        dues(&index)?,
        [
            ("On the day".into(), Some("2026-10-28".into())),
            ("Dotted".into(), Some("2026-10-30".into())),
            ("Iso".into(), Some("2026-10-31".into())),
        ],
        "dates come from the stored sources and the daily page under the new layout"
    );
    let board = |index: &QueryIndex| {
        index.task_board(&TaskQuery {
            view: quire_core::workspace::TaskView::Next,
            today: "2026-10-30".into(),
            limit: 40,
            ..Default::default()
        })
    };
    assert_eq!(board(&index)?.counts.due, 2);
    let overlay = |tasks: Vec<IndexedTask>| Overlay {
        path: "Work.md".into(),
        title: "Work".into(),
        index: PageIndex {
            tasks,
            front_tags: vec!["project".into()],
            ..Default::default()
        },
    };
    index.set_overlay(
        &JsString::from("w"),
        &overlay(vec![task("Typed", "next", Default::default())]),
    )?;
    index.set_overlay(
        &JsString::from("w"),
        &overlay(vec![
            task("Typed", "next", Default::default()),
            task("More", "waiting", Default::default()),
        ]),
    )?;
    let shown = board(&index)?;
    assert_eq!(
        shown
            .rows
            .iter()
            .map(|task| task.text.as_str())
            .collect::<Vec<_>>(),
        ["Typed"],
        "unsaved tasks replace the page's saved ones"
    );
    assert_eq!((shown.counts.next, shown.counts.waiting), (1, 1));
    assert_eq!(
        shown.projects[0].open, 2,
        "front matter overlays replace each other instead of colliding"
    );
    Ok(())
}

#[test]
fn linked_tasks_come_from_other_pages_linking_by_any_name() -> Result<()> {
    use quire_core::workspace::TaskStatus;
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "m", "Meeting.md", "m")?;
    save(&store, "w", "Work.md", "w")?;
    save(&store, "d", "daily/2026-10-30.md", "d")?;
    let linked = |text: &str, state: &str, links: &[&str]| IndexedTask {
        links: links.iter().map(|link| link.to_string()).collect(),
        ..task(text, state, Default::default())
    };
    let analyses = [
        (
            "Meeting.md",
            PageIndex {
                tasks: vec![linked("Own task", "next", &["Meeting"])],
                ..Default::default()
            },
        ),
        (
            "Work.md",
            PageIndex {
                tasks: vec![
                    linked("Send notes", "next", &["meeting"]),
                    linked("Booked room", "done", &["Meeting.md"]),
                    linked("Unrelated", "next", &["Elsewhere"]),
                    linked("Agenda item", "next", &["Elsewhere", "Meeting#Agenda"]),
                    linked("On the day", "next", &["2026-10-30"]),
                ],
                ..Default::default()
            },
        ),
    ];
    let index = QueryIndex::open(&database, config(1))?;
    analyze_all(&index, &analyses)?;
    let tasks = index.linked_tasks("m")?;
    let texts: Vec<&str> = tasks.iter().map(|task| task.text.as_str()).collect();
    assert_eq!(texts, ["Send notes", "Booked room", "Agenda item"]);
    let on_the_day: Vec<String> = index
        .linked_tasks("d")?
        .into_iter()
        .map(|task| task.text)
        .collect();
    assert_eq!(
        on_the_day,
        ["On the day"],
        "a date link names its daily page"
    );
    assert!(index.linked_tasks("missing")?.is_empty());
    let shown = |status| {
        tasks
            .iter()
            .filter(|task| task.has_status(status, "2026-10-30"))
            .count()
    };
    assert_eq!(
        TaskStatus::ALL.map(shown),
        [3, 2, 0, 1],
        "All, Open, Due, Done"
    );
    Ok(())
}

#[test]
fn block_choices_and_previews_read_live_blocks_and_refuse_ambiguous_ids() -> Result<()> {
    use quire_store::index::Overlay;
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "a", "Alpha.md", "a")?;
    save(&store, "b", "Beta.md", "b")?;
    let index = QueryIndex::open(&database, config(1))?;
    let text =
        |id: Option<&str>, from: u32, text: &str, kind: &str, parent: Option<&str>| IndexedBlock {
            text: text.into(),
            kind: kind.into(),
            parent: parent.map(str::to_owned),
            ..block(id, from)
        };
    let alpha = PageIndex {
        blocks: vec![
            text(Some("zebra"), 0, "Zebras graze at dawn", "list", None),
            text(None, 10, "zebra child", "list", Some("zebra")),
            text(None, 20, "zebra code", "code", None),
        ],
        ..Default::default()
    };
    let beta = PageIndex {
        blocks: vec![text(Some("dup"), 0, "Dawn chorus", "paragraph", None)],
        ..Default::default()
    };
    analyze_all(&index, &[("Alpha.md", alpha), ("Beta.md", beta)])?;
    let choices = |query: &str, limit: usize| -> Result<Vec<(String, String)>> {
        Ok(index
            .block_choices(query, limit)?
            .into_iter()
            .map(|choice| (choice.source.path, choice.key))
            .collect())
    };
    let pair = |path: &str, key: &str| (path.to_owned(), key.to_owned());
    assert_eq!(
        choices("ZEBRA", 10)?,
        [pair("Alpha.md", "at-10"), pair("Alpha.md", "zebra")],
        "code blocks are left out, and the shorter of two openings ranks first"
    );
    assert_eq!(
        choices("dawn", 10)?,
        [pair("Beta.md", "dup"), pair("Alpha.md", "zebra")],
        "a block opening with the query ranks above one holding it later"
    );
    assert_eq!(choices("dawn graze", 10)?, [pair("Alpha.md", "zebra")]);
    assert_eq!(
        choices("", 10)?,
        [
            pair("Alpha.md", "zebra"),
            pair("Alpha.md", "at-10"),
            pair("Beta.md", "dup")
        ],
        "an empty query keeps page order"
    );
    assert_eq!(
        choices("", 1)?.len(),
        1,
        "an empty query lists blocks up to the limit"
    );

    let preview = index.block_preview("zebra")?.unwrap();
    assert_eq!(
        (
            preview.source.path.as_str(),
            preview.text.as_str(),
            preview.children
        ),
        ("Alpha.md", "Zebras graze at dawn", true)
    );
    assert_eq!(index.block_preview("Alpha#^zebra")?.unwrap().id, "zebra");
    assert!(index.block_preview("Beta#^zebra")?.is_none());
    assert!(index.block_preview("missing")?.is_none());

    index.set_overlay(
        &JsString::from("a"),
        &Overlay {
            path: "Alpha.md".into(),
            title: "Alpha".into(),
            index: PageIndex {
                blocks: vec![text(Some("dup"), 0, "Unsaved dawn", "list", None)],
                ..Default::default()
            },
        },
    )?;
    assert!(
        index.block_preview("dup")?.is_none(),
        "an ID on two pages resolves to nothing"
    );
    assert!(index.block_preview("zebra")?.is_none());
    assert_eq!(
        choices("unsaved", 10)?,
        [pair("Alpha.md", "dup")],
        "unsaved text is offered"
    );
    Ok(())
}

#[test]
fn heading_links_find_the_page_and_its_first_matching_heading() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "a", "Alpha.md", "a")?;
    let index = QueryIndex::open(&database, config(1))?;
    let heading = |from: u32, text: &str, kind: &str| IndexedBlock {
        text: text.into(),
        kind: kind.into(),
        ..block(None, from)
    };
    let alpha = PageIndex {
        blocks: vec![
            heading(0, "# Intro", "heading"),
            heading(10, "Plan B", "list"),
            heading(20, "## Plan  B ", "heading"),
            heading(30, "### plan b", "heading"),
        ],
        ..Default::default()
    };
    analyze_all(&index, &[("Alpha.md", alpha)])?;
    type Found = Option<(String, Option<(String, u32)>)>;
    let found = |target: &str| -> Result<Found> {
        Ok(index
            .find_heading(target)?
            .map(|found| (found.page.path, found.heading)))
    };
    let alpha = |heading: Option<(&str, u32)>| {
        Some((
            "Alpha.md".to_owned(),
            heading.map(|(key, at)| (key.to_owned(), at)),
        ))
    };
    assert_eq!(
        found("Alpha#plan b")?,
        alpha(Some(("at-30", 30))),
        "list blocks are not headings; inner spaces count"
    );
    assert_eq!(found("alpha#Plan  B")?, alpha(Some(("at-20", 20))));
    assert_eq!(found("Alpha# Intro ")?, alpha(Some(("at-0", 0))));
    assert_eq!(
        found("Alpha#Missing")?,
        alpha(None),
        "the page opens without the heading"
    );
    assert_eq!(found("Alpha")?, alpha(None));
    assert_eq!(found("Nowhere#Intro")?, None);
    assert_eq!(quire_store::index::heading_of("Alpha#^id"), None);
    Ok(())
}

#[test]
fn page_previews_start_at_the_page_or_its_heading_and_skip_code() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "a", "Alpha.md", "a")?;
    let index = QueryIndex::open(&database, config(1))?;
    let at = |from: u32, text: &str, kind: &str| IndexedBlock {
        text: text.into(),
        kind: kind.into(),
        ..block(None, from)
    };
    let alpha = PageIndex {
        blocks: vec![
            at(0, "# Intro", "heading"),
            at(10, "first", "list"),
            at(20, "let x = 1;", "code"),
            at(30, "", "list"),
            at(40, "## Plan", "heading"),
            at(50, "step", "list"),
        ],
        ..Default::default()
    };
    analyze_all(&index, &[("Alpha.md", alpha)])?;
    let lines = |target: &str, limit: usize| -> Result<Option<Vec<String>>> {
        Ok(index
            .page_preview(target, limit)?
            .map(|preview| preview.lines))
    };
    assert_eq!(
        lines("Alpha", 3)?,
        Some(vec!["Intro".into(), "first".into(), "Plan".into()])
    );
    assert_eq!(
        lines("Alpha#plan", 5)?,
        Some(vec!["Plan".into(), "step".into()])
    );
    assert_eq!(
        lines("Alpha#Missing", 1)?,
        Some(vec!["Intro".into()]),
        "a missing heading previews the page top"
    );
    assert_eq!(lines("Nowhere", 3)?, None);
    Ok(())
}

#[test]
fn relocation_candidates_include_pages_not_analyzed_yet() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "o", "Old.md", "- old")?;
    save(&store, "l", "Links.md", "- [o](Old.md)")?;
    save(&store, "k", "Keep.md", "- keep")?;
    let index = QueryIndex::open(&database, config(1))?;
    analyze_all(&index, &[])?;
    let candidates = |index: &QueryIndex| -> Result<Vec<String>> {
        Ok(index
            .relocation(&JsString::from("o"))?
            .unwrap()
            .candidates
            .into_iter()
            .map(|page| page.path)
            .collect())
    };
    assert_eq!(candidates(&index)?, ["Old.md"], "no analysis names a link");
    // Another writer saves a page; until it is analyzed, its links are unknown, so it is read.
    save(&store, "l", "Links.md", "- [o](Old.md) edited")?;
    assert_eq!(candidates(&index)?, ["Old.md", "Links.md"]);
    analyze_all(&index, &[])?;
    assert_eq!(candidates(&index)?, ["Old.md"]);
    Ok(())
}

#[test]
fn search_reads_unsaved_text_of_open_pages_instead_of_their_last_save() -> Result<()> {
    use quire_store::index::Overlay;
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "s", "Source.md", "- saved wombat")?;
    save(&store, "o", "Other.md", "- other wombat")?;
    let index = QueryIndex::open(&database, config(1))?;
    let says = |text: &str, id: Option<&str>| PageIndex {
        blocks: vec![IndexedBlock {
            text: text.into(),
            id: id.map(str::to_owned),
            ..block(None, 0)
        }],
        ..Default::default()
    };
    analyze_all(
        &index,
        &[
            ("Source.md", says("saved wombat", None)),
            ("Other.md", says("other wombat", None)),
        ],
    )?;
    let hits = |query: &str| -> Result<Vec<(String, String, Option<String>)>> {
        Ok(index
            .search(query)?
            .into_iter()
            .map(|hit| (hit.source.title, hit.snippet, hit.block_id))
            .collect())
    };
    assert_eq!(hits("wombat")?.len(), 2);
    let by_title = hits("source")?.len();
    index.set_overlay(
        &JsString::from("s"),
        &Overlay {
            path: "Source.md".into(),
            title: "Source".into(),
            index: says("typed quokka", Some("b1")),
        },
    )?;
    assert_eq!(
        hits("quokka")?,
        [("Source".into(), "typed quokka".into(), Some("b1".into()))],
        "unsaved text is found with its block"
    );
    assert_eq!(
        hits("wombat")?,
        [("Other".into(), "other wombat".into(), None)],
        "the open page's saved text no longer matches"
    );
    assert_eq!(
        hits("source")?.len(),
        by_title,
        "the title matches the unsaved rows in place of the saved ones"
    );
    index.release_overlay(&JsString::from("s"))?;
    assert!(hits("quokka")?.is_empty());
    assert_eq!(hits("wombat")?.len(), 2);
    Ok(())
}

#[test]
fn tagged_tasks_pair_each_tagged_task_block_with_its_task() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "a", "A.md", "")?;
    let index = QueryIndex::open(&database, config(1))?;
    let block_at = |from: u32| IndexedBlock {
        content_from: from + 2,
        ..block(None, from)
    };
    let tagged = |from: u32| quire_store::index::IndexedTag {
        tag: "#plan".into(),
        from: from + 2,
        block_id: None,
        snippet: "s".into(),
    };
    let task_at = |from: u32, text: &str| IndexedTask {
        from,
        ..task(text, "next", Default::default())
    };
    analyze_all(
        &index,
        &[(
            "A.md",
            PageIndex {
                blocks: vec![block_at(0), block_at(20), block_at(40)],
                tagged: vec![tagged(0), tagged(20)],
                tasks: vec![task_at(0, "Tagged task"), task_at(40, "Untagged task")],
                ..Default::default()
            },
        )],
    )?;
    let tasks = index.tagged_tasks("plan")?;
    assert_eq!(
        tasks.len(),
        1,
        "the tagged plain block and the untagged task are left out"
    );
    let ((_, from), task) = tasks.into_iter().next().unwrap();
    assert_eq!((from, task.text.as_str()), (2, "Tagged task"));
    Ok(())
}

#[test]
fn outlines_list_as_many_nested_blocks_as_asked_and_count_the_rest() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    let revision = save(&store, "a", "Alpha.md", "outline")?;
    let index = QueryIndex::open(&database, config(1))?;
    let nested = |n: u32| IndexedBlock {
        key: format!("k{n}"),
        from: 10 * n,
        to: 10 * n + 5,
        content_from: 10 * n + 2,
        content_to: 10 * n + 5,
        subtree_to: 10 * n + 5,
        depth: 1,
        kind: "list".into(),
        parent: Some("k0".into()),
        text: format!("child {n}"),
        content: format!("child {n}"),
        ..Default::default()
    };
    let parent = IndexedBlock {
        subtree_to: 10 * 12 + 5,
        depth: 0,
        parent: None,
        text: "parent".into(),
        content: "parent".into(),
        ..nested(0)
    };
    let blocks = std::iter::once(parent)
        .chain((1..=12).map(nested))
        .collect();
    analyze_all(
        &index,
        &[(
            "Alpha.md",
            PageIndex {
                blocks,
                ..Default::default()
            },
        )],
    )?;
    let outlines = index.outlines_with(&[(revision.clone(), 3, 8), (revision.clone(), 3, 50)])?;
    assert_eq!(outlines[0], index.outlines(&[(revision, 3)])?[0]);
    assert_eq!(outlines[0].children.len(), 8);
    assert_eq!(outlines[0].more_children, 4);
    assert_eq!(outlines[1].children.len(), 12);
    assert_eq!(outlines[1].children[11], (1, "child 12".into()));
    assert_eq!(outlines[1].more_children, 0);
    Ok(())
}

#[test]
fn text_hits_find_substrings_in_unsaved_text_up_to_eight_per_page() -> Result<()> {
    use quire_store::index::Overlay;
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "a", "Alpha.md", "a")?;
    save(&store, "b", "Beta.md", "b")?;
    let index = QueryIndex::open(&database, config(1))?;
    let lines = |texts: &[&str]| PageIndex {
        blocks: texts
            .iter()
            .enumerate()
            .map(|(at, text)| IndexedBlock {
                text: (*text).into(),
                ..block(None, at as u32 * 10)
            })
            .collect(),
        ..Default::default()
    };
    let many: Vec<String> = (0..10).map(|n| format!("pineapple {n}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    analyze_all(
        &index,
        &[
            ("Alpha.md", lines(&many)),
            (
                "Beta.md",
                lines(&["Éclair au Café", "日本語のメモ", "", "Apples"]),
            ),
        ],
    )?;
    let hits = |query: &str, limit: usize| -> Result<Vec<(String, String, Option<u32>)>> {
        Ok(index
            .text_hits(query, 8, limit)?
            .into_iter()
            .map(|hit| (hit.source.path, hit.snippet, hit.from))
            .collect())
    };
    let found = hits("APPLE", 40)?;
    assert_eq!(
        found.len(),
        9,
        "eight from Alpha and one from Beta: {found:?}"
    );
    assert_eq!(
        found[0],
        ("Alpha.md".into(), "pineapple 0".into(), Some(0)),
        "page path then block order, with the block's start"
    );
    assert_eq!(found[7].1, "pineapple 7");
    assert_eq!(found[8], ("Beta.md".into(), "Apples".into(), Some(30)));
    assert_eq!(hits("apple", 3)?.len(), 3, "the limit holds across pages");
    assert_eq!(
        hits("café", 40)?,
        [("Beta.md".into(), "Éclair au Café".into(), Some(0))],
        "letters outside ASCII match ignoring case"
    );
    assert_eq!(hits("éCLAIR", 40)?.len(), 1);
    assert_eq!(hits("語のメ", 40)?.len(), 1, "caseless scripts match");
    assert!(hits("  ", 40)?.is_empty(), "blank queries find nothing");
    assert_eq!(hits("eapple 1", 40)?.len(), 1, "the query is one phrase");

    index.set_overlay(
        &JsString::from("b"),
        &Overlay {
            path: "Beta.md".into(),
            title: "Beta".into(),
            index: lines(&["typed but unsaved"]),
        },
    )?;
    assert_eq!(
        hits("unsaved", 40)?,
        [("Beta.md".into(), "typed but unsaved".into(), Some(0))],
        "unsaved text is found"
    );
    assert!(
        hits("café", 40)?.is_empty(),
        "the open page's saved text no longer matches"
    );
    Ok(())
}

/// Breaks the `blocks` table's root page, which opening the index never reads.
#[cfg(unix)]
fn damage_blocks(file: &Path) -> Result<()> {
    let connection = sqlez::connection::Connection::open_file(file.to_str().unwrap());
    let root: i64 =
        connection.select_row("SELECT rootpage FROM sqlite_schema WHERE name='blocks'")?()?
            .unwrap();
    drop(connection);
    let mut bytes = std::fs::read(file)?;
    let page_size = match u16::from_be_bytes([bytes[16], bytes[17]]) {
        1 => 65536,
        size => size as usize,
    };
    bytes[(root as usize - 1) * page_size] = 0x01;
    std::fs::write(file, bytes)?;
    Ok(())
}

/// Copies the index file's size and times into its seal, as unnoticed media damage would leave it.
#[cfg(unix)]
fn forge_seal(file: &Path) -> Result<()> {
    let metadata = std::fs::metadata(file)?;
    let nanos = |time: std::time::SystemTime| {
        time.duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    };
    use std::os::unix::fs::MetadataExt as _;
    let changed = (metadata.ctime() as i128) * 1_000_000_000 + metadata.ctime_nsec() as i128;
    std::fs::write(
        file.with_file_name("query-index.sqlite-sealed"),
        format!(
            "{}:{}:{changed}",
            metadata.len(),
            nanos(metadata.modified()?)
        ),
    )?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_sealed_index_opens_without_a_full_scan_until_its_file_changes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    let names: Vec<String> = (0..40).map(|n| format!("P{n}.md")).collect();
    for (n, name) in names.iter().enumerate() {
        save(&store, &format!("p{n}"), name, "text")?;
    }
    let analysis = PageIndex {
        blocks: (0..50).map(|n| block(None, n * 10)).collect(),
        ..Default::default()
    };
    let analyses: Vec<(&str, PageIndex)> = names
        .iter()
        .map(|name| (name.as_str(), analysis.clone()))
        .collect();
    let file = root.path().join("query-index.sqlite");
    let seal = root.path().join("query-index.sqlite-sealed");

    let index = QueryIndex::open(&database, config(1))?;
    analyze_all(&index, &analyses)?;
    assert!(index.seal()?);
    assert!(
        index.seal()?,
        "sealing an unchanged index again is harmless"
    );
    drop(index);
    assert!(seal.exists());
    let index = QueryIndex::open(&database, config(1))?;
    assert_eq!(index.unanalyzed()?, 0);
    drop(index);

    damage_blocks(&file)?;
    let index = QueryIndex::open(&database, config(1))?;
    assert_eq!(
        index.unanalyzed()?,
        40,
        "a sealed file that changed is scanned, found damaged, and rebuilt"
    );
    analyze_all(&index, &analyses)?;
    assert!(index.seal()?);
    drop(index);

    damage_blocks(&file)?;
    forge_seal(&file)?;
    let index = QueryIndex::open(&database, config(1))?;
    assert_eq!(
        index.unanalyzed()?,
        0,
        "a file matching its seal opens without the full-file scan"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_crash_after_unsealed_changes_brings_back_the_full_scan() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "a", "A.md", "text")?;
    let analysis = PageIndex {
        blocks: vec![block(None, 0)],
        ..Default::default()
    };
    let file = root.path().join("query-index.sqlite");
    let index = QueryIndex::open(&database, config(1))?;
    analyze_all(&index, &[("A.md", analysis)])?;
    assert!(index.seal()?);
    save(&store, "b", "B.md", "text")?;
    analyze_all(&index, &[])?;
    // The process dies with the change only in the write-ahead log.
    std::mem::forget(index);

    damage_blocks(&file)?;
    forge_seal(&file)?;
    let index = QueryIndex::open(&database, config(1))?;
    assert_eq!(
        index.unanalyzed()?,
        2,
        "a seal with changes waiting in the log is not trusted, so the damage is found"
    );
    Ok(())
}

#[test]
fn closing_an_index_seals_its_last_changes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "a", "A.md", "text")?;
    let index = QueryIndex::open(&database, config(1))?;
    analyze_all(&index, &[])?;
    drop(index);
    let file = root.path().join("query-index.sqlite");
    let sealed = std::fs::read_to_string(file.with_file_name("query-index.sqlite-sealed"))?;
    assert_eq!(
        sealed.split(':').next(),
        Some(std::fs::metadata(&file)?.len().to_string().as_str())
    );
    Ok(())
}

fn tagged(tags: &[&str]) -> PageIndex {
    PageIndex {
        tagged: tags
            .iter()
            .enumerate()
            .map(|(at, tag)| IndexedTag {
                tag: (*tag).into(),
                from: at as u32 * 10,
                block_id: None,
                snippet: "s".into(),
            })
            .collect(),
        ..Default::default()
    }
}

fn names(index: &QueryIndex) -> Result<Vec<(String, usize)>> {
    Ok(index
        .tag_names()?
        .into_iter()
        .map(|name| (name.label, name.count))
        .collect())
}

#[test]
fn tag_counts_follow_open_pages_and_saves_while_saved_tags_are_tallied_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "a", "A.md", "a")?;
    save(&store, "b", "B.md", "b")?;
    let index = QueryIndex::open(&database, config(1))?;
    analyze_all(
        &index,
        &[
            ("A.md", tagged(&["#Plan"])),
            ("B.md", tagged(&["#plan", "#Idea"])),
        ],
    )?;
    let saved = vec![("#Idea".to_owned(), 1), ("#Plan".to_owned(), 2)];
    assert_eq!(names(&index)?, saved);
    assert_eq!(names(&index)?, saved);

    index.set_overlay(
        &JsString::from("a"),
        &quire_store::index::Overlay {
            path: "A.md".into(),
            title: "A".into(),
            index: tagged(&["#Other"]),
        },
    )?;
    assert_eq!(
        names(&index)?,
        [
            ("#Idea".into(), 1),
            ("#Other".into(), 1),
            ("#plan".into(), 1)
        ],
        "A's unsaved text replaces its saved tags, so B's spelling comes first"
    );

    index.release_overlay(&JsString::from("a"))?;
    assert_eq!(names(&index)?, saved);

    save(&store, "b", "B.md", "b2")?;
    analyze_all(&index, &[("B.md", tagged(&["#Idea"]))])?;
    assert_eq!(
        names(&index)?,
        [("#Idea".into(), 1), ("#Plan".into(), 1)],
        "a save is counted"
    );
    Ok(())
}

#[test]
fn a_saved_page_keeps_its_analyzed_rows_until_its_new_save_is_analyzed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, database) = open(root.path())?;
    save(&store, "a", "Ana.md", "a")?;
    save(&store, "w", "Work.md", "- [ ] Book the venue [[Ana]] #plan")?;
    let work = |state: &str| PageIndex {
        tasks: vec![IndexedTask {
            links: vec!["Ana".into()],
            ..task("Book the venue", state, Default::default())
        }],
        links: vec![link("page", "Ana", 2)],
        ..tagged(&["#plan"])
    };
    let index = QueryIndex::open(&database, config(1))?;
    analyze_all(&index, &[("Work.md", work("next"))])?;
    let states = |index: &QueryIndex| -> Result<Vec<String>> {
        Ok(index
            .linked_tasks("a")?
            .into_iter()
            .map(|task| format!("{:?}", task.state))
            .collect())
    };
    let open = states(&index)?;
    assert_eq!(open.len(), 1);
    let listed = |index: &QueryIndex| -> Result<usize> {
        Ok(index
            .pages()?
            .iter()
            .filter(|listed| listed.page.path == "Work.md")
            .count())
    };

    save(&store, "w", "Work.md", "- [x] Book the venue [[Ana]] #plan")?;
    save(
        &store,
        "w",
        "Work.md",
        "- [x] Book the venue [[Ana]] #plan ",
    )?;
    assert_eq!(index.unanalyzed()?, 1, "only the newest save waits");
    assert_eq!(
        states(&index)?,
        open,
        "the last analysis answers until the new save is analyzed, never an empty list"
    );
    assert_eq!(index.backlinks(&JsString::from("a"))?.len(), 1);
    assert_eq!(names(&index)?, [("#plan".to_owned(), 1)]);
    assert_eq!(listed(&index)?, 1, "the page is listed once");
    assert!(index.find_page("Work")?.is_some());
    let unread = |index: &QueryIndex| -> Result<bool> {
        Ok(index
            .relocation(&JsString::from("a"))?
            .unwrap()
            .candidates
            .iter()
            .any(|page| page.path == "Work.md"))
    };
    assert!(
        unread(&index)?,
        "a page whose newest save is unread is still read in full"
    );
    assert_eq!(index.folder_link_candidates("nowhere")?.len(), 1);

    analyze_all(&index, &[("Work.md", work("done"))])?;
    let done = states(&index)?;
    assert_eq!(done.len(), 1);
    assert_ne!(done, open, "the new analysis replaced the old");
    assert_eq!(index.backlinks(&JsString::from("a"))?.len(), 1);
    assert_eq!(names(&index)?, [("#plan".to_owned(), 1)]);
    assert_eq!(listed(&index)?, 1);
    assert!(index.folder_link_candidates("nowhere")?.is_empty());

    store.save(&Edit {
        page: "w".into(),
        path: "Work.md".into(),
        text: "".into(),
        base: store.heads("w")?,
        deleted: true,
        created: 1,
        recovery: None,
    })?;
    assert!(states(&index)?.is_empty(), "a deleted page leaves at once");
    assert_eq!(listed(&index)?, 0);
    Ok(())
}
