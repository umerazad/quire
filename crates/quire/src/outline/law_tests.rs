//! Laws of editing in Write that hold on every page, checked on random ones. They name no past
//! bug: typed text lands where the caret showed, structural commands lose no words and no block
//! IDs, one undo takes back one command, and Vim's `.` repeats exactly one insert.

use super::tests::{displayed, keys, state, write_view};
use super::*;
use gpui::{AppContext as _, TestAppContext, WindowHandle};
use rand::{Rng as _, rngs::StdRng, seq::IndexedRandom as _};
use std::collections::BTreeMap;

const MOD: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

/// Pages checked per seed. Setting the app up costs more than a page, so each seed checks several.
const PAGES: usize = 3;

const MARKERS: &[&str] = &["- ", "- ", "- [ ] ", "- [x] ", "1. ", "* "];
const PIECES: &[&str] = &[
    "alpha",
    "bravo 🙂",
    "#next",
    "#[[Roam tag]]",
    "[[Page]]",
    "[site](https://example.com)",
    "**bold**",
    "`code`",
    "اردو",
    "https://example.com/bare",
    "~~gone~~",
];

/// A page of list items as Quire writes them: children line up with their parent's text, and
/// numbered runs count from one. Most items have a hidden ID, and between them they hold every
/// inline syntax Write draws. Words are numbered so each is unique.
fn random_page(rng: &mut StdRng) -> String {
    // The indent and, in a numbered run, the last number at each open level.
    let mut levels: Vec<(usize, usize)> = Vec::new();
    let mut child_indent = 0;
    let mut page = String::new();
    for line in 0..rng.random_range(3..9) {
        let depth = rng.random_range(0..=levels.len());
        levels.truncate(depth + 1);
        if depth == levels.len() {
            levels.push((child_indent, 0));
        }
        let (indent, number) = &mut levels[depth];
        let marker = *MARKERS.choose(rng).unwrap();
        let marker = if marker == "1. " {
            *number += 1;
            format!("{number}. ")
        } else {
            *number = 0;
            marker.to_owned()
        };
        child_indent = *indent + if *number > 0 { marker.len() } else { 2 };
        page.push_str(&" ".repeat(*indent));
        page.push_str(&marker);
        page.push_str(&format!("word{line}"));
        for _ in 0..rng.random_range(0..3) {
            page.push(' ');
            page.push_str(PIECES.choose(rng).unwrap());
        }
        if rng.random_bool(0.7) {
            page.push_str(&format!(" ^id{line}"));
        }
        page.push('\n');
    }
    if rng.random_bool(0.2) {
        page.pop();
    }
    page
}

fn random_view(vim: bool, cx: &mut TestAppContext, rng: &mut StdRng) -> WindowHandle<Editor> {
    let page = random_page(rng);
    view_of(page, vim, cx, rng)
}

fn view_of(
    page: String,
    vim: bool,
    cx: &mut TestAppContext,
    rng: &mut StdRng,
) -> WindowHandle<Editor> {
    let mut at = rng.random_range(0..=page.len());
    while !page.is_char_boundary(at) {
        at -= 1;
    }
    let mut marked = page;
    marked.insert(at, '|');
    let window = write_view(&marked, vim, cx);
    // Placing a caret clamps it to visible text; a key press settles it as a person would.
    keys(window, "right", cx);
    window
}

fn wander(window: WindowHandle<Editor>, cx: &mut TestAppContext, rng: &mut StdRng) {
    for _ in 0..rng.random_range(0..4) {
        let key = ["left", "right", "up", "down", "home", "end"]
            .choose(rng)
            .unwrap();
        keys(window, key, cx);
    }
}

/// The page without the caret mark.
fn page(window: WindowHandle<Editor>, cx: &mut TestAppContext) -> String {
    state(window, cx).replacen('|', "", 1)
}

/// Ends the undo step, as a pause in typing does.
fn pause(window: WindowHandle<Editor>, cx: &mut TestAppContext) {
    window
        .update(cx, |editor, _, cx| {
            editor
                .buffer()
                .update(cx, |buffer, cx| buffer.finalize_last_transaction(cx))
        })
        .unwrap();
}

fn words(text: &str) -> BTreeMap<String, usize> {
    let mut words = BTreeMap::new();
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().any(char::is_alphabetic) && *word != "x")
    {
        *words.entry(word.to_owned()).or_default() += 1;
    }
    words
}

fn ids(text: &str) -> Vec<&str> {
    let mut ids: Vec<&str> = text
        .lines()
        .filter_map(|line| line.rsplit_once(" ^").map(|(_, id)| id.trim_end()))
        .collect();
    ids.sort_unstable();
    ids
}

/// Each block's depth, in page order. Panics when a line that starts with a list marker is not an
/// item of its own but text of the one above, or when a numbered run does not count from one.
/// A list after a paragraph may continue an earlier one, so it may start from any number.
fn outline(window: WindowHandle<Editor>, context: &str, cx: &mut TestAppContext) -> Vec<usize> {
    cx.run_until_parked();
    let (text, blocks) = window
        .update(cx, |editor, _, cx| {
            let buffer = editor.buffer().read(cx).as_singleton().unwrap();
            let snapshot = buffer.read(cx).snapshot();
            let blocks = crate::markdown_blocks::current_blocks(&snapshot).unwrap();
            (snapshot.text(), blocks)
        })
        .unwrap();
    // What is left of "**bold**" can be a marker after a marker, an item inside an item.
    let marked: usize = text
        .lines()
        .map(|line| {
            let mut rest = line.trim_start();
            std::iter::from_fn(|| {
                let mark = model::list_mark(rest)?;
                rest = &rest[mark.len()..];
                let ends = rest.is_empty() || rest.starts_with(' ');
                rest = rest.trim_start();
                ends.then_some(())
            })
            .count()
        })
        .sum();
    assert_eq!(
        blocks.iter().filter(|block| block.kind == "list").count(),
        marked,
        "an item became text of the one above: {context}"
    );
    let mut last = BTreeMap::new();
    let mut continues = true;
    for item in &blocks {
        if item.kind != "list" {
            continues |= item.parent.is_none();
            last.remove(&item.parent);
            continue;
        }
        let mark = model::list_mark(text[item.from..].trim_start()).unwrap();
        match mark[..mark.len() - 1].parse::<usize>() {
            Ok(number) => {
                let before = last.insert(&item.parent, number);
                assert!(
                    before.is_none() && item.parent.is_none() && continues
                        || number == before.unwrap_or(0) + 1,
                    "a numbered run skips: {context}"
                );
            }
            Err(_) => {
                last.remove(&item.parent);
            }
        }
        continues &= item.parent.is_some();
    }
    blocks.iter().map(|block| block.depth).collect()
}

/// Letters and spaces typed one at a time end up, in order, exactly where the caret was, and
/// the caret ends after them.
#[gpui::test(iterations = 6)]
fn typed_text_lands_where_the_caret_shows(cx: &mut TestAppContext, mut rng: StdRng) {
    for _ in 0..PAGES {
        let window = random_view(false, cx, &mut rng);
        for step in 0..6 {
            wander(window, cx, &mut rng);
            let before = state(window, cx);
            let at = before.find('|').unwrap();
            let typed = ["zz", "z z", "z  z z", " z", "z "]
                .choose(&mut rng)
                .unwrap();
            // Spaces before an item's text belong to its marker, where they would show nowhere and
            // move the text out of line with the item's children.
            let line = before[..at].rsplit('\n').next().unwrap();
            let at_text_start =
                !line.trim().is_empty() && line.ends_with(' ') && words(line).is_empty();
            let kept = if at_text_start {
                typed.trim_start()
            } else {
                typed
            };
            let nesting = outline(window, &before, cx);
            for key in typed.chars() {
                keys(window, if key == ' ' { "space" } else { "z" }, cx);
            }
            let wanted = format!("{}{kept}{}", &before[..at], &before[at..]);
            assert_eq!(
                state(window, cx),
                wanted,
                "step {step}: typed {typed:?} into {before:?}"
            );
            if !line.trim().is_empty() {
                let after = outline(window, &wanted, cx);
                assert_eq!(
                    after, nesting,
                    "typing {typed:?} changed the nesting of {before:?}"
                );
            }
        }
    }
}

/// Deleting a word inside an item changes no item's nesting.
#[gpui::test(iterations = 6)]
fn deleting_a_word_keeps_the_nesting(cx: &mut TestAppContext, mut rng: StdRng) {
    for _ in 0..PAGES {
        let window = random_view(false, cx, &mut rng);
        for step in 0..6 {
            wander(window, cx, &mut rng);
            let before = state(window, cx);
            let line = before[..before.find('|').unwrap()]
                .rsplit('\n')
                .next()
                .unwrap();
            if words(line).is_empty() {
                continue;
            }
            let nesting = outline(window, &before, cx);
            if rng.random_bool(0.5) {
                keys(window, &format!("{MOD}-backspace"), cx);
            } else {
                let delete = editor::actions::DeleteToPreviousWordStart::default();
                cx.dispatch_action(window.into(), delete);
            }
            let after = state(window, cx);
            let context = format!("step {step}: {before:?} became {after:?}");
            // What is left of "**bold**" can be a marker of its own, which does nest.
            let line = after[..after.find('|').unwrap()]
                .rsplit('\n')
                .next()
                .unwrap();
            if model::list_mark(line.trim_start()).is_some_and(|mark| {
                model::list_mark(line.trim_start()[mark.len()..].trim_start()).is_some()
            }) {
                break;
            }
            assert_eq!(outline(window, &context, cx), nesting, "{context}");
        }
    }
}

/// A command that moves, nests, splits, joins, or restyles blocks keeps every word and every
/// block ID once, and one undo restores the page.
#[gpui::test(iterations = 6)]
fn structural_commands_lose_nothing_and_undo_in_one_step(cx: &mut TestAppContext, mut rng: StdRng) {
    for _ in 0..PAGES {
        let window = random_view(false, cx, &mut rng);
        let commands = [
            "enter".to_owned(),
            "tab".to_owned(),
            "shift-tab".to_owned(),
            "alt-up".to_owned(),
            "alt-down".to_owned(),
            format!("{MOD}-shift-7"),
            format!("{MOD}-shift-8"),
        ];
        for step in 0..8 {
            wander(window, cx, &mut rng);
            let before = page(window, cx);
            let split = state(window, cx).replacen('|', " ", 1);
            let command = commands.choose(&mut rng).unwrap();
            pause(window, cx);
            keys(window, command, cx);
            let after = page(window, cx);
            let context = format!("step {step}: {command} on\n{before}gave\n{after}");
            // Splitting a word makes two of it, wherever the caret stood.
            let kept = if command == "enter" {
                words(&split)
            } else {
                words(&before)
            };
            assert_eq!(words(&after), kept, "{context}");
            assert_eq!(ids(&after), ids(&before), "{context}");
            outline(window, &context, cx);
            if after != before {
                keys(window, &format!("{MOD}-z"), cx);
                let undone = page(window, cx);
                assert_eq!(undone, before, "undoing {context}");
                keys(window, &format!("{MOD}-shift-z"), cx);
                let redone = page(window, cx);
                assert_eq!(redone, after, "redoing {context}");
            }
        }
    }
}

/// One undo gives back the page exactly, even one whose numbers count the way someone typed them.
#[gpui::test(iterations = 6)]
fn undo_gives_back_a_page_numbered_by_hand(cx: &mut TestAppContext, mut rng: StdRng) {
    for _ in 0..PAGES {
        let page: String = random_page(&mut rng)
            .split_inclusive('\n')
            .map(|line| {
                let text = line.trim_start();
                match model::list_mark(text) {
                    Some(mark) if mark.len() > 1 => {
                        let indent = &line[..line.len() - text.len()];
                        format!(
                            "{indent}{}{}",
                            ["1.", "4."].choose(&mut rng).unwrap(),
                            &text[mark.len()..]
                        )
                    }
                    _ => line.to_owned(),
                }
            })
            .collect();
        let window = view_of(page, false, cx, &mut rng);
        for _ in 0..4 {
            wander(window, cx, &mut rng);
            let before = self::page(window, cx);
            let keyed = ["z", "enter", "tab", "alt-down", "backspace", "delete"]
                .choose(&mut rng)
                .unwrap();
            pause(window, cx);
            keys(window, keyed, cx);
            let after = self::page(window, cx);
            if after != before {
                keys(window, &format!("{MOD}-z"), cx);
                assert_eq!(
                    self::page(window, cx),
                    before,
                    "undoing {keyed}, which gave {after:?}"
                );
            }
        }
    }
}

/// `o`, a word, and `.` add the word on two new lines, once each, and Vim's yank and put copies
/// a whole line without sharing its ID.
#[gpui::test(iterations = 3)]
fn vim_repeats_and_puts_whole_blocks_once(cx: &mut TestAppContext, mut rng: StdRng) {
    for _ in 0..PAGES {
        let window = random_view(true, cx, &mut rng);
        wander(window, cx, &mut rng);
        let before = page(window, cx);
        keys(window, "o z o z o escape", cx);
        keys(window, ".", cx);
        let after = page(window, cx);
        assert_eq!(
            after.matches("zozo").count(),
            2,
            "{before:?} became {after:?}"
        );
        assert_eq!(
            after.split('\n').count(),
            before.split('\n').count() + 2,
            "{before:?} became {after:?}"
        );
        keys(window, "y y p", cx);
        let copied = page(window, cx);
        assert_eq!(
            copied.split('\n').count(),
            after.split('\n').count() + 1,
            "{after:?} became {copied:?}"
        );
        let mut unique = ids(&copied);
        unique.dedup();
        assert_eq!(
            unique,
            ids(&copied),
            "a copied line took its original's ID: {copied:?}"
        );
        assert!(
            !displayed(window, cx).contains(" ^id"),
            "an ID shows: {copied:?}"
        );
    }
}

/// The caret never stops in a nested item's hidden indent, where typing would change its nesting.
/// Typing over what a selection key selected on a line keeps the block's hidden ID and collapsed
/// children, which the selection never showed.
#[gpui::test(iterations = 6)]
fn typing_over_a_selection_on_a_line_keeps_its_id(cx: &mut TestAppContext, mut rng: StdRng) {
    let selects: &[&str] = if cfg!(target_os = "macos") {
        &[
            "cmd-shift-right",
            "cmd-shift-left",
            "shift-right",
            "shift-left",
        ]
    } else {
        &["shift-end", "shift-home", "shift-right", "shift-left"]
    };
    for _ in 0..PAGES {
        let window = random_view(false, cx, &mut rng);
        for _ in 0..4 {
            // Drops what the last step selected.
            keys(window, "left", cx);
            wander(window, cx, &mut rng);
            if rng.random_bool(0.3) {
                cx.dispatch_action(window.into(), FoldBlock);
                cx.run_until_parked();
            }
            let before = page(window, cx);
            // A line without a marker belongs to the block above, whose ID is then plain text.
            if before
                .lines()
                .any(|line| model::list_mark(line.trim_start()).is_none())
            {
                break;
            }
            let from = state(window, cx);
            let select = selects.choose(&mut rng).unwrap();
            let caret_line = |cx: &mut TestAppContext| {
                let state = state(window, cx);
                state[..state.find('|').unwrap()].matches('\n').count()
            };
            let line = caret_line(cx);
            keys(window, select, cx);
            let over = selected(window, cx);
            if caret_line(cx) != line {
                continue;
            }
            keys(window, "z", cx);
            let after = page(window, cx);
            assert_eq!(
                (ids(&after), after.matches('\n').count()),
                (ids(&before), before.matches('\n').count()),
                "{select} from {from:?} selected {over}, and typing over it left {after:?}"
            );
        }
    }
}

/// What the newest selection holds, and where.
fn selected(window: WindowHandle<Editor>, cx: &mut TestAppContext) -> String {
    window
        .update(cx, |editor, _, cx| {
            let display = editor.display_snapshot(cx);
            let range = editor
                .selections
                .newest::<editor::MultiBufferOffset>(&display)
                .range();
            let text = display.buffer_snapshot().text_for_range(range.clone());
            format!("{:?} at {range:?}", text.collect::<String>())
        })
        .unwrap()
}

/// A selection from a task's checkbox to its text end leaves the hidden ID, as one from the text does.
#[gpui::test]
fn typing_over_a_task_from_its_checkbox_keeps_its_id(cx: &mut TestAppContext) {
    for (task, select, typed) in [
        ("- [x]| word ^id\n", "shift-end", "- [x]z| ^id\n"),
        ("- [x] word| ^id\n", "shift-home", "- z| ^id\n"),
        ("- [x] word **bold**| ^id\n", "shift-home", "- z| ^id\n"),
    ] {
        let window = write_view(task, false, cx);
        keys(window, select, cx);
        keys(window, "z", cx);
        assert_eq!(state(window, cx), typed, "{select} in {task:?}");
    }
}

/// A task command with several carets does what it does at each of them alone, as one undo step.
#[gpui::test(iterations = 6)]
fn task_commands_act_at_every_caret(cx: &mut TestAppContext, mut rng: StdRng) {
    let place =
        |window: WindowHandle<Editor>, carets: &[usize], cx: &mut TestAppContext| {
            window
                .update(cx, |editor, window, cx| {
                    editor.change_selections(Default::default(), window, cx, |selections| {
                        selections.select_ranges(carets.iter().map(|at| {
                            editor::MultiBufferOffset(*at)..editor::MultiBufferOffset(*at)
                        }))
                    })
                })
                .unwrap();
            cx.run_until_parked();
        };
    let act = |window: WindowHandle<Editor>, action: &dyn gpui::Action, cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.dispatch_action(action.boxed_clone(), cx)
        })
        .unwrap();
        cx.run_until_parked();
    };
    for _ in 0..PAGES {
        let before = random_page(&mut rng);
        let starts: Vec<usize> = before
            .match_indices("word")
            .map(|(start, _)| start + 1)
            .collect();
        let count = rng.random_range(2..=starts.len().min(4));
        let mut carets: Vec<usize> = (0..count)
            .map(|_| *starts.choose(&mut rng).unwrap())
            .collect();
        carets.sort_unstable();
        carets.dedup();
        let actions: [Box<dyn gpui::Action>; 3] = [
            Box::new(crate::tasks::ToggleTask),
            Box::new(crate::tasks::CycleTask),
            Box::new(crate::tasks::DueTomorrow),
        ];
        let action = actions.choose(&mut rng).unwrap();
        let one_by_one = view_of(before.clone(), false, cx, &mut rng);
        // From the last caret up, so a change moves none of the places still to come.
        for caret in carets.iter().rev() {
            place(one_by_one, &[*caret], cx);
            act(one_by_one, action.as_ref(), cx);
        }
        let expected = page(one_by_one, cx);
        let together = view_of(before.clone(), false, cx, &mut rng);
        place(together, &carets, cx);
        act(together, action.as_ref(), cx);
        let text = |window: WindowHandle<Editor>, cx: &mut TestAppContext| {
            window.update(cx, |editor, _, cx| editor.text(cx)).unwrap()
        };
        let name = action.name();
        assert_eq!(
            text(together, cx),
            expected,
            "{name} at {carets:?} of\n{before}"
        );
        if expected != before {
            keys(together, &format!("{MOD}-z"), cx);
            assert_eq!(
                text(together, cx),
                before,
                "one undo of {name} at {carets:?}"
            );
        }
    }
}

#[gpui::test]
fn a_caret_moving_onto_a_nested_item_skips_its_indent(cx: &mut TestAppContext) {
    let window = write_view("- a\n  - b\n    - word ^id\nz|\n", false, cx);
    keys(window, "up z", cx);
    assert_eq!(state(window, cx), "- a\n  - b\n    - z|word ^id\nz\n");
}

/// A block that ends the page in a character of several bytes still has lines to move.
#[gpui::test]
fn an_item_ending_the_page_in_an_emoji_indents(cx: &mut TestAppContext) {
    let window = write_view("- a\n- |b 🙂", false, cx);
    keys(window, "tab", cx);
    assert_eq!(state(window, cx), "- a\n  - |b 🙂");
    keys(window, "shift-tab", cx);
    assert_eq!(state(window, cx), "- a\n- |b 🙂");
}

/// Enter then Tab starts a child under every kind of item, wherever the item stands, with nothing
/// typed in it yet.
#[gpui::test]
fn a_new_empty_item_nests_whatever_its_marker(cx: &mut TestAppContext) {
    for marker in MARKERS {
        for (above, below) in [
            ("", ""),
            ("- a\n", ""),
            ("", "\n- c\n"),
            ("- a\n", "\n- c\n"),
        ] {
            let page = format!("{above}{marker}b|{below}");
            let window = write_view(&page, false, cx);
            let mut wanted = outline(window, &page, cx);
            keys(window, "enter tab z", cx);
            let after = state(window, cx);
            wanted.insert(above.matches('\n').count() + 1, 1);
            assert_eq!(
                outline(window, &after, cx),
                wanted,
                "{page:?} became {after:?}"
            );
        }
    }
}

/// Copying lines and pasting them on their page adds their words and shares none of their IDs.
#[gpui::test(iterations = 6)]
fn a_pasted_copy_shares_no_id(cx: &mut TestAppContext, mut rng: StdRng) {
    for _ in 0..PAGES {
        let vim = rng.random_bool(0.5);
        let window = random_view(vim, cx, &mut rng);
        wander(window, cx, &mut rng);
        let before = page(window, cx);
        let copy = if vim {
            "y y p".to_owned()
        } else {
            format!("home shift-down shift-down {MOD}-c right {MOD}-v")
        };
        keys(window, &copy, cx);
        cx.run_until_parked();
        let after = page(window, cx);
        let mut unique = ids(&after);
        unique.dedup();
        assert_eq!(
            unique,
            ids(&after),
            "a copy took an ID: {before:?} became {after:?}"
        );
        assert!(
            ids(&before).iter().all(|id| unique.contains(id)),
            "an ID was lost: {before:?} became {after:?}"
        );
    }
}

/// The bugs these laws found on their first runs, each as the shortest page and keys that showed it.
#[gpui::test]
fn bugs_the_laws_found_stay_fixed(cx: &mut TestAppContext) {
    let undo = format!("x {MOD}-z");
    let clear = format!("{MOD}-backspace z");
    let cut = format!("home shift-down {MOD}-x");
    let move_up = format!("home shift-down {MOD}-x up home {MOD}-v");
    for (page, pressed, wanted) in [
        // Undo renumbered the page it brought back.
        ("1. a\n1. b|\n", undo.as_str(), "1. a\n1. b|\n"),
        // An item moved out to the top level kept its number.
        (
            "- a\n  1. b\n  2. c|\n",
            "shift-tab",
            "- a\n  1. b\n1. c|\n",
        ),
        // The run an item left behind kept counting from it.
        (
            "1. a\n   1. b|\n   2. c\n",
            "shift-tab",
            "1. a\n   1. c\n2. b|\n",
        ),
        // The first of two numbered items moved down left "2." under a bullet, which is its text.
        (
            "- a\n  1. b|\n  2. c ^id\n",
            "alt-down",
            "- a\n  1. c ^id\n  2. b|\n",
        ),
        // An empty numbered item under a bullet became the bullet's text, and so did the next one.
        ("- a\n  1. |b ^id\n", "enter", "- a\n\n  1. \n  2. |b ^id\n"),
        (
            "- a\n  1. b|\n  2. c\n",
            "backspace",
            "- a\n\n  1. |\n  2. c\n",
        ),
        (
            "- a\n  1. b|\n  2. c\n",
            "backspace z",
            "- a\n  1. z|\n  2. c\n",
        ),
        // A space before the text widened the marker and un-nested the children.
        ("- |b\n  - c\n", "space z", "- z|b\n  - c\n"),
        ("- a| ^id\n  - b\n", clear.as_str(), "- z| ^id\n  - b\n"),
        // In inline code, Enter gave the ID to the new item and Tab made the item a code block.
        ("- a `b`| ^id\n", "enter", "- a `b` ^id\n- |\n"),
        ("- a\n- b `c|`\n", "tab", "- a\n  - b `c|`\n"),
        ("- `a|`\n", "tab", "- `a|`\n"),
        // Cutting an item's text up to the next one's took the next one's marker, and cutting partway
        // into the next one left it without any.
        ("- a\n- b| ^b\n- c ^c\n", cut.as_str(), "- a\n- |c ^c\n"),
        ("- a\n- b| ^b\n  - c ^c\n", cut.as_str(), "- a\n  - |c ^c\n"),
        (
            "- a\n  - bb| ^b\n- ccc ^c\n",
            cut.as_str(),
            "- a\n  - |c ^c\n",
        ),
        // Pasting items at the start of a block's text gave its ID to the first of them.
        (
            "- a ^a\n- b|\n- c ^c\n",
            move_up.as_str(),
            "- b\n- |a ^a\n- c ^c\n",
        ),
        // An item indented further than it needs was not seen as numbered.
        ("1. a\n    3. b|\n", "x", "1. a\n   1. bx|\n"),
    ] {
        let window = write_view(page, false, cx);
        keys(window, pressed, cx);
        assert_eq!(state(window, cx), wanted, "{pressed} on {page:?}");
    }
}
