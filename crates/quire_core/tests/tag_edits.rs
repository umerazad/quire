use quire_core::{
    markdown::{references, tags},
    tag_edits::{PAGE_LIMIT, Retag, check_page_count, edit_page},
};

#[test]
fn renames_move_nested_tags_but_deletes_take_only_the_chosen_ones() {
    let rename = Retag::new(&["#Area"], Some(" #work ")).unwrap();
    assert_eq!(rename.change("#area"), Some(Some("work".into())));
    assert_eq!(rename.change("#AREA/Home"), Some(Some("work/Home".into())));
    assert_eq!(rename.change("#areas"), None);
    assert!(rename.touches("area/home") && !rename.touches("areas"));

    let delete = Retag::new(&["#area"], None).unwrap();
    assert_eq!(delete.change("#Area"), Some(None));
    assert_eq!(delete.change("#area/home"), None);
    assert!(delete.touches("area") && !delete.touches("area/home"));
}

#[test]
fn the_longest_chosen_parent_wins() {
    let retag = Retag::new(&["#a", "#a/b"], Some("x")).unwrap();
    assert_eq!(retag.change("#a/b/c"), Some(Some("x/c".into())));
    assert_eq!(retag.change("#a/c"), Some(Some("x/c".into())));
}

#[test]
fn a_rename_keeps_the_nested_part_however_the_tag_is_spelled() {
    // Decomposed, the tag is one unit longer than its key; the dotted capital is one shorter.
    let retag = Retag::new(&["#caf\u{e9}", "#\u{130}x"], Some("x")).unwrap();
    assert_eq!(retag.change("#Cafe\u{301}"), Some(Some("x".into())));
    assert_eq!(
        retag.change("#Cafe\u{301}/Home"),
        Some(Some("x/Home".into()))
    );
    assert_eq!(retag.change("#\u{130}x/y"), Some(Some("x/y".into())));
}

#[test]
fn deleted_tags_side_by_side_share_the_space_between_them() {
    for (text, chosen, expected) in [
        ("- x #a #b", &["#a", "#b"][..], "- x "),
        ("#a #a", &["#a"], ""),
        ("- [ ] #a #b\nnext", &["#a", "#b"], "- [ ] \nnext"),
        ("x #a #b y", &["#a", "#b"], "x y"),
        ("#a #b.", &["#a", "#b"], "."),
        ("#a #b #a", &["#a", "#b"], ""),
    ] {
        let tokens = tags(text, &[], &references(text, &[]));
        let edit = edit_page(text, &tokens, &Retag::new(chosen, None).unwrap()).unwrap();
        assert_eq!(edit.text, expected, "{text:?}");
        assert!(
            edit.edits
                .windows(2)
                .all(|pair| pair[0].range.end <= pair[1].range.start),
            "{:?}",
            edit.edits
        );
    }
}

#[test]
fn more_than_the_page_limit_is_refused_with_the_count() {
    assert!(check_page_count(PAGE_LIMIT).is_ok());
    let error = check_page_count(PAGE_LIMIT + 1).unwrap_err();
    assert!(
        error.starts_with("This changes 1001 pages; at most 1000"),
        "{error}"
    );
}
