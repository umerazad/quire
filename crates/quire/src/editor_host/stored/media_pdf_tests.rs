use super::super::*;
use super::media_tests::{enter_write, open_with_attachments, serve};
use super::tests::{Notebook, draw, wait_until};
use crate::media::{KEPT_PAGES, PdfShows};
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
use quire_media::pdf::{Engine, testing::simple_pdf};

fn pdfs(
    editor: &Entity<editor::Editor>,
    cx: &mut TestAppContext,
) -> Vec<Entity<crate::media::PdfView>> {
    cx.update(|cx| crate::media::pdfs(editor.read(cx)))
}

fn wait_open(
    notebook: &Notebook,
    editor: &Entity<editor::Editor>,
    count: usize,
    cx: &mut TestAppContext,
) -> Vec<Entity<crate::media::PdfView>> {
    wait_until(cx, "the PDFs to open", |cx| {
        draw(notebook, cx);
        let views = pdfs(editor, cx);
        views.len() == count
            && views
                .iter()
                .all(|view| view.read_with(cx, |view, _| view.shows()) != PdfShows::Loading)
    });
    pdfs(editor, cx)
}

fn long_pdf() -> Vec<u8> {
    let pages: Vec<String> = (1..=30).map(|page| format!("Page {page} alpha")).collect();
    simple_pdf(&pages.iter().map(String::as_str).collect::<Vec<_>>())
}

#[gpui::test]
fn stored_pdfs_render_lazily_open_at_their_page_zoom_and_stay_bounded(cx: &mut TestAppContext) {
    serve(cx);
    let (notebook, _) = open_with_attachments(
        &[("paper.pdf", long_pdf())],
        |files| format!("- Notes\n- ![[{}#page=12]]\n", files[0]),
        cx,
    );
    let editor = enter_write(&notebook, cx);
    let view = wait_open(&notebook, &editor, 1, cx).remove(0);
    assert_eq!(
        view.read_with(cx, |view, _| view.shows()),
        PdfShows::Open {
            engine: Engine::Pdfium,
            pages: 30
        }
    );
    wait_until(cx, "page 12 to render", |cx| {
        draw(&notebook, cx);
        view.read_with(cx, |view, _| {
            view.rendered_pages().iter().any(|(page, _)| *page == 11)
        })
    });
    assert_eq!(
        view.read_with(cx, |view, _| view.top_page()),
        11,
        "#page=12"
    );
    let labels = cx.update(|cx| crate::media::header_labels(editor.read(cx)));
    assert!(
        labels.len() == 1 && labels[0].starts_with("PDF · ") && labels[0].ends_with(".pdf"),
        "{labels:?}"
    );
    let width = view.read_with(cx, |view, _| {
        view.rendered_pages()
            .into_iter()
            .find(|(page, _)| *page == 11)
            .unwrap()
            .1
    });

    view.update(cx, |view, cx| view.set_zoom(2., cx));
    wait_until(cx, "the zoomed page", |cx| {
        draw(&notebook, cx);
        // Each zoom rounds its own pixel width, so twice the width may be a pixel off.
        view.read_with(cx, |view, _| {
            view.rendered_pages()
                .iter()
                .any(|&(page, wide)| page == 11 && wide.abs_diff(width * 2) <= 1)
        })
    });
    assert_eq!(view.read_with(cx, |view, _| view.zoom()), 2.);

    for page in 0..30 {
        view.update(cx, |view, cx| view.scroll_to_page(page, cx));
        wait_until(cx, "each page to render", |cx| {
            draw(&notebook, cx);
            view.read_with(cx, |view, _| {
                view.rendered_pages()
                    .iter()
                    .any(|(rendered, _)| *rendered == page)
            })
        });
        let kept = view.read_with(cx, |view, _| view.rendered_pages().len());
        assert!(kept <= KEPT_PAGES, "{kept} pages kept after page {page}");
    }

    let images = view.read_with(cx, |view, _| view.rendered_images());
    assert!(!images.is_empty());
    let in_atlas = |cx: &mut TestAppContext| {
        notebook
            .window
            .update(cx, |_, window, _| {
                images
                    .iter()
                    .filter(|image| window.has_image_atlas_entry(image))
                    .count()
            })
            .unwrap()
    };
    assert!(in_atlas(cx) > 0, "shown pages are textures");
    drop(view);
    super::media_tests::toggle_mode(&notebook, cx);
    wait_until(cx, "Source view to release the page textures", |cx| {
        draw(&notebook, cx);
        in_atlas(cx) == 0
    });
}

#[gpui::test]
fn find_and_selection_read_the_stored_pdf_text(cx: &mut TestAppContext) {
    serve(cx);
    let (notebook, _) = open_with_attachments(
        &[("paper.pdf", long_pdf())],
        |files| format!("- ![[{}]]\n", files[0]),
        cx,
    );
    let editor = enter_write(&notebook, cx);
    let view = wait_open(&notebook, &editor, 1, cx).remove(0);
    wait_until(cx, "every page's text", |cx| {
        view.read_with(cx, |view, _| view.texts_read()) == 30
    });
    let find = view.read_with(cx, |view, _| view.find_editor());
    notebook
        .window
        .update(cx, |_, window, cx| {
            find.update(cx, |find, cx| find.set_text("page 2", window, cx))
        })
        .unwrap();
    draw(&notebook, cx);
    assert_eq!(
        view.read_with(cx, |view, _| view.matches()),
        (11, Some(0)),
        "Page 2 and Page 20 through 29"
    );
    assert_eq!(view.read_with(cx, |view, _| view.top_page()), 1);
    view.update(cx, |view, cx| view.next_match(true, cx));
    assert_eq!(view.read_with(cx, |view, _| view.matches()), (11, Some(1)));
    assert_eq!(view.read_with(cx, |view, _| view.top_page()), 19);
    view.update(cx, |view, cx| view.next_match(false, cx));
    view.update(cx, |view, cx| view.next_match(false, cx));
    assert_eq!(view.read_with(cx, |view, _| view.matches()), (11, Some(10)));
    assert_eq!(view.read_with(cx, |view, _| view.top_page()), 28);
    notebook
        .window
        .update(cx, |_, window, cx| window.focus(&find.focus_handle(cx), cx))
        .unwrap();
    draw(&notebook, cx);
    cx.simulate_keystrokes(notebook.window.into(), "enter");
    assert_eq!(
        view.read_with(cx, |view, _| view.matches()),
        (11, Some(0)),
        "Enter in the find field moves to the next match"
    );
    cx.simulate_keystrokes(notebook.window.into(), "shift-enter");
    assert_eq!(view.read_with(cx, |view, _| view.matches()), (11, Some(10)));
    assert_eq!(find.read_with(cx, |find, cx| find.text(cx)), "page 2");

    view.update(cx, |view, cx| view.scroll_to_page(0, cx));
    draw(&notebook, cx);
    draw(&notebook, cx);
    let (from, to) = view.read_with(cx, |view, _| {
        (
            view.char_center(0, 0).unwrap(),
            view.char_center(0, 3).unwrap(),
        )
    });
    let mut visual = VisualTestContext::from_window(notebook.window.into(), cx);
    visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    assert_eq!(
        view.read_with(cx, |view, _| view.selected_text()),
        Some("Page".into())
    );
    visual.dispatch_action(editor::actions::Copy);
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("Page".into())
    );
}

#[gpui::test]
fn a_mouse_drag_selects_across_pdf_pages_and_copies_with_a_break_between_them(
    cx: &mut TestAppContext,
) {
    serve(cx);
    let (notebook, _) = open_with_attachments(
        &[(
            "three.pdf",
            simple_pdf(&["First page", "Second page", "Third page"]),
        )],
        |files| format!("- ![[{}]]\n", files[0]),
        cx,
    );
    let editor = enter_write(&notebook, cx);
    // A narrow, tall window keeps all three pages on screen at the smallest zoom, now that the
    // page editor spans the whole pane.
    cx.simulate_window_resize(
        notebook.window.into(),
        gpui::size(gpui::px(900.), gpui::px(2000.)),
    );
    let view = wait_open(&notebook, &editor, 1, cx).remove(0);
    view.update(cx, |view, cx| view.set_zoom(0.5, cx));
    wait_until(cx, "every page's text laid out at 50%", |cx| {
        draw(&notebook, cx);
        view.read_with(cx, |view, _| {
            view.texts_read() == 3 && (0..3).all(|page| view.char_center(page, 0).is_some())
        })
    });
    let mut visual = VisualTestContext::from_window(notebook.window.into(), cx);
    let drag = |anchor: (usize, usize), to: (usize, usize), visual: &mut VisualTestContext| {
        let (from, to) = view.read_with(visual, |view, _| {
            (
                view.char_center(anchor.0, anchor.1).unwrap(),
                view.char_center(to.0, to.1).unwrap(),
            )
        });
        visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        let pressed = view.read_with(visual, |view, _| view.char_center(anchor.0, anchor.1));
        assert_eq!(
            pressed,
            Some(from),
            "the press moved the page under the pointer"
        );
        visual.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        visual.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        view.read_with(visual, |view, _| view.selected_text())
    };
    assert_eq!(
        drag((0, 0), (0, 4), &mut visual),
        Some("First".into()),
        "a press on the first page selects there"
    );
    assert_eq!(
        drag((2, 4), (0, 6), &mut visual),
        Some("page\nSecond page\nThird".into()),
        "dragging backwards from the third page's \"Third\" to the first page's \"page\""
    );
    assert_eq!(drag((1, 0), (1, 5), &mut visual), Some("Second".into()));
    visual.dispatch_action(editor::actions::Copy);
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("Second".into())
    );
}

#[gpui::test]
fn the_scroll_wheel_over_a_pdf_scrolls_its_pages_not_the_page_around_it(cx: &mut TestAppContext) {
    serve(cx);
    let (notebook, _) = open_with_attachments(
        &[("paper.pdf", long_pdf())],
        |files| format!("- ![[{}]]\n", files[0]),
        cx,
    );
    let editor = enter_write(&notebook, cx);
    let view = wait_open(&notebook, &editor, 1, cx).remove(0);
    wait_until(cx, "the first page's layout", |cx| {
        draw(&notebook, cx);
        view.read_with(cx, |view, _| {
            view.texts_read() > 0 && view.char_center(0, 0).is_some()
        })
    });
    let inside = view.read_with(cx, |view, _| view.char_center(0, 0).unwrap());
    let page_scroll =
        |cx: &mut TestAppContext| editor.update(cx, |editor, cx| editor.scroll_position(cx));
    let before = page_scroll(cx);
    let mut visual = VisualTestContext::from_window(notebook.window.into(), cx);
    visual.simulate_event(gpui::ScrollEvent {
        position: inside,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-3000.))),
        ..Default::default()
    });
    draw(&notebook, cx);
    assert!(
        view.read_with(cx, |view, _| view.top_page()) > 0,
        "the PDF moved on to later pages"
    );
    assert_eq!(page_scroll(cx), before, "the note itself stayed put");
}

#[gpui::test]
fn find_reads_the_text_of_a_pdf_hayro_renders(cx: &mut TestAppContext) {
    use base64::Engine as _;
    let data = base64::engine::general_purpose::STANDARD.encode(long_pdf());
    let (notebook, _) = open_with_attachments(
        &[],
        |_| format!("- ![Paper](data:application/pdf;base64,{data})\n"),
        cx,
    );
    let editor = enter_write(&notebook, cx);
    let view = wait_open(&notebook, &editor, 1, cx).remove(0);
    assert_eq!(
        view.read_with(cx, |view, _| view.shows()),
        PdfShows::Open {
            engine: Engine::Hayro,
            pages: 30
        }
    );
    wait_until(cx, "every page's text", |cx| {
        view.read_with(cx, |view, _| view.texts_read()) == 30
    });
    let find = view.read_with(cx, |view, _| view.find_editor());
    notebook
        .window
        .update(cx, |_, window, cx| {
            find.update(cx, |find, cx| find.set_text("page 2", window, cx))
        })
        .unwrap();
    draw(&notebook, cx);
    assert_eq!(view.read_with(cx, |view, _| view.matches()), (11, Some(0)));
    view.update(cx, |view, cx| view.next_match(true, cx));
    assert_eq!(view.read_with(cx, |view, _| view.top_page()), 19);
}

#[gpui::test]
fn remote_and_data_pdfs_render_with_hayro_and_missing_ones_say_what_to_do(cx: &mut TestAppContext) {
    use base64::Engine as _;
    serve(cx);
    let data = base64::engine::general_purpose::STANDARD.encode(simple_pdf(&["Embedded"]));
    let (notebook, _) = open_with_attachments(
        &[],
        |_| {
            format!(
                "- {{{{pdf: https://example.com/paper.pdf}}}}\n- ![Inline](data:application/pdf;base64,{data})\n- ![[attachments/none.pdf]]\n- {{{{pdf: https://example.com/gone.pdf}}}}\n"
            )
        },
        cx,
    );
    let editor = enter_write(&notebook, cx);
    let views = wait_open(&notebook, &editor, 4, cx);
    let shows: Vec<_> = views
        .iter()
        .map(|view| view.read_with(cx, |view, _| view.shows()))
        .collect();
    assert_eq!(
        shows[0],
        PdfShows::Open {
            engine: Engine::Hayro,
            pages: 2
        }
    );
    assert_eq!(
        shows[1],
        PdfShows::Open {
            engine: Engine::Hayro,
            pages: 1
        }
    );
    assert!(
        matches!(&shows[2], PdfShows::Placeholder(message) if message.contains("not available on this computer")),
        "{:?}",
        shows[2]
    );
    assert!(
        matches!(&shows[3], PdfShows::Placeholder(message) if message.contains("HTTP 404")),
        "{:?}",
        shows[3]
    );
    wait_until(cx, "the remote page", |cx| {
        draw(&notebook, cx);
        views[0].read_with(cx, |view, _| !view.rendered_pages().is_empty())
    });
    assert_eq!(
        cx.update(|cx| crate::media::header_labels(editor.read(cx))),
        [
            "PDF · paper.pdf",
            "PDF · Inline",
            "PDF · none.pdf",
            "PDF · gone.pdf"
        ]
    );
    views[0].update(cx, |view, cx| view.open_externally(cx));
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.com/paper.pdf")
    );
}
