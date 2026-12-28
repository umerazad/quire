//! Derives query-index rows from page text with the editor's own Markdown analysis, so indexed
//! queries and the open editor can never disagree about blocks, references, or tags.

use crate::{
    markdown_blocks::{self, Block},
    page_analysis::analyze_inline,
};
use gpui::App;
use language::BufferSnapshot;
use quire_core::{json::JsString, markdown::frontmatter_tags};
use quire_store::index::{IndexedBlock, IndexedLink, IndexedTag, IndexedTask, PageIndex, tag_key};
use std::{collections::HashSet, future::Future};

/// Bump whenever analysis output changes; the index then rebuilds itself.
pub const ANALYZER_VERSION: i64 = 7;

/// The editor's view of stored text: every line break becomes `\n`. Unpaired surrogates become
/// U+FFFD, which keeps UTF-16 offsets unchanged.
pub fn editor_text(text: &JsString) -> String {
    let text = text.to_lossy_string();
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text
    }
}

/// Analyzes one page. Parsing happens in the returned future, which belongs on the background
/// executor. Returns None if the Markdown grammar is unavailable.
pub fn analyze(
    text: String,
    cx: &mut App,
) -> impl Future<Output = Option<PageIndex>> + Send + use<> {
    let snapshot = crate::markdown::detached_snapshot(&text, cx);
    async move { index_snapshot(&snapshot.await, &text) }
}

fn block_at(blocks: &[IndexedBlock], position: u32) -> Option<&IndexedBlock> {
    let index = blocks.partition_point(|block| block.from <= position);
    let block = blocks.get(index.checked_sub(1)?)?;
    (position <= block.to).then_some(block)
}

pub fn index_snapshot(snapshot: &BufferSnapshot, text: &str) -> Option<PageIndex> {
    let utf16 = |offset: usize| snapshot.text.offset_to_offset_utf16(offset).0 as u32;
    let blocks: Vec<IndexedBlock> = markdown_blocks::blocks(snapshot)?
        .iter()
        .map(|block: &Block| IndexedBlock {
            key: block.key.clone(),
            id: block.id.clone(),
            from: utf16(block.from),
            to: utf16(block.content_to),
            content_from: utf16(block.content_from),
            content_to: utf16(block.content_to),
            subtree_to: utf16(block.subtree_to),
            depth: block.depth as u32,
            kind: block.kind.into(),
            parent: block.parent.clone(),
            text: markdown_blocks::block_text(snapshot, block),
            content: snapshot
                .text_for_range(block.content_from..block.content_to)
                .collect(),
        })
        .collect();
    let inline = analyze_inline(snapshot)?;
    let links = inline
        .references
        .iter()
        .map(|reference| {
            let from = utf16(reference.range.start);
            IndexedLink {
                kind: reference.kind.as_str().into(),
                syntax: reference.syntax.as_str().into(),
                target: reference.target.clone(),
                label: reference.label.clone(),
                media: reference.media.map(|media| media.as_str().into()),
                from,
                to: utf16(reference.range.end),
                text: block_at(&blocks, from).map_or_else(
                    || text[reference.range.clone()].to_owned(),
                    |block| block.text.clone(),
                ),
            }
        })
        .collect();
    let mut seen = HashSet::new();
    let tagged = inline
        .tags
        .iter()
        .filter_map(|tag| {
            let from = utf16(tag.range.start);
            let block = block_at(&blocks, from);
            seen.insert((tag_key(&tag.text), block.map_or(from, |block| block.from)))
                .then(|| IndexedTag {
                    tag: tag.text.clone(),
                    from: block.map_or(from, |block| block.content_from),
                    block_id: block.and_then(|block| block.id.clone()),
                    snippet: block.map_or_else(|| tag.text.clone(), |block| block.text.clone()),
                })
        })
        .collect();
    let tasks = crate::tasks::Analysis::read(snapshot)?
        .with_page("", |page| page.undated_tasks())
        .into_iter()
        .map(|(task, dates)| IndexedTask {
            key: task.block_key,
            id: task.id,
            from: utf16(task.block_from),
            raw: task.raw,
            text: task.text,
            state: task.state.as_str().into(),
            tags: task.tags,
            links: task.links,
            dates,
            completed: task.completed,
        })
        .collect();
    Some(PageIndex {
        blocks,
        links,
        tagged,
        front_tags: frontmatter_tags(text),
        tasks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use serde_json::{Value, json};

    fn rows(index: &PageIndex) -> Value {
        json!({
            "blocks": index.blocks.iter().map(|b| json!({"key":b.key,"id":b.id,"from":b.from,"to":b.to,"contentFrom":b.content_from,"contentTo":b.content_to,"subtreeTo":b.subtree_to,"depth":b.depth,"kind":b.kind,"parent":b.parent,"text":b.text})).collect::<Vec<_>>(),
            "links": index.links.iter().map(|l| json!({"kind":l.kind,"syntax":l.syntax,"target":l.target,"label":l.label,"media":l.media,"from":l.from,"to":l.to,"text":l.text})).collect::<Vec<_>>(),
            "tagged": index.tagged.iter().map(|t| json!({"tag":t.tag,"from":t.from,"blockId":t.block_id,"snippet":t.snippet})).collect::<Vec<_>>(),
            "frontTags": index.front_tags,
        })
    }

    #[gpui::test]
    async fn detached_analysis_matches_the_frozen_page_index_vectors(cx: &mut TestAppContext) {
        cx.update(|cx| crate::editor_host::init(cx).unwrap());
        let vectors: Vec<Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/markdown/page-index-vectors.json"
        ))
        .unwrap();
        let mut failures = Vec::new();
        for vector in &vectors {
            let source = JsString::from(vector["source"].as_str().unwrap());
            let work = cx.update(|cx| analyze(editor_text(&source), cx));
            let actual = rows(&cx.background_executor.spawn(work).await.unwrap());
            let expected = json!({
                "blocks": vector["blocks"], "links": vector["links"],
                "tagged": vector["tagged"], "frontTags": vector["frontTags"],
            });
            if actual != expected {
                failures.push(format!(
                    "{} source={}\nexpected={expected}\nactual={actual}",
                    vector["name"], vector["source"]
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {} page-index vectors differ from the reference parseBlocks:\n{}",
            failures.len(),
            vectors.len(),
            failures.join("\n\n")
        );
    }

    /// Saved indexes keep rows an older analyzer made until the version changes, so output that
    /// changes needs a new version.
    #[gpui::test]
    async fn changed_analysis_has_a_new_version(cx: &mut TestAppContext) {
        use sha2::{Digest as _, Sha256};
        cx.update(|cx| crate::editor_host::init(cx).unwrap());
        let vectors: Vec<Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/markdown/page-index-vectors.json"
        ))
        .unwrap();
        let mut digest = Sha256::new();
        for vector in &vectors {
            let source = JsString::from(vector["source"].as_str().unwrap());
            let work = cx.update(|cx| analyze(editor_text(&source), cx));
            let index = cx.background_executor.spawn(work).await.unwrap();
            digest.update(format!("{index:?}"));
        }
        let digest = format!("{:x}", digest.finalize())[..16].to_owned();
        assert_eq!(
            (ANALYZER_VERSION, vectors.len(), digest.as_str()),
            (7, 1280, "84802299252194ba"),
            "the analyzer answers differently: raise ANALYZER_VERSION, then record the new values \
             here. If only vectors were added, record them and keep the version"
        );
    }

    #[gpui::test]
    fn incrementally_edited_blocks_match_the_frozen_page_index_vectors(cx: &mut TestAppContext) {
        cx.update(|cx| crate::editor_host::init(cx).unwrap());
        let vectors: Vec<Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/markdown/page-index-vectors.json"
        ))
        .unwrap();
        let buffer = cx.update(|cx| crate::markdown::buffer("", cx));
        let mut previous = String::new();
        let mut failures = Vec::new();
        for vector in &vectors {
            let text = editor_text(&JsString::from(vector["source"].as_str().unwrap()));
            crate::page_analysis::tests::edit_to(&buffer, &previous, &text, cx);
            cx.executor().run_until_parked();
            let snapshot = cx.update(|cx| buffer.read(cx).snapshot());
            assert_eq!(snapshot.text(), text);
            let actual = rows(&index_snapshot(&snapshot, &text).unwrap());
            if actual["blocks"] != vector["blocks"] {
                failures.push(format!(
                    "{} after editing from {previous:?}\nexpected={}\nactual={}",
                    vector["name"], vector["blocks"], actual["blocks"]
                ));
            }
            previous = text;
        }
        assert!(
            failures.is_empty(),
            "{} of {} incrementally parsed pages differ from the reference parseBlocks:\n{}",
            failures.len(),
            vectors.len(),
            failures.join("\n\n")
        );
    }

    /// Parity row S03 as a law: after any run of small edits, the edited buffer indexes exactly
    /// as a fresh parse of its text does. The vector test above edits from one whole page to the
    /// next; this types and deletes inside one page, where an incremental parse reuses the most.
    #[gpui::test(iterations = 12)]
    async fn randomly_edited_pages_index_as_a_fresh_parse_does(
        cx: &mut TestAppContext,
        mut rng: rand::rngs::StdRng,
    ) {
        use rand::Rng as _;
        const PIECES: &[&str] = &[
            "- item ^b-1\n",
            "  - [ ] child #tag\n",
            "    - [x] done [[2026-01-02]]\n",
            "# Heading\n",
            "```rust\n",
            "```\n",
            "---\n",
            "tags: [a, b]\n",
            "> quote\n",
            "| a | b |\n",
            "{{tasks: #a}}\n",
            "1. one\n",
            "\n",
            "[[Page]] ",
            "((b-1)) ",
            "#a/b ",
            "`code` ",
            "text ",
            "اردو ",
            "🙂",
            "*",
            "_",
            "[",
            "](x)",
            "`",
            "  ",
            "\t",
        ];
        cx.update(|cx| crate::editor_host::init(cx).unwrap());
        // Every kind of row is on the page before the first edit, so the edits land among
        // nested blocks, tasks, tags, links, a fence, and front matter.
        let mut text = String::from(
            "---\ntags: [a]\n---\n# Plan\n- item ^b-1\n  - [ ] child #tag\n    - [x] done [[2026-01-02]]\n```rust\nfn main() {}\n```\n> quote ((b-1))\n",
        );
        let buffer = cx.update(|cx| crate::markdown::buffer(&text, cx));
        cx.executor().run_until_parked();
        let start = cx.update(|cx| buffer.read(cx).snapshot());
        let start = index_snapshot(&start, &text).unwrap();
        assert!(
            start.blocks.iter().any(|block| block.depth > 1)
                && !start.links.is_empty()
                && !start.tagged.is_empty()
                && !start.front_tags.is_empty()
                && !start.tasks.is_empty(),
            "the starting page lacks a kind of row: {start:?}"
        );
        let mut boundary = |text: &str, from: usize, to: usize| {
            let mut offset = rng.random_range(from..=to.min(text.len()));
            while !text.is_char_boundary(offset) {
                offset -= 1;
            }
            (
                offset,
                rng.random_range(0..PIECES.len()),
                rng.random_bool(0.3),
            )
        };
        for step in 0..40 {
            let (start, piece, delete) = boundary(&text, 0, usize::MAX);
            let end = if delete {
                boundary(&text, start, start + 12).0.max(start)
            } else {
                start
            };
            let piece = if end > start && piece % 2 == 0 {
                ""
            } else {
                PIECES[piece]
            };
            buffer.update(cx, |buffer, cx| {
                buffer.set_sync_parse_timeout(None);
                buffer.edit([(start..end, piece)], None, cx);
            });
            text.replace_range(start..end, piece);
            cx.executor().run_until_parked();
            let snapshot = cx.update(|cx| buffer.read(cx).snapshot());
            assert_eq!(snapshot.text(), text);
            let edited = index_snapshot(&snapshot, &text).unwrap();
            let work = cx.update(|cx| analyze(text.clone(), cx));
            let fresh = cx.background_executor.spawn(work).await.unwrap();
            assert_eq!(
                edited, fresh,
                "edit {step} ({start}..{end} -> {piece:?}) left the page {text:?} indexed unlike a fresh parse"
            );
        }
    }
}

/// The references and Markdown URL ranges a rename or move rewrites in `text`, from the editor's
/// own analysis, so links in code stay. Parsing happens in the returned future.
pub fn relocation_links(
    text: String,
    cx: &mut App,
) -> impl Future<
    Output = Option<(
        Vec<quire_core::markdown::Reference>,
        Vec<std::ops::Range<usize>>,
    )>,
> + Send
+ use<> {
    let snapshot = crate::markdown::detached_snapshot(&text, cx);
    async move { crate::page_analysis::analyze_links(&snapshot.await) }
}

/// Plans a bulk tag edit for one page using the editor's own tag recognition, so tags in code
/// and links stay. Parsing happens in the returned future.
pub fn edit_tags(
    text: String,
    retag: quire_core::tag_edits::Retag,
    cx: &mut App,
) -> impl Future<Output = Option<quire_core::tag_edits::PageTagEdit>> + Send + use<> {
    let snapshot = crate::markdown::detached_snapshot(&text, cx);
    async move {
        let inline = analyze_inline(&snapshot.await)?;
        quire_core::tag_edits::edit_page(&text, &inline.tags, &retag)
    }
}

#[cfg(test)]
mod tag_edit_tests {
    use super::*;
    use gpui::TestAppContext;
    use quire_core::tag_edits::{INVALID_NAME, NOTHING_CHOSEN, Retag, TagChange};

    async fn plan(
        pages: &[(&str, &str)],
        chosen: &[&str],
        rename: Option<&str>,
        cx: &mut TestAppContext,
    ) -> Vec<(String, String, Vec<TagChange>)> {
        let retag = Retag::new(chosen, rename).unwrap();
        let mut edits = Vec::new();
        for (path, text) in pages {
            let work = cx.update(|cx| edit_tags((*text).into(), retag.clone(), cx));
            if let Some(edit) = cx.background_executor.spawn(work).await {
                edits.push(((*path).to_owned(), edit.text, edit.changes));
            }
        }
        edits
    }

    fn texts(edits: Vec<(String, String, Vec<TagChange>)>) -> Vec<(String, String)> {
        edits
            .into_iter()
            .map(|(path, text, _)| (path, text))
            .collect()
    }

    #[gpui::test]
    async fn renames_nested_tags_and_merges_but_leaves_code_and_links(cx: &mut TestAppContext) {
        cx.update(|cx| crate::editor_host::init(cx).unwrap());
        let pages = [
            ("A.md", "- call #Area and #area/home\n- #areas stays\n"),
            (
                "B.md",
                "- `#area` in code and [[#area]] stay\n- #work too\n",
            ),
            ("C.md", "- nothing here\n"),
        ];
        assert_eq!(
            texts(plan(&pages, &["#area", "#work"], Some("#job"), cx).await),
            [
                (
                    "A.md".into(),
                    "- call #job and #job/home\n- #areas stays\n".into()
                ),
                (
                    "B.md".into(),
                    "- `#area` in code and [[#area]] stay\n- #job too\n".into()
                ),
            ]
        );
    }

    #[gpui::test]
    async fn deletes_only_chosen_tags_keeping_words_and_markers_apart(cx: &mut TestAppContext) {
        cx.update(|cx| crate::editor_host::init(cx).unwrap());
        let pages = [(
            "A.md",
            "- task #next\n- #next first\n- a #next b\n- #next\n- [ ] #next\n- #next/soon stays\n",
        )];
        assert_eq!(
            texts(plan(&pages, &["#next"], None, cx).await),
            [(
                "A.md".into(),
                "- task\n- first\n- a b\n- \n- [ ] \n- #next/soon stays\n".into()
            )]
        );
    }

    #[gpui::test]
    async fn rewrites_front_matter_tags_in_the_form_the_page_uses(cx: &mut TestAppContext) {
        cx.update(|cx| crate::editor_host::init(cx).unwrap());
        let pages = [
            ("Inline.md", "---\ntags: [project, area]\n---\n- text\n"),
            ("Plain.md", "---\ntags: project, area\n---\n"),
            (
                "List.md",
                "---\ntitle: List\ntags:\n  - project\n  - other\n---\n",
            ),
            ("Only.md", "---\ntags: [project]\n---\n"),
        ];
        assert_eq!(
            texts(plan(&pages, &["#project"], Some("work/project"), cx).await),
            [
                (
                    "Inline.md".into(),
                    "---\ntags: [work/project, area]\n---\n- text\n".into()
                ),
                (
                    "Plain.md".into(),
                    "---\ntags: work/project, area\n---\n".into()
                ),
                (
                    "List.md".into(),
                    "---\ntitle: List\ntags:\n  - work/project\n  - other\n---\n".into()
                ),
                ("Only.md".into(), "---\ntags: [work/project]\n---\n".into()),
            ]
        );
        assert_eq!(
            texts(plan(&pages[3..], &["#project"], None, cx).await),
            [("Only.md".into(), "---\ntags: []\n---\n".into())]
        );
    }

    #[gpui::test]
    async fn written_edits_keep_each_line_break_the_page_had(cx: &mut TestAppContext) {
        cx.update(|cx| crate::editor_host::init(cx).unwrap());
        let stored = "---\r\ntags:\r\n  - project\r\n---\r\n- #project here\n- tail\r\n";
        let (source, normalized) = quire_core::source_text::SourceText::prepare(stored.into());
        let retag = Retag::new(&["#project"], Some("work")).unwrap();
        let work = cx.update(|cx| edit_tags(normalized, retag, cx));
        let edit = cx.background_executor.spawn(work).await.unwrap();
        assert_eq!(
            &*source.apply(edit.edits).unwrap(),
            "---\r\ntags:\r\n  - work\r\n---\r\n- #work here\n- tail\r\n"
        );
    }

    #[gpui::test]
    async fn refuses_invalid_names_and_reports_each_change(cx: &mut TestAppContext) {
        cx.update(|cx| crate::editor_host::init(cx).unwrap());
        assert_eq!(
            Retag::new(&["#old"], Some("two words")).unwrap_err(),
            INVALID_NAME
        );
        assert_eq!(
            Retag::new(&[] as &[&str], None).unwrap_err(),
            NOTHING_CHOSEN
        );
        let edits = plan(
            &[("A.md", "- #old one\n"), ("B.md", "- #old two\n")],
            &["#old"],
            Some("new"),
            cx,
        )
        .await;
        let changes: Vec<_> = edits
            .into_iter()
            .flat_map(|(path, _, changes)| {
                changes
                    .into_iter()
                    .map(move |change| (path.clone(), change))
            })
            .collect();
        let expected = |path: &str| {
            (
                path.to_owned(),
                TagChange {
                    before: "#old".into(),
                    after: "#new".into(),
                },
            )
        };
        assert_eq!(changes, [expected("A.md"), expected("B.md")]);
    }
}

#[cfg(test)]
mod relocation_link_tests {
    use super::*;
    use gpui::TestAppContext;
    use serde_json::Value;
    use std::collections::BTreeSet;

    fn ranges(value: &Value) -> Vec<std::ops::Range<usize>> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| pair[0].as_u64().unwrap() as usize..pair[1].as_u64().unwrap() as usize)
            .collect()
    }

    /// The links a rename rewrites come from native analysis; they must be the ones the frozen
    /// planner saw through Lezer on every page of the relocation vectors.
    #[gpui::test]
    async fn native_links_match_the_relocation_vectors(cx: &mut TestAppContext) {
        cx.update(|cx| crate::editor_host::init(cx).unwrap());
        let vectors: Vec<Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/relocate-vectors.json"
        ))
        .unwrap();
        let mut seen = BTreeSet::new();
        let mut failures = Vec::new();
        for page in vectors
            .iter()
            .flat_map(|vector| vector["pages"].as_array().unwrap())
        {
            let text = page["text"].as_str().unwrap();
            if !seen.insert(text.to_owned()) {
                continue;
            }
            let work = cx.update(|cx| relocation_links(text.to_owned(), cx));
            let (references, urls) = cx.background_executor.spawn(work).await.unwrap();
            let expected = quire_core::markdown::references(text, &ranges(&page["codeRanges"]));
            if urls != ranges(&page["urls"]) || references != expected {
                failures.push(format!(
                    "{text:?}\n  urls {urls:?} expected {:?}\n  references {:?} expected {:?}",
                    ranges(&page["urls"]),
                    references
                        .iter()
                        .map(|reference| reference.range.clone())
                        .collect::<Vec<_>>(),
                    expected
                        .iter()
                        .map(|reference| reference.range.clone())
                        .collect::<Vec<_>>()
                ));
            }
        }
        assert!(seen.len() > 100);
        assert!(
            failures.is_empty(),
            "{} of {} pages differ from the frozen parse:\n{}",
            failures.len(),
            seen.len(),
            failures.join("\n")
        );
    }
}
