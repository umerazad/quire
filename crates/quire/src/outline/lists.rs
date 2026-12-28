//! Numbered list markers: converting a list between bullets and numbers, and renumbering the
//! numbered runs an edit touched.

use super::model::{self, Edit, block_mark, list_mark, normalize};
use crate::markdown_blocks::Block;
use std::{collections::BTreeMap, ops::Range};

pub const NO_LIST: &str =
    "There is no list here. Place the cursor in a list item, or select list items, to number them.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Bullet,
    Numbered,
}

/// The items a numbering command applies to: with a cursor, the item's run of sibling items;
/// with a selection, every item it touches.
fn target_items(blocks: &[Block], from: usize, to: usize) -> Vec<&Block> {
    if from != to {
        return blocks
            .iter()
            .filter(|block| block.kind == "list" && block.from < to && block.content_to > from)
            .collect();
    }
    let Some(item) = blocks
        .iter()
        .find(|block| block.kind == "list" && block.from <= from && from <= block.content_to)
    else {
        return Vec::new();
    };
    let siblings: Vec<_> = blocks
        .iter()
        .filter(|block| block.parent == item.parent)
        .collect();
    let index = siblings
        .iter()
        .position(|block| block.key == item.key)
        .unwrap_or_default();
    let start = siblings[..index]
        .iter()
        .rposition(|block| block.kind != "list")
        .map_or(0, |position| position + 1);
    let end = siblings[index..]
        .iter()
        .position(|block| block.kind != "list")
        .map_or(siblings.len(), |position| index + position);
    siblings[start..end].to_vec()
}

/// Numbers the list items, or turns them back into bullets when they are all numbered already.
/// An explicit style converts without toggling.
pub fn numbered_list_changes(
    text: &str,
    blocks: &[Block],
    from: usize,
    to: usize,
    style: Option<Style>,
) -> Option<Vec<Edit>> {
    let items = target_items(blocks, from, to);
    if items.is_empty() {
        return None;
    }
    let to_bullets = match style {
        Some(style) => style == Style::Bullet,
        None => items
            .iter()
            .all(|item| text[item.from..].starts_with(|c: char| c.is_ascii_digit())),
    };
    let mut counters = BTreeMap::<&str, usize>::new();
    let entries = items
        .into_iter()
        .map(|item| {
            let count = counters
                .entry(item.parent.as_deref().unwrap_or(""))
                .and_modify(|count| *count += 1)
                .or_insert(1);
            let mark = if to_bullets {
                "- ".to_owned()
            } else {
                format!("{count}. ")
            };
            (item, mark)
        })
        .collect::<Vec<_>>();
    Some(marker_changes(text, &entries))
}

/// Gives each item a new marker; its child lines move by the change in marker width, so they
/// stay nested under the new marker.
pub(super) fn marker_changes(text: &str, entries: &[(&Block, String)]) -> Vec<Edit> {
    let mut shifts = BTreeMap::<usize, isize>::new();
    let mut edits = Vec::new();
    for (item, mark) in entries {
        let shift = mark.len() as isize - (item.content_from - item.from) as isize;
        edits.push((item.from..item.content_from, mark.clone()));
        if shift == 0 {
            continue;
        }
        let mut line = text[item.from..]
            .find('\n')
            .map(|index| item.from + index + 1);
        while let Some(start) = line.filter(|start| *start < item.subtree_to) {
            *shifts.entry(start).or_default() += shift;
            line = text[start..].find('\n').map(|index| start + index + 1);
        }
    }
    for (line, shift) in shifts {
        let end = text[line..]
            .find('\n')
            .map_or(text.len(), |index| line + index);
        let content = &text[line..end];
        if content.trim().is_empty() || shift == 0 {
            continue;
        }
        let spaces = content.bytes().take_while(|c| *c == b' ').count();
        edits.push(if shift > 0 {
            (line..line, " ".repeat(shift as usize))
        } else {
            (line..line + spaces.min(shift.unsigned_abs()), String::new())
        });
    }
    normalize(edits)
}

/// The edit that makes the first line near `touched` with a list marker an item again. Right after
/// the text of an item of another kind, Markdown reads an empty item, or a numbered one that does
/// not start from 1, as more of that text, which would hand its hidden ID to the item above. An
/// empty item needs a blank line above it and any other the number 1. `literal` reports code, whose lines are not items.
pub fn unread_item(
    text: &str,
    blocks: &[Block],
    touched: &[Range<usize>],
    literal: impl Fn(usize) -> bool,
) -> Option<Edit> {
    let near = |start: usize, end: usize| {
        touched.iter().any(|range| {
            range.start <= end && start <= model::line_end(text, range.end).saturating_add(1)
        })
    };
    let mut start = 0;
    for line in text.split('\n') {
        let end = start + line.len();
        let rest = line.trim_start_matches([' ', '\t']);
        let at = end - rest.len();
        if near(start, end)
            && let Some(mark) = list_mark(rest)
            && (rest.len() == mark.len() || rest[mark.len()..].starts_with(' '))
            && blocks.iter().any(|block| {
                block.kind == "list" && block.content_from < at && at < block.content_to
            })
            && !blocks
                .iter()
                .any(|block| block.from <= at && at < block.content_from)
            && !literal(at)
        {
            let number = &mark[..mark.len() - 1];
            return if rest[mark.len()..].trim().is_empty() {
                Some((start..start, "\n".to_owned()))
            } else {
                (!number.is_empty() && number != "1")
                    .then(|| (at..at + number.len(), "1".to_owned()))
            };
        }
        start = end + 1;
    }
    None
}

/// Whether the line holding `position` is a list marker with nothing after it.
pub fn is_empty_item(text: &str, position: usize) -> bool {
    let line = &text[model::line_start(text, position)..model::line_end(text, position)];
    list_mark(line.trim()).is_some_and(|mark| mark.len() == line.trim().len())
}

/// The edit that takes out the blank line `unread_item` put above an empty item, once `touched`
/// has given the item its first text. The rest of the run follows such an item, which tells it from
/// a list someone set apart.
pub fn rejoined_item(text: &str, touched: &[Range<usize>]) -> Option<Edit> {
    let item = |line: usize| {
        let rest = text[line..model::line_end(text, line)].trim_start_matches([' ', '\t']);
        list_mark(rest).filter(|mark| rest[mark.len()..].starts_with(' '))
    };
    touched.iter().find_map(|range| {
        let line = model::line_start(text, range.start);
        let above = model::line_start(text, line.checked_sub(1)?);
        let over = model::line_start(text, above.checked_sub(1)?);
        let end = model::line_end(text, line);
        let mark = item(line)?;
        let blank = |text: &str| text.trim().is_empty();
        let typed = blank(text.get(text[line..].find(mark)? + line + mark.len()..range.start)?)
            && range.end == end
            && !blank(&text[range.clone()]);
        (typed
            && blank(&text[above..line])
            && item(over).is_some()
            && end < text.len()
            && item(end + 1).is_some())
        .then(|| (above..line, String::new()))
    })
}

fn numbered_marker<'a>(text: &'a str, block: &Block) -> Option<&'a str> {
    if block.kind != "list" {
        return None;
    }
    block_mark(text, block).filter(|mark| mark.starts_with(|c: char| c.is_ascii_digit()))
}

/// Renumbers the runs of numbered sibling items that `touched` reports as edited. A nested run
/// starts at 1, and so does one right after a bullet; any other top-level run keeps its first
/// number, since a list may continue after a paragraph. Runs nobody edited keep their numbers, such as a deliberate "1. 1. 1." list.
pub fn renumber_changes(
    text: &str,
    blocks: &[Block],
    touched: impl Fn(usize, usize) -> bool,
) -> Vec<Edit> {
    let mut runs: Vec<Vec<&Block>> = Vec::new();
    let mut open = BTreeMap::<&str, usize>::new();
    let mut after_item = BTreeMap::<&str, bool>::new();
    let mut follows_item = Vec::new();
    for block in blocks {
        let parent = block.parent.as_deref().unwrap_or("");
        let after_item = after_item
            .insert(parent, block.kind == "list")
            .unwrap_or(false);
        if numbered_marker(text, block).is_none() {
            open.remove(parent);
            continue;
        }
        let run = *open.entry(parent).or_insert_with(|| {
            runs.push(Vec::new());
            follows_item.push(after_item);
            runs.len() - 1
        });
        runs[run].push(block);
    }
    let mut entries = Vec::new();
    for (run, follows_item) in runs.into_iter().zip(follows_item) {
        let (Some(first), Some(last)) = (run.first(), run.last()) else {
            continue;
        };
        if !touched(first.from, last.subtree_to) {
            continue;
        }
        let start = if first.parent.is_some() || follows_item {
            1
        } else {
            numbered_marker(text, first)
                .and_then(|mark| mark[..mark.len() - 1].parse::<u64>().ok())
                .unwrap_or(1)
        };
        for (index, item) in run.into_iter().enumerate() {
            let marker = &text[item.from..item.content_from];
            let Some(mark) = numbered_marker(text, item) else {
                continue;
            };
            let next = format!(
                "{}{} ",
                start.saturating_add(index as u64),
                &mark[mark.len() - 1..]
            );
            if marker != next {
                entries.push((item, next));
            }
        }
    }
    marker_changes(text, &entries)
}
