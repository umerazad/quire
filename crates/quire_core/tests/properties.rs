//! Laws that hold for every input, checked on generated cases. The vector tests beside this file
//! replay what rt answered; these state what must be true whatever the answer is, so they also
//! cover inputs no vector holds.
//!
//! The seed is fixed, except in the gates' second test run, which starts from a new one and prints
//! it. A failure is a bug either way, not a flake. To look further, run with `PROPTEST_RNG_SEED=<number>` and `PROPTEST_CASES=<count>`; a failure prints the
//! smallest input that breaks the law, which belongs in an example test beside the fix.

use proptest::{
    collection::vec,
    option,
    prelude::*,
    sample::{select, subsequence},
    test_runner::RngSeed,
};
use quire_core::{
    json::{JsString, Json, ValueRef},
    markdown::{references, tags},
    source_text::{SourceEdit, SourceText},
    tag_edits::{Retag, edit_page, tag_key},
};
use std::sync::Arc;

fn config() -> ProptestConfig {
    let environment = ProptestConfig::default();
    let set = |name| std::env::var_os(name).is_some();
    ProptestConfig {
        cases: if set("PROPTEST_CASES") {
            environment.cases
        } else {
            2000
        },
        rng_seed: if set("PROPTEST_RNG_SEED") {
            environment.rng_seed
        } else {
            RngSeed::Fixed(1)
        },
        failure_persistence: None,
        ..environment
    }
}

/// The edits written into `text` one after another, without the code under test.
fn applied(text: &str, edits: &[SourceEdit<String>]) -> String {
    let mut output = String::new();
    let mut at = 0;
    for edit in edits {
        output.push_str(&text[at..edit.range.start]);
        output.push_str(&edit.replacement);
        at = edit.range.end;
    }
    output + &text[at..]
}

fn concat(pieces: Vec<&'static str>) -> String {
    pieces.concat()
}

/// A page of tags, words, list markers and line breaks, with front matter on some.
fn tagged_page() -> impl Strategy<Value = String> {
    let front = select(vec![
        "---\ntags: [a, b]\n---\n",
        "---\ntags: a, a/b, c\n---\n",
        "---\ntags: [Cafe\u{301}/x, b]\n---\n",
        "---\ntags:\n  - a\n  - \"#b\"\n---\n",
        "---\ntitle: Plan\n---\n",
    ]);
    // Tags and the blanks between them come up most, since edits meet where tags sit together.
    let piece = prop_oneof![
        6 => select(vec!["#a", "#b", "#a/b", "#A", "#b-1", "#\u{130}x/y", "#caf\u{e9}/x"]),
        6 => select(vec![" ", " ", "\t", "\n"]),
        3 => select(vec!["word", "x", "\u{e9}", "🙂", "#", ",", "[[Page]]", "((b-1))"]),
        1 => select(vec!["- ", "- [ ] ", "1. "]),
    ];
    (option::of(front), vec(piece, 0..16))
        .prop_map(|(front, body)| front.unwrap_or_default().to_owned() + &concat(body))
}

fn chosen_tags() -> impl Strategy<Value = Vec<&'static str>> {
    subsequence(
        vec!["#a", "#b", "#a/b", "#caf\u{e9}", "#\u{130}x", "#b-1", "#c"],
        1..=3,
    )
}

fn page_tags(text: &str) -> Vec<quire_core::markdown::TagToken> {
    tags(text, &[], &references(text, &[]))
}

/// Stored text with every line-break style, mixed.
fn stored_text() -> impl Strategy<Value = String> {
    vec(
        select(vec!["a", "b", "\u{e9}", "🙂", " ", "\n", "\r\n", "\r"]),
        0..20,
    )
    .prop_map(concat)
}

/// Stored text with ordered, non-overlapping edits of its normalized form.
fn stored_text_and_edits() -> impl Strategy<Value = (String, Vec<SourceEdit<String>>)> {
    stored_text().prop_flat_map(|original| {
        let (_, normalized) = SourceText::prepare(original.clone());
        let cuts: Vec<usize> = normalized
            .char_indices()
            .map(|(index, _)| index)
            .chain([normalized.len()])
            .collect();
        let replacement = select(vec!["", "x", "\n", "y\nz", "\u{e9}", "\n\n"]);
        (
            Just(original),
            vec((select(cuts), replacement), 0..8).prop_map(|mut points| {
                points.sort_by_key(|(cut, _)| *cut);
                points
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|[start, end]| SourceEdit {
                        range: start.0..end.0,
                        replacement: start.1.to_owned(),
                    })
                    .collect()
            }),
        )
    })
}

fn utf16_units() -> impl Strategy<Value = Vec<u16>> {
    let unit = prop_oneof![
        select(vec![
            0x22u16, 0x5c, 0x2f, 0x0, 0x1f, 0x7f, 0xd800, 0xdbff, 0xdc00, 0xdfff, 0xfffd, 0x2028
        ]),
        any::<u16>(),
    ];
    vec(unit, 0..8)
}

/// Whether two JSON values hold the same data: numbers by value, strings by UTF-16 unit.
fn same(a: ValueRef<'_>, b: ValueRef<'_>) -> bool {
    if let (Some(a), Some(b)) = (a.elements(), b.elements()) {
        return a.len() == b.len() && a.zip(b).all(|(a, b)| same(a, b));
    }
    if let (Some(a), Some(b)) = (a.members(), b.members()) {
        return a.len() == b.len()
            && a.zip(b)
                .all(|((a_key, a), (b_key, b))| a_key == b_key && same(a, b));
    }
    a.is_null() && b.is_null()
        || a.as_bool().is_some() && a.as_bool() == b.as_bool()
        || a.as_f64().is_some() && a.as_f64() == b.as_f64()
        || a.as_js_string().is_some() && a.as_js_string() == b.as_js_string()
}

/// A JSON string literal that spells every unit as a `\u` escape.
fn escaped(units: &[u16]) -> String {
    let body: String = units.iter().map(|unit| format!("\\u{unit:04x}")).collect();
    format!("\"{body}\"")
}

fn json_text() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        select(vec!["null", "true", "false", "0", "-0", "1e21", "1e-7"]).prop_map(str::to_owned),
        any::<f64>()
            .prop_filter("JSON has no NaN or infinity", |number| number.is_finite())
            .prop_map(|number| format!("{number:?}")),
        any::<i64>().prop_map(|number| number.to_string()),
        utf16_units().prop_map(|units| escaped(&units)),
    ];
    leaf.prop_recursive(4, 48, 6, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..6).prop_map(|items| format!("[ {} ]", items.join(" , "))),
            vec((utf16_units(), inner), 0..6).prop_map(|members| {
                let members: Vec<String> = members
                    .iter()
                    .map(|(key, value)| format!("{}: {value}", escaped(key)))
                    .collect();
                format!("{{{}}}", members.join(","))
            }),
        ]
    })
}

proptest! {
    #![proptest_config(config())]

    /// `PageTagEdit::edits` promises ordered, non-overlapping edits, `text` is those edits
    /// written into the page, and `SourceText::apply`, which every caller writes them through,
    /// accepts them on a page stored with any line break and stores a page that reads as `text`.
    #[test]
    fn tag_edits_are_ordered_apart_and_rewrite_the_page(
        text in tagged_page(),
        chosen in chosen_tags(),
        rename in option::of(select(vec!["x", "a", "a/b", "work/home", "\u{e9}"])),
        line_break in select(vec!["\n", "\r\n", "\r"]),
    ) {
        let retag = Retag::new(&chosen, rename).unwrap();
        let Some(edit) = edit_page(&text, &page_tags(&text), &retag) else {
            return Ok(());
        };
        for pair in edit.edits.windows(2) {
            prop_assert!(
                pair[0].range.end <= pair[1].range.start,
                "edits {:?} and {:?} overlap",
                pair[0],
                pair[1]
            );
        }
        prop_assert_eq!(&edit.text, &applied(&text, &edit.edits));
        let (source, opened) = SourceText::prepare(text.replace('\n', line_break));
        prop_assert_eq!(&opened, &text);
        let stored = source.apply(edit.edits.clone());
        prop_assert!(stored.is_ok(), "{:?} refused {:?}", stored, edit.edits);
        let (_, read_back) = SourceText::prepare(stored.unwrap().to_string());
        prop_assert_eq!(&read_back, &edit.text);
    }

    /// Deleting tags leaves none of them in the page, and renaming leaves no tag under a chosen
    /// name. The pieces stand apart here: in `#a#a` only the first is a tag, and deleting it
    /// makes the second one.
    #[test]
    fn a_retagged_page_holds_no_chosen_tag(
        text in tagged_page().prop_map(|text| text.replace('#', " #")),
        chosen in chosen_tags(),
        rename in option::of(select(vec!["x", "work/home", "\u{e9}"])),
    ) {
        let retag = Retag::new(&chosen, rename).unwrap();
        let Some(edit) = edit_page(&text, &page_tags(&text), &retag) else {
            return Ok(());
        };
        let left: Vec<String> = page_tags(&edit.text)
            .into_iter()
            .map(|token| token.text)
            .filter(|tag| retag.change(tag).is_some())
            .collect();
        prop_assert!(left.is_empty(), "{left:?} left in {:?}", edit.text);
    }

    /// A renamed tag is the new name followed by whatever followed the chosen parent, in any
    /// letter case and Unicode normalization of the tag.
    #[test]
    fn a_rename_keeps_exactly_the_nested_part(
        parent in select(vec!["a", "Caf\u{e9}", "Cafe\u{301}", "\u{130}x", "STRASSE", "a/b"]),
        spelling in 0..3usize,
        nested in select(vec!["", "/x", "/Home/y", "/\u{e9}"]),
        rename in select(vec!["x", "work/home", "\u{e9}"]),
    ) {
        use unicode_normalization::UnicodeNormalization;
        let tag = match spelling {
            0 => parent.to_owned(),
            1 => parent.nfd().collect(),
            _ => parent.to_uppercase(),
        } + nested;
        let retag = Retag::new(&[parent], Some(rename)).unwrap();
        prop_assume!(tag_key(&tag).starts_with(&tag_key(parent)));
        let renamed = retag.change(&tag).flatten();
        prop_assert_eq!(
            renamed.as_deref().map(tag_key),
            Some(tag_key(rename) + &tag_key(nested)),
            "{:?} renamed to {:?}",
            tag,
            renamed
        );
    }

    /// Editing stored text commutes with normalizing its line breaks: the stored result reads,
    /// in the editor, as the same edits made to the editor's text.
    #[test]
    fn stored_edits_read_back_as_the_editor_edits((original, edits) in stored_text_and_edits()) {
        let (source, normalized) = SourceText::prepare(original);
        let stored = source.apply(edits.clone()).unwrap();
        let (_, read_back) = SourceText::prepare(stored.to_string());
        prop_assert_eq!(read_back, applied(&normalized, &edits));
    }

    /// Edits that change nothing return the stored text itself, whatever its line breaks.
    #[test]
    fn edits_that_change_nothing_keep_the_stored_bytes((original, edits) in stored_text_and_edits()) {
        let (source, normalized) = SourceText::prepare(original);
        let same: Vec<_> = edits
            .into_iter()
            .map(|edit| SourceEdit { replacement: normalized[edit.range.clone()].to_owned(), range: edit.range })
            .collect();
        prop_assert!(Arc::ptr_eq(&source.apply(same).unwrap(), &source.original()));
    }

    /// A string keeps every UTF-16 unit, paired or not, through `JsString` and through JSON.
    #[test]
    fn strings_keep_every_utf16_unit(units in utf16_units()) {
        let string = JsString::from_utf16(&units);
        prop_assert_eq!(&string.utf16_units().collect::<Vec<_>>(), &units);
        for text in [escaped(&units), string.to_json()] {
            let parsed = Json::parse(text.as_bytes()).unwrap();
            prop_assert_eq!(parsed.root().as_js_string(), Some(&string), "{}", text);
        }
    }

    /// Canonical JSON holds the value that was read, and is a fixed point: reading it and
    /// writing it again changes no byte.
    #[test]
    fn canonical_json_keeps_the_value_and_reads_back_to_itself(text in json_text()) {
        let value = Json::parse(text.as_bytes()).unwrap();
        let canonical = value.canonical().unwrap();
        let read_back = Json::parse(canonical.as_bytes()).unwrap();
        prop_assert!(same(value.root(), read_back.root()), "{} became {}", text, canonical);
        prop_assert_eq!(read_back.canonical().unwrap(), canonical);
    }
}
