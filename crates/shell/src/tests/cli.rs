//! Разбор командной строки: `PageSource`, режимы дампа, `--screenshot`,
//! `--print-to-pdf`, `--trace-nav`, переопределение вьюпорта.

use super::*;

#[test]
fn page_source_from_arg_url() {
    assert!(matches!(
        PageSource::from_arg(Some("https://example.com")),
        PageSource::Url { url: ref u, .. } if u == "https://example.com"
    ));
    assert!(matches!(
        PageSource::from_arg(Some("http://localhost:8080")),
        PageSource::Url { .. }
    ));
}

/// BUG-1636: a `data:` argument is a URL, not a path (`os error 123`).
#[test]
fn page_source_from_arg_data_url_is_url_not_path() {
    for arg in ["data:text/html,<p>hi</p>", "DATA:text/html;base64,PHA+aGk8L3A+"] {
        assert!(
            matches!(PageSource::from_arg(Some(arg)), PageSource::Url { url: ref u, .. } if u == arg),
            "{arg}"
        );
        assert!(
            matches!(
                page_source_for_automation_url(arg),
                PageSource::Url { url: ref u, .. } if u == arg
            ),
            "automation: {arg}"
        );
    }
    // A relative file whose name merely starts like the scheme stays a path.
    assert!(matches!(PageSource::from_arg(Some("dat.html")), PageSource::File(_)));
    assert!(matches!(PageSource::from_arg(Some("data")), PageSource::File(_)));
}

#[test]
fn page_source_from_arg_file() {
    let s = PageSource::from_arg(Some("samples/page.html"));
    match s {
        PageSource::File(p) => assert_eq!(p, PathBuf::from("samples/page.html")),
        _ => panic!("expected File"),
    }
}

#[test]
fn page_source_from_arg_none_is_empty() {
    assert!(matches!(PageSource::from_arg(None), PageSource::Empty));
}

// ---- BUG-651: `file://` CLI arg must strip the scheme like
// `page_source_for_automation_url` does, not hand the whole URL to `PathBuf`. ----

#[test]
fn page_source_from_arg_file_url_strips_scheme() {
    let s = PageSource::from_arg(Some("file:///D:/RustProjects/lumen-browser/samples/page.html"));
    match s {
        PageSource::File(p) => {
            assert_eq!(p, PathBuf::from("D:/RustProjects/lumen-browser/samples/page.html"))
        }
        _ => panic!("expected File"),
    }
}

#[test]
fn page_source_from_arg_file_url_posix_style() {
    let s = PageSource::from_arg(Some("file:///abs/path/page.html"));
    match s {
        PageSource::File(p) => assert_eq!(p, PathBuf::from("/abs/path/page.html")),
        _ => panic!("expected File"),
    }
}

#[test]
fn page_source_describe() {
    assert_eq!(PageSource::Empty.describe(), "(пустая вкладка)");
    assert_eq!(
        PageSource::url("https://x.test").describe(),
        "https://x.test",
    );
    assert_eq!(
        PageSource::File(PathBuf::from("a.html")).describe(),
        "a.html",
    );
}

#[test]
fn page_source_about_blank_from_arg() {
    assert!(matches!(
        PageSource::from_arg(Some("about:blank")),
        PageSource::AboutBlank
    ));
}

#[test]
fn page_source_about_blank_url_str() {
    assert_eq!(PageSource::AboutBlank.url_str(), Some("about:blank"));
}

#[test]
fn page_source_about_blank_describe() {
    assert_eq!(PageSource::AboutBlank.describe(), "about:blank");
}

#[test]
fn collect_link_hrefs_multiple() {
    let doc = lumen_html_parser::parse(
        r#"<html><head>
                <link rel="stylesheet" href="a.css">
                <link rel="stylesheet" href="b.css">
            </head><body></body></html>"#,
    );
    let mut hrefs = Vec::new();
    collect_link_hrefs(&doc, doc.root(), &mut hrefs, &screen_media_context(Size::new(1024.0, 720.0), false));
    let only_hrefs: Vec<&str> = hrefs.iter().map(|(_, h, _, _)| h.as_str()).collect();
    assert_eq!(only_hrefs, vec!["a.css", "b.css"]);
}

#[test]
fn dump_kind_from_flag_recognised() {
    assert_eq!(DumpKind::from_flag("--dump-source"), Some(DumpKind::Source));
    assert_eq!(DumpKind::from_flag("--dump-layout"), Some(DumpKind::Layout));
    assert_eq!(
        DumpKind::from_flag("--dump-display-list"),
        Some(DumpKind::DisplayList),
    );
}

#[test]
fn dump_kind_from_flag_unknown() {
    assert_eq!(DumpKind::from_flag("--dump"), None);
    assert_eq!(DumpKind::from_flag("--dump-html"), None);
    assert_eq!(DumpKind::from_flag("samples/page.html"), None);
    assert_eq!(DumpKind::from_flag(""), None);
}

#[test]
fn should_restore_session_empty_source_no_automation() {
    assert!(should_restore_session(&PageSource::Empty, false));
}

#[test]
fn should_restore_session_skipped_in_automation_mode() {
    assert!(!should_restore_session(&PageSource::Empty, true));
}

#[test]
fn should_restore_session_skipped_for_explicit_source() {
    assert!(!should_restore_session(&PageSource::AboutBlank, false));
    assert!(!should_restore_session(&PageSource::AboutBlank, true));
}

#[test]
fn parse_cli_no_args_is_empty_window() {
    assert!(matches!(
        parse_cli(&args(&[])),
        Ok(CliMode::OpenWindow(PageSource::Empty))
    ));
}

#[test]
fn parse_cli_single_target_is_window() {
    let cli = parse_cli(&args(&["samples/page.html"])).expect("ok");
    match cli {
        CliMode::OpenWindow(PageSource::File(p)) => {
            assert_eq!(p, PathBuf::from("samples/page.html"));
        }
        _ => panic!("expected OpenWindow(File)"),
    }
}

#[test]
fn parse_cli_single_url_is_window() {
    let cli = parse_cli(&args(&["https://example.com"])).expect("ok");
    assert!(matches!(
        cli,
        CliMode::OpenWindow(PageSource::Url { url: ref u, .. }) if u == "https://example.com"
    ));
}

#[test]
fn parse_cli_dump_layout() {
    let cli = parse_cli(&args(&["--dump-layout", "samples/page.html"])).expect("ok");
    match cli {
        CliMode::Dump {
            source: PageSource::File(p),
            kind: DumpKind::Layout,
        } => assert_eq!(p, PathBuf::from("samples/page.html")),
        _ => panic!("expected Dump Layout File"),
    }
}

#[test]
fn parse_cli_dump_source_with_url() {
    let cli = parse_cli(&args(&["--dump-source", "https://example.com"])).expect("ok");
    assert!(matches!(
        cli,
        CliMode::Dump {
            source: PageSource::Url { url: ref u, .. },
            kind: DumpKind::Source,
        } if u == "https://example.com"
    ));
}

#[test]
fn parse_cli_dump_display_list() {
    let cli = parse_cli(&args(&["--dump-display-list", "a.html"])).expect("ok");
    assert!(matches!(
        cli,
        CliMode::Dump {
            kind: DumpKind::DisplayList,
            ..
        }
    ));
}

#[test]
fn parse_cli_dump_flag_without_target_errors() {
    // --dump-X в одиночку — нет цели для прогона pipeline-а.
    let err = parse_cli(&args(&["--dump-layout"])).unwrap_err();
    assert!(err.contains("требует"), "got: {err}");
}

#[test]
fn parse_cli_unknown_flag_alone_errors() {
    let err = parse_cli(&args(&["--unknown"])).unwrap_err();
    assert!(err.contains("неизвестный"), "got: {err}");
}

#[test]
fn parse_cli_two_args_first_is_target_errors() {
    // `lumen a.html b.html` — мы не знаем что делать; явная ошибка лучше,
    // чем «открыть первый, проигнорировать второй».
    let err = parse_cli(&args(&["a.html", "b.html"])).unwrap_err();
    assert!(err.contains("неизвестный"), "got: {err}");
}

#[test]
fn parse_cli_dump_flag_then_flag_errors() {
    // `lumen --dump-layout --dump-source` — оба флаг, target нет.
    let err =
        parse_cli(&args(&["--dump-layout", "--dump-source"])).unwrap_err();
    assert!(err.contains("ожидался"), "got: {err}");
}

#[test]
fn parse_cli_too_many_args_errors() {
    let err = parse_cli(&args(&["--dump-layout", "a.html", "b.html"])).unwrap_err();
    assert!(err.contains("много"), "got: {err}");
}

// ── extract_print_to_pdf ─────────────────────────────────────────────────

#[test]
fn extract_print_to_pdf_basic() {
    let (output, rest) = extract_print_to_pdf(&args(&["--print-to-pdf", "out.pdf", "page.html"]));
    assert_eq!(output.as_deref(), Some(std::path::Path::new("out.pdf")));
    assert_eq!(rest, args(&["page.html"]));
}

#[test]
fn extract_print_to_pdf_no_flag() {
    let (output, rest) = extract_print_to_pdf(&args(&["page.html"]));
    assert!(output.is_none());
    assert_eq!(rest, args(&["page.html"]));
}

#[test]
fn extract_print_to_pdf_with_url_source() {
    let (output, rest) = extract_print_to_pdf(&args(&["--print-to-pdf", "result.pdf", "https://example.com"]));
    assert_eq!(output.as_deref(), Some(std::path::Path::new("result.pdf")));
    assert_eq!(rest, args(&["https://example.com"]));
}

#[test]
fn extract_print_to_pdf_combined_with_other_flags() {
    // --print-to-pdf coexists with other pre-extracted flags.
    let (output, rest) = extract_print_to_pdf(&args(&["--print-to-pdf", "a.pdf", "b.html"]));
    assert!(output.is_some());
    assert_eq!(rest, args(&["b.html"]));
}

// ── extract_screenshot ───────────────────────────────────────────────────

#[test]
fn extract_screenshot_basic() {
    let (output, rest) = extract_screenshot(&args(&["--screenshot", "out.png", "page.html"]));
    assert_eq!(output.as_deref(), Some(std::path::Path::new("out.png")));
    assert_eq!(rest, args(&["page.html"]));
}

#[test]
fn extract_screenshot_no_flag() {
    let (output, rest) = extract_screenshot(&args(&["page.html"]));
    assert!(output.is_none());
    assert_eq!(rest, args(&["page.html"]));
}

#[test]
fn extract_screenshot_with_url_source() {
    let (output, rest) =
        extract_screenshot(&args(&["--screenshot", "shot.png", "https://example.com"]));
    assert_eq!(output.as_deref(), Some(std::path::Path::new("shot.png")));
    assert_eq!(rest, args(&["https://example.com"]));
}

#[test]
fn extract_screenshot_only_first_flag_consumed() {
    // A second --screenshot stays in the rest args (only the first is taken).
    let (output, rest) =
        extract_screenshot(&args(&["--screenshot", "a.png", "--screenshot", "b.png"]));
    assert_eq!(output.as_deref(), Some(std::path::Path::new("a.png")));
    assert_eq!(rest, args(&["--screenshot", "b.png"]));
}

// ── extract_trace_nav (PERF-1) ───────────────────────────────────────────

#[test]
fn extract_trace_nav_basic() {
    let (output, rest) = extract_trace_nav(&args(&["--trace-nav", "out.json", "page.html"]));
    assert_eq!(output.as_deref(), Some(std::path::Path::new("out.json")));
    assert_eq!(rest, args(&["page.html"]));
}

#[test]
fn extract_trace_nav_no_flag() {
    let (output, rest) = extract_trace_nav(&args(&["page.html"]));
    assert!(output.is_none());
    assert_eq!(rest, args(&["page.html"]));
}

#[test]
fn extract_trace_nav_with_url_source() {
    let (output, rest) =
        extract_trace_nav(&args(&["--trace-nav", "t.json", "https://example.com"]));
    assert_eq!(output.as_deref(), Some(std::path::Path::new("t.json")));
    assert_eq!(rest, args(&["https://example.com"]));
}

// ── BUG-1821: режимы с позиционным источником не совмещаются ──────────────

#[test]
fn mode_mix_dump_flag_left_in_rest_is_error() {
    // Сломанная форма из карточки: после extract_trace_nav позиционный/флаг
    // dump-режима оставался в rest и становился «источником» trace-nav.
    for rest in [
        vec!["--dump-layout", "https://example.com"],
        vec!["--dump-tls", "example.com"],
    ] {
        let rest = args(&rest);
        assert!(
            mode_mix_error(false, false, true, &rest).is_some(),
            "{rest:?}"
        );
    }
}

#[test]
fn mode_mix_two_output_flags_is_error() {
    // Один позиционный на двоих — второй режим молча игнорировался диспетчем.
    assert!(mode_mix_error(false, true, true, &args(&["https://example.com"])).is_some());
}

#[test]
fn mode_mix_single_mode_passes() {
    assert!(mode_mix_error(false, false, false, &args(&["--dump-layout", "a.html"])).is_none());
    assert!(mode_mix_error(false, false, true, &args(&["https://example.com"])).is_none());
    assert!(mode_mix_error(true, false, false, &args(&["out.pdf", "a.html"])).is_none());
}

#[test]
fn extract_viewport_override_basic() {
    let (size, rest) = extract_viewport_override(&args(&["--viewport", "1024x720", "page.html"]));
    assert_eq!(size, Some((1024.0, 720.0)));
    assert_eq!(rest, args(&["page.html"]));
}

#[test]
fn extract_viewport_override_no_flag() {
    let (size, rest) = extract_viewport_override(&args(&["page.html"]));
    assert!(size.is_none());
    assert_eq!(rest, args(&["page.html"]));
}

#[test]
fn extract_viewport_override_malformed_kept_in_rest() {
    let (size, rest) = extract_viewport_override(&args(&["--viewport", "bogus", "page.html"]));
    assert!(size.is_none());
    assert_eq!(rest, args(&["--viewport", "bogus", "page.html"]));
}

#[test]
fn extract_viewport_override_missing_value_kept_in_rest() {
    let (size, rest) = extract_viewport_override(&args(&["--viewport"]));
    assert!(size.is_none());
    assert_eq!(rest, args(&["--viewport"]));
}

#[test]
fn extract_viewport_override_only_first_flag_consumed() {
    let (size, rest) =
        extract_viewport_override(&args(&["--viewport", "800x600", "--viewport", "1x1"]));
    assert_eq!(size, Some((800.0, 600.0)));
    assert_eq!(rest, args(&["--viewport", "1x1"]));
}

#[test]
fn encode_images_as_pdf_empty() {
    let pdf = encode_images_as_pdf(&[], 100, 100);
    // Non-empty: at minimum the %PDF header.
    assert!(pdf.starts_with(b"%PDF-"));
}

#[test]
fn encode_images_as_pdf_single_page() {
    let img = lumen_image::Image {
        width: 2,
        height: 2,
        format: lumen_image::PixelFormat::Rgba8,
        data: vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255],
        icc_profile: None,
        vector_source: None,
    };
    let pdf = encode_images_as_pdf(&[img], 2, 2);
    assert!(pdf.starts_with(b"%PDF-"));
    // PDF objects contain binary + ASCII text — search raw bytes for key strings.
    let contains = |needle: &[u8]| pdf.windows(needle.len()).any(|w| w == needle);
    assert!(contains(b"/Page") || contains(b"/MediaBox"),
        "expected /Page or /MediaBox in PDF output (len={})", pdf.len());
}

// ── Scroll-state helpers ─────────────────────────────────────────────────

#[test]
fn clamp_scroll_inside_range() {
    assert_eq!(clamp_scroll(50.0, 100.0), 50.0);
    assert_eq!(clamp_scroll(0.0, 100.0), 0.0);
    assert_eq!(clamp_scroll(100.0, 100.0), 100.0);
}

#[test]
fn clamp_scroll_clamps_negative_to_zero() {
    assert_eq!(clamp_scroll(-5.0, 100.0), 0.0);
    assert_eq!(clamp_scroll(f32::NEG_INFINITY, 100.0), 0.0);
}

#[test]
fn clamp_scroll_clamps_overshoot_to_max() {
    assert_eq!(clamp_scroll(200.0, 100.0), 100.0);
    assert_eq!(clamp_scroll(f32::INFINITY, 100.0), 100.0);
}

#[test]
fn clamp_scroll_zero_max_keeps_at_zero() {
    // Контент помещается в viewport — max_scroll = 0.
    assert_eq!(clamp_scroll(50.0, 0.0), 0.0);
    assert_eq!(clamp_scroll(-5.0, 0.0), 0.0);
}

#[test]
fn clamp_scroll_nan_defaults_to_zero() {
    assert_eq!(clamp_scroll(f32::NAN, 100.0), 0.0);
}

#[test]
fn cursor_icon_thumb_hover_is_pointer() {
    assert_eq!(
        cursor_icon_for_hover(scrollbar::TrackClick::Thumb, false),
        CursorIcon::Pointer
    );
}

#[test]
fn cursor_icon_track_above_is_default() {
    // Track-click тоже clickable (page-jump), но cursor-change на пустом
    // track-е был бы шумным — стандарт всех браузеров: только thumb.
    assert_eq!(
        cursor_icon_for_hover(scrollbar::TrackClick::Above, false),
        CursorIcon::Default
    );
}

#[test]
fn cursor_icon_track_below_is_default() {
    assert_eq!(
        cursor_icon_for_hover(scrollbar::TrackClick::Below, false),
        CursorIcon::Default
    );
}

#[test]
fn cursor_icon_off_scrollbar_is_default() {
    assert_eq!(
        cursor_icon_for_hover(scrollbar::TrackClick::None, false),
        CursorIcon::Default
    );
}

#[test]
fn cursor_icon_drag_active_overrides_hover() {
    // Во время drag-а cursor должен «прилипнуть» к Pointer независимо
    // от текущей позиции курсора — winit шлёт CursorMoved за пределами
    // окна, hover-классификатор там вернёт None, но drag-флаг побеждает.
    assert_eq!(
        cursor_icon_for_hover(scrollbar::TrackClick::None, true),
        CursorIcon::Pointer
    );
    assert_eq!(
        cursor_icon_for_hover(scrollbar::TrackClick::Above, true),
        CursorIcon::Pointer
    );
}

#[test]
fn page_step_is_below_full_viewport() {
    // 90% от viewport-а — оставляет overlap, чтобы при PageDown пользователь
    // не терял последнюю строку из вида.
    assert!((page_step(720.0) - 648.0).abs() < 0.01);
    assert!(page_step(720.0) < 720.0);
}

#[test]
fn content_height_empty_list_is_zero() {
    assert_eq!(content_height_of(&Vec::new()), 0.0);
}

#[test]
fn content_height_takes_max_bottom() {
    use lumen_core::geom::Rect;
    use lumen_layout::Color;
    use lumen_paint::DisplayCommand;
    let dl: lumen_paint::DisplayList = vec![
        DisplayCommand::FillRect {
            rect: Rect::new(0.0, 0.0, 100.0, 50.0),
            color: Color { r: 0, g: 0, b: 0, a: 255 },
        },
        DisplayCommand::FillRect {
            rect: Rect::new(0.0, 200.0, 100.0, 30.0),
            color: Color { r: 0, g: 0, b: 0, a: 255 },
        },
        DisplayCommand::FillRect {
            rect: Rect::new(0.0, 100.0, 100.0, 20.0),
            color: Color { r: 0, g: 0, b: 0, a: 255 },
        },
    ];
    // max(50, 230, 120) = 230
    assert!((content_height_of(&dl) - 230.0).abs() < 0.01);
}

#[test]
fn content_height_ignores_pop_commands() {
    use lumen_paint::DisplayCommand;
    let dl: lumen_paint::DisplayList = vec![
        DisplayCommand::PopClip,
        DisplayCommand::PopOpacity,
        DisplayCommand::PopBlendMode,
    ];
    assert_eq!(content_height_of(&dl), 0.0);
}

// ── page_content_extent (BUG-1848) ────────────────────────────────────────

use crate::display_list_metrics::page_content_extent;

#[test]
fn page_extent_y_clipped_viewport_has_no_scroll_range() {
    use lumen_core::geom::{Rect, Size};
    use lumen_layout::Color;
    use lumen_paint::DisplayCommand;
    let doc = lumen_html_parser::parse("<body><div class='tall'></div></body>");
    // `overflow-y: hidden` на viewport-е: нарисованное за сгибом (раздутый контейнер чата
    // портала) не должно давать странице диапазон прокрутки — зеркало BUG-1642 по X.
    let sheet = lumen_css_parser::parse("html { overflow-y: hidden } body { margin: 0 } .tall { height: 5000px }");
    let lb = lumen_layout::layout(&doc, &sheet, Size::new(800.0, 600.0));
    let dl: lumen_paint::DisplayList = vec![DisplayCommand::FillRect {
        rect: Rect::new(0.0, 0.0, 100.0, 5000.0),
        color: Color { r: 0, g: 0, b: 0, a: 255 },
    }];
    let (h, _w) = page_content_extent(&dl, &lb, 800.0, 600.0);
    assert!((h - 600.0).abs() < 0.01, "clipped viewport: {h}");
}

#[test]
fn page_extent_scrollable_viewport_keeps_content_height() {
    use lumen_core::geom::{Rect, Size};
    use lumen_layout::Color;
    use lumen_paint::DisplayCommand;
    let doc = lumen_html_parser::parse("<body><div class='tall'></div></body>");
    let sheet = lumen_css_parser::parse("body { margin: 0 } .tall { height: 5000px }");
    let lb = lumen_layout::layout(&doc, &sheet, Size::new(800.0, 600.0));
    let dl: lumen_paint::DisplayList = vec![DisplayCommand::FillRect {
        rect: Rect::new(0.0, 0.0, 100.0, 5000.0),
        color: Color { r: 0, g: 0, b: 0, a: 255 },
    }];
    let (h, _w) = page_content_extent(&dl, &lb, 800.0, 600.0);
    assert!((h - 5000.0).abs() < 0.01, "normal page keeps scrolling: {h}");
}

// ── content_width_of ──────────────────────────────────────────────────────

#[test]
fn content_width_empty_list_is_zero() {
    assert_eq!(content_width_of(&Vec::new()), 0.0);
}

#[test]
fn content_width_takes_max_right() {
    use lumen_core::geom::Rect;
    use lumen_layout::Color;
    use lumen_paint::DisplayCommand;
    let dl: lumen_paint::DisplayList = vec![
        DisplayCommand::FillRect {
            rect: Rect::new(0.0, 0.0, 100.0, 50.0),
            color: Color { r: 0, g: 0, b: 0, a: 255 },
        },
        DisplayCommand::FillRect {
            rect: Rect::new(300.0, 0.0, 80.0, 20.0),
            color: Color { r: 0, g: 0, b: 0, a: 255 },
        },
        DisplayCommand::FillRect {
            rect: Rect::new(150.0, 0.0, 60.0, 10.0),
            color: Color { r: 0, g: 0, b: 0, a: 255 },
        },
    ];
    // max(100, 380, 210) = 380
    assert!((content_width_of(&dl) - 380.0).abs() < 0.01);
}

#[test]
fn content_width_ignores_pop_commands() {
    use lumen_paint::DisplayCommand;
    let dl: lumen_paint::DisplayList = vec![
        DisplayCommand::PopClip,
        DisplayCommand::PopOpacity,
        DisplayCommand::PopBlendMode,
    ];
    assert_eq!(content_width_of(&dl), 0.0);
}

/// BUG-1642: подложка `left: -50vw; width: 150vw` под `overflow: hidden` предком не
/// прокручивается — её хвост за краем клипа не расширяет контент.
#[test]
fn content_width_is_capped_by_overflow_clip() {
    use lumen_core::geom::Rect;
    use lumen_layout::Color;
    use lumen_paint::DisplayCommand;
    let fill = |x, w| DisplayCommand::FillRect {
        rect: Rect::new(x, 0.0, w, 10.0),
        color: Color { r: 0, g: 0, b: 0, a: 255 },
    };
    let dl: lumen_paint::DisplayList = vec![
        fill(0.0, 800.0),
        DisplayCommand::PushClipRect { rect: Rect::new(0.0, 0.0, 800.0, 600.0) },
        fill(-400.0, 1200.0),
        // клип внутри клипа не расширяет внешний
        DisplayCommand::PushClipRect { rect: Rect::new(0.0, 0.0, 2000.0, 100.0) },
        fill(0.0, 1500.0),
        DisplayCommand::PopClip,
        DisplayCommand::PopClip,
    ];
    assert!((content_width_of(&dl) - 800.0).abs() < 0.01);
}

#[test]
fn content_width_counts_content_after_clip_closed_and_clip_box_itself() {
    use lumen_core::geom::Rect;
    use lumen_layout::Color;
    use lumen_paint::DisplayCommand;
    let fill = |x, w| DisplayCommand::FillRect {
        rect: Rect::new(x, 0.0, w, 10.0),
        color: Color { r: 0, g: 0, b: 0, a: 255 },
    };
    // Сам бокс с `overflow: hidden` шире viewport-а — это настоящая ширина контента.
    let wide_box: lumen_paint::DisplayList = vec![
        DisplayCommand::PushClipRect { rect: Rect::new(0.0, 0.0, 1400.0, 100.0) },
        fill(0.0, 5000.0),
        DisplayCommand::PopClip,
    ];
    assert!((content_width_of(&wide_box) - 1400.0).abs() < 0.01);
    // После `PopClip` ограничение снято.
    let after: lumen_paint::DisplayList = vec![
        DisplayCommand::PushClipRect { rect: Rect::new(0.0, 0.0, 300.0, 100.0) },
        DisplayCommand::PopClip,
        fill(0.0, 900.0),
    ];
    assert!((content_width_of(&after) - 900.0).abs() < 0.01);
    // `PushClipPath` делит `PopClip` с rect-клипами и ширину не ограничивает.
    let shaped: lumen_paint::DisplayList = vec![
        DisplayCommand::PushClipRect { rect: Rect::new(0.0, 0.0, 500.0, 100.0) },
        DisplayCommand::PushClipPath {
            shape: lumen_paint::display_list::ResolvedClipShape::Circle { cx: 0.0, cy: 0.0, r: 10.0 },
        },
        fill(0.0, 900.0),
        DisplayCommand::PopClip,
        fill(0.0, 450.0),
        DisplayCommand::PopClip,
        fill(0.0, 520.0),
    ];
    assert!((content_width_of(&shaped) - 520.0).abs() < 0.01);
}

/// Ширина контента страницы от HTML до display list-а, как её считает загрузка страницы.
fn page_content_width(html: &str) -> f32 {
    let doc = lumen_html_parser::parse(html);
    let sheet = lumen_css_parser::parse("");
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(800.0, 600.0));
    let dl = crate::display_list_metrics::paint_ordered_in(&layout, Size::new(800.0, 600.0));
    crate::display_list_metrics::content_width_in(&dl, &layout, 800.0)
}

/// BUG-1642: `left: -50vw; width: 150vw` под `overflow: hidden` предком — как на
/// otpravka.pochta.ru — страницу вбок не растягивает.
#[test]
fn page_width_ignores_abs_overflow_inside_hidden_ancestor() {
    let html = "<body style='margin:0'><div style='overflow:hidden'>        <div style='position:relative;height:100px'>        <div style='position:absolute;left:-400px;width:1200px;height:50px;background:#fcc'></div>        </div></div></body>";
    assert!(page_content_width(html) <= 800.01, "{}", page_content_width(html));
}

/// BUG-1642: `overflow-x: hidden` на `<html>` / `<body>` уходит на viewport.
#[test]
fn page_width_is_viewport_when_root_overflow_x_hidden() {
    let wide = "<div style='width:3000px;height:50px;background:#cfc'></div>";
    let plain = format!("<body style='margin:0'>{wide}</body>");
    assert!(page_content_width(&plain) > 2999.0);
    let on_html = format!("<html><body style='margin:0;overflow-x:hidden'>{wide}</body></html>");
    assert!(page_content_width(&on_html) <= 800.01, "{}", page_content_width(&on_html));
    let on_body = format!("<html><body style='margin:0;overflow-x:hidden'>{wide}</body></html>");
    assert!(page_content_width(&on_body) <= 800.01, "{}", page_content_width(&on_body));
}

/// HBARS-1: `DrawText.rect.width` — ширина глифов рана (`frag.width`), а не
/// контейнера. Раньше каждый текст заявлял правый край `frag.x +
/// container_width` — на контейнере шире viewport короткая строка («About»)
/// вылезала за правый край страницы и включала лишнюю h-полосу (Wikipedia,
/// почти все реальные сайты). Текст меряется шейпером — без measurer-а
/// `layout()` фрагментов не строит и DrawText в dl не попадает.
#[test]
fn page_width_text_run_does_not_exceed_container() {
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    let measurer = lumen_paint::FontMeasurer::new(&font).expect("FontMeasurer");
    let width_of = |html: &str| {
        let doc = lumen_html_parser::parse(html);
        let sheet = lumen_css_parser::parse("");
        let vp = Size::new(800.0, 600.0);
        let layout = lumen_layout::layout_measured_hyp(
            &doc, &sheet, vp, &measurer, &KnuthLiangHyphenation::new(), false,
        );
        let dl = crate::display_list_metrics::paint_ordered_in(&layout, vp);
        crate::display_list_metrics::content_width_in(&dl, &layout, 800.0)
    };
    // Контейнер 1200 px в viewport 800: контент реально шире — h-полоса честная.
    let w = width_of("<body style='margin:0'><div style='width:1200px;height:40px;background:#eee'><p>About</p></div></body>");
    assert!(w > 1000.0 && w <= 1200.01, "container overflow should count, got {w}");
    // Строка с двумя фрагментами в контейнере 0..790: правый край второго
    // рана — ~780, а не 790 + его x (старый баг давал >800 и h-полосу).
    let w2 = width_of("<body style='margin:0'><div style='width:790px;height:40px'><p>Hello <b>world</b></p></div></body>");
    assert!(w2 <= 800.01, "second frag must not overflow viewport, got {w2}");
}

// ── Scroll-keybindings ────────────────────────────────────────────────────

#[test]
fn keybinding_arrow_down_scrolls() {
    assert_eq!(
        keybinding_for(KeyCode::ArrowDown, ModifiersState::empty()),
        Some(KeyCommand::ScrollLineDown),
    );
    assert_eq!(
        keybinding_for(KeyCode::ArrowUp, ModifiersState::empty()),
        Some(KeyCommand::ScrollLineUp),
    );
}

#[test]
fn keybinding_arrow_right_left_scroll_horizontal() {
    assert_eq!(
        keybinding_for(KeyCode::ArrowRight, ModifiersState::empty()),
        Some(KeyCommand::ScrollLineRight),
    );
    assert_eq!(
        keybinding_for(KeyCode::ArrowLeft, ModifiersState::empty()),
        Some(KeyCommand::ScrollLineLeft),
    );
}

#[test]
fn keybinding_arrow_with_modifier_is_none() {
    // Ctrl+стрелка не наша — оставлено для возможной интеграции с
    // word-wise navigation в будущем (когда появится omnibox).
    assert_eq!(
        keybinding_for(KeyCode::ArrowDown, ModifiersState::CONTROL),
        None,
    );
}

#[test]
fn keybinding_page_keys_scroll() {
    assert_eq!(
        keybinding_for(KeyCode::PageDown, ModifiersState::empty()),
        Some(KeyCommand::ScrollPageDown),
    );
    assert_eq!(
        keybinding_for(KeyCode::PageUp, ModifiersState::empty()),
        Some(KeyCommand::ScrollPageUp),
    );
}

#[test]
fn keybinding_space_scrolls_page() {
    assert_eq!(
        keybinding_for(KeyCode::Space, ModifiersState::empty()),
        Some(KeyCommand::ScrollPageDown),
    );
    assert_eq!(
        keybinding_for(KeyCode::Space, ModifiersState::SHIFT),
        Some(KeyCommand::ScrollPageUp),
    );
}

#[test]
fn keybinding_home_end_jump() {
    assert_eq!(
        keybinding_for(KeyCode::Home, ModifiersState::empty()),
        Some(KeyCommand::ScrollHome),
    );
    assert_eq!(
        keybinding_for(KeyCode::End, ModifiersState::empty()),
        Some(KeyCommand::ScrollEnd),
    );
}

#[test]
fn keybinding_ctrl_digits_select_workspace_by_number() {
    // PRISM-10: Ctrl+1…Ctrl+9 — пространство по порядку полосы.
    assert_eq!(
        keybinding_for(KeyCode::Digit1, ModifiersState::CONTROL),
        Some(KeyCommand::SelectWorkspace(0)),
    );
    assert_eq!(
        keybinding_for(KeyCode::Digit5, ModifiersState::CONTROL),
        Some(KeyCommand::SelectWorkspace(4)),
    );
    assert_eq!(
        keybinding_for(KeyCode::Digit9, ModifiersState::CONTROL),
        Some(KeyCommand::SelectWorkspace(8)),
    );
    // Без Ctrl — цифра остаётся текстом (и Ctrl+0 по-прежнему сброс масштаба).
    assert_eq!(keybinding_for(KeyCode::Digit1, ModifiersState::empty()), None);
    assert_eq!(
        keybinding_for(KeyCode::Digit0, ModifiersState::CONTROL),
        Some(KeyCommand::ZoomReset),
    );
}

// ── script execution gate ────────────────────────────────────────────────

#[test]
fn collect_inline_scripts_finds_inline() {
    let doc = lumen_html_parser::parse(
        r#"<html><head></head><body><script>console.log(1);</script></body></html>"#,
    );
    let mut scripts = Vec::new();
    let mut mods = Vec::new();
    collect_inline_scripts(&doc, doc.root(), &mut scripts, &mut mods);
    assert_eq!(scripts.len(), 1);
    assert!(scripts[0].contains("console.log"));
    assert!(mods.is_empty());
}

#[test]
fn collect_inline_scripts_skips_empty() {
    let doc = lumen_html_parser::parse(
        r#"<html><head></head><body><script>   </script></body></html>"#,
    );
    let mut scripts = Vec::new();
    let mut mods = Vec::new();
    collect_inline_scripts(&doc, doc.root(), &mut scripts, &mut mods);
    assert!(scripts.is_empty());
    assert!(mods.is_empty());
}

#[test]
fn collect_inline_scripts_multiple() {
    let doc = lumen_html_parser::parse(
        r#"<html><body><script>a=1;</script><script>b=2;</script></body></html>"#,
    );
    let mut scripts = Vec::new();
    let mut mods = Vec::new();
    collect_inline_scripts(&doc, doc.root(), &mut scripts, &mut mods);
    assert_eq!(scripts.len(), 2);
    assert!(mods.is_empty());
}

#[test]
fn collect_inline_scripts_separates_modules() {
    let doc = lumen_html_parser::parse(
        r#"<html><body>
              <script>var x = 1;</script>
              <script type="module">export const y = 2;</script>
            </body></html>"#,
    );
    let mut scripts = Vec::new();
    let mut mods = Vec::new();
    collect_inline_scripts(&doc, doc.root(), &mut scripts, &mut mods);
    assert_eq!(scripts.len(), 1, "classic script counted");
    assert_eq!(mods.len(), 1, "module script counted");
    assert!(scripts[0].contains("var x"));
    assert!(mods[0].contains("export const y"));
}

#[test]
fn parse_cli_dump_tls_takes_several_targets() {
    let cli = parse_cli(&args(&["--dump-tls", "gosuslugi.ru", "@docs/perf/tls-top200-ru.txt"])).expect("ok");
    match cli {
        CliMode::DumpTls { targets } => {
            assert_eq!(targets, ["gosuslugi.ru", "@docs/perf/tls-top200-ru.txt"]);
        }
        _ => panic!("expected DumpTls"),
    }
}

#[test]
fn parse_cli_dump_tls_without_target_errors() {
    parse_cli(&args(&["--dump-tls"])).unwrap_err();
}

#[test]
fn parse_cli_dump_tls_rejects_flag_as_target() {
    parse_cli(&args(&["--dump-tls", "--dump-source"])).unwrap_err();
}
