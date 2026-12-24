//! Tests of the SVG file.

use std::io::Write;

use syzygy_engine::{Overview, Step, StepDuration};

use super::svg::number;
use super::test_support::{
    TestResult, options, pattern, sheet_of, showcase, style, svg, three_over_four,
};
use super::{
    Colour, DEFAULT_PAGE_WIDTH, LANE_HEIGHT, LayoutOptions, MARGIN, MAX_PAGE_WIDTH, Piece, Role,
    Shape, layout, look, write_overview_svg,
};

#[test]
fn a_tiny_pattern_is_written_exactly() -> TestResult {
    let sheet = sheet_of(&[("X.", StepDuration::QUARTER)], 200.0)?;
    let expected = r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" version="1.1" width="200" height="72" viewBox="0 0 200 72" font-family="sans-serif">
<title>T</title>
<desc>S</desc>
<rect x="0" y="0" width="200" height="72" fill="#ffffff"/>
<text x="16" y="34" font-size="18" font-weight="bold" fill="#000000">T</text>
<text x="16" y="54" font-size="12" fill="#000000" fill-opacity="0.7">S</text>
<line x1="56" y1="32" x2="56" y2="56" stroke="#000000" stroke-width="1" stroke-opacity="0.18"/>
<line x1="120" y1="32" x2="120" y2="56" stroke="#000000" stroke-width="1" stroke-opacity="0.18"/>
<rect x="56" y="32" width="62.5" height="20" rx="3" fill="#ff0000" fill-opacity="1"/>
<rect x="120" y="32" width="62.5" height="20" rx="3" fill="#ff0000" fill-opacity="0.1"/>
<line x1="184" y1="32" x2="184" y2="56" stroke="#000000" stroke-width="2" stroke-opacity="0.9"/>
<text x="16" y="46" font-size="11" fill="#000000">Lane 1</text>
<text x="59" y="28" font-size="10" fill="#000000" fill-opacity="0.7">1</text>
<text x="123" y="28" font-size="10" fill="#000000" fill-opacity="0.7">2</text>
</svg>
"##;
    assert_eq!(svg(&sheet, &style())?, expected);
    Ok(())
}

#[test]
fn a_meeting_is_a_soft_band_and_rings_in_the_file_and_a_restart_is_not_marked() -> TestResult {
    let tracks = [("X", StepDuration::QUARTER), ("Xx", StepDuration::QUARTER)];
    let sheet = sheet_of(&tracks, 400.0)?;
    let text = svg(&sheet, &style())?;
    // The two lanes meet twice (at 0 and at 1): a band behind each pair and a ring round each box.
    assert_eq!(
        text.matches(r##"rx="5" fill="#ffff00" fill-opacity="0.3"/>"##)
            .count(),
        2
    );
    assert_eq!(
        text.matches(r##"rx="4" fill="none" stroke="#ffff00" stroke-width="1.5"/>"##)
            .count(),
        4
    );
    // Nothing is drawn as a bar of the highlight colour.
    assert!(!text.contains(r##"stroke="#ffff00" stroke-width="3""##));
    // The first lane starts over at beat 1, and no line marks it: every
    // line in the file is a beat line, the rule of a line or the end of the cycle.
    let lines = sheet
        .shapes
        .iter()
        .filter(|shape| matches!(shape.role, Role::BeatLine | Role::LineRule | Role::CycleEnd))
        .count();
    assert_eq!(text.matches("<line ").count(), lines);
    Ok(())
}

#[test]
fn the_same_sheet_gives_the_same_bytes() -> TestResult {
    let sheet = sheet_of(&showcase(), 1000.0)?;
    assert_eq!(svg(&sheet, &style())?, svg(&sheet, &style())?);
    Ok(())
}

#[test]
fn a_hostile_title_cannot_add_anything_to_the_picture() -> TestResult {
    let sheet = sheet_of(&[("X", StepDuration::QUARTER)], 300.0)?;
    let mut hostile = style();
    hostile.title = "</title><script>alert(1)</script>\"'&<\u{0}\u{7}ok\u{FFFF}".to_owned();
    hostile.subtitle = "\" onload=\"evil()\" a='b'\n]]> <!--".to_owned();
    let text = svg(&sheet, &hostile)?;
    let document = roxmltree::Document::parse(&text)?;
    // No element the picture does not make itself.
    let names: std::collections::BTreeSet<&str> = document
        .descendants()
        .filter(roxmltree::Node::is_element)
        .map(|node| node.tag_name().name())
        .collect();
    assert_eq!(
        names.into_iter().collect::<Vec<_>>(),
        vec!["desc", "line", "rect", "svg", "text", "title"]
    );
    let title = document
        .descendants()
        .find(|node| node.has_tag_name("title"))
        .and_then(|node| node.text())
        .ok_or("no title")?;
    // The text arrives as it was, without the characters XML cannot hold.
    assert_eq!(title, "</title><script>alert(1)</script>\"'&<ok");
    // And nothing of it is left unescaped in the file.
    assert!(!text.contains("<script>"));
    assert!(!text.contains("onload=\"evil"));
    assert!(!text.contains('\u{7}'));
    Ok(())
}

#[test]
fn a_hostile_lane_label_is_escaped_too() -> TestResult {
    let overview = Overview::new(&pattern(&[("X", StepDuration::QUARTER)])?)?;
    let mut hostile = options(300.0, 1);
    hostile.labels = vec!["<b>&</b>".to_owned()];
    let text = svg(&layout(&overview, &hostile), &style())?;
    assert!(text.contains("&lt;b&gt;&amp;&lt;/b&gt;"));
    let document = roxmltree::Document::parse(&text)?;
    assert!(
        document
            .descendants()
            .any(|node| node.text() == Some("<b>&</b>"))
    );
    Ok(())
}

#[test]
fn the_file_is_a_well_formed_svg_with_a_view_box() -> TestResult {
    // Three lines of one beat, so that the rules between them are drawn, and a ghost note.
    let tracks = [
        ("Xg.x", StepDuration::SIXTEENTH),
        ("X..", StepDuration::SIXTEENTH),
    ];
    let sheet = sheet_of(&tracks, 56.0 + 40.0 + MARGIN)?;
    assert_eq!(sheet.lines.len(), 3);
    let text = svg(&sheet, &style())?;
    let document = roxmltree::Document::parse(&text)?;
    let root = document.root_element();
    assert_eq!(root.tag_name().name(), "svg");
    assert_eq!(
        root.tag_name().namespace(),
        Some("http://www.w3.org/2000/svg")
    );
    assert_eq!(root.attribute("version"), Some("1.1"));
    let view_box = format!("0 0 {} {}", number(sheet.width), number(sheet.height));
    assert_eq!(root.attribute("viewBox"), Some(view_box.as_str()));
    // Self-contained: nothing is fetched and nothing runs.
    assert!(!text.contains("href"));
    assert!(!text.contains("<script"));
    assert!(!text.contains("@import"));
    // One element for each shape, plus the background, the title and the subtitle.
    let drawn = document
        .descendants()
        .filter(|node| matches!(node.tag_name().name(), "rect" | "line" | "text"))
        .count();
    let meetings = sheet
        .shapes
        .iter()
        .filter(|shape| matches!(shape.role, Role::Meeting { .. }))
        .count();
    assert_eq!(drawn, sheet.shapes.len() + 3);
    assert!(meetings > 0);
    Ok(())
}

#[test]
fn a_lane_past_the_palette_starts_over_and_an_empty_palette_uses_the_text_colour() -> TestResult {
    let sheet = sheet_of(
        &[("X", StepDuration::QUARTER), ("X", StepDuration::QUARTER)],
        300.0,
    )?;
    let mut two = style();
    two.lanes = vec![Colour::rgb(1, 2, 3)];
    let text = svg(&sheet, &two)?;
    assert_eq!(text.matches(r##"fill="#010203""##).count(), 2);
    two.lanes = Vec::new();
    let text = svg(&sheet, &two)?;
    assert_eq!(text.matches(r##"rx="3" fill="#000000""##).count(), 2);
    Ok(())
}

#[test]
fn numbers_are_short_and_stable() {
    assert_eq!(number(1.0), "1");
    assert_eq!(number(1.5), "1.5");
    assert_eq!(number(3.456), "3.46");
    assert_eq!(number(-0.001), "0");
    assert_eq!(number(100.0), "100");
}

#[test]
fn a_writer_that_fails_is_reported_whenever_it_fails() -> TestResult {
    /// Takes `left` writes and then fails every one.
    struct Failing {
        left: usize,
    }
    impl Write for Failing {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.left = self
                .left
                .checked_sub(1)
                .ok_or(std::io::Error::other("disk full"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let tracks = [
        ("Xg.x", StepDuration::SIXTEENTH),
        ("X..", StepDuration::SIXTEENTH),
    ];
    let sheet = sheet_of(&tracks, 56.0 + 4.0 * 40.0 + MARGIN)?;
    let mut failed = 0;
    for left in 0.. {
        let mut writer = Failing { left };
        match write_overview_svg(&mut writer, &sheet, &style()) {
            Ok(()) => break,
            Err(error) => {
                assert_eq!(error.to_string(), "could not write the SVG file: disk full");
                failed += 1;
            }
        }
        writer.flush()?;
    }
    // The file takes many writes, and it failed at every one of them.
    assert!(failed > 100);
    Ok(())
}

#[test]
fn the_file_draws_each_shape_the_way_the_constants_say() -> TestResult {
    let tracks = [
        ("Xxg.", StepDuration::QUARTER),
        ("Xxg.", StepDuration::QUARTER),
    ];
    let text = svg(&sheet_of(&tracks, 600.0)?, &style())?;
    let document = roxmltree::Document::parse(&text)?;
    let attribute = |node: &roxmltree::Node, name: &str| node.attribute(name).map(str::to_owned);
    // The boxes of the first lane, in time order: accent, stroke, ghost, rest.
    let radius = number(look::STEP_RADIUS);
    let opacities: Vec<String> = document
        .descendants()
        .filter(|node| node.has_tag_name("rect") && node.attribute("rx") == Some(radius.as_str()))
        .filter_map(|node| attribute(&node, "fill-opacity"))
        .collect();
    assert_eq!(
        opacities,
        ["1", "0.7", "0.35", "0.1", "1", "0.7", "0.35", "0.1"]
    );
    let rect_with = |rx: f32| {
        let rx = number(rx);
        document
            .descendants()
            .find(|node| node.has_tag_name("rect") && node.attribute("rx") == Some(rx.as_str()))
    };
    let band = rect_with(look::BAND_RADIUS).ok_or("no band")?;
    assert_eq!(
        band.attribute("fill-opacity"),
        Some(number(look::BAND_STRENGTH).as_str())
    );
    let ring = rect_with(look::RING_RADIUS).ok_or("no ring")?;
    assert_eq!(
        ring.attribute("stroke-width"),
        Some(number(look::RING_WIDTH).as_str())
    );
    for (name, size) in [
        ("11", look::LANE_LABEL_SIZE),
        ("10", look::BEAT_NUMBER_SIZE),
    ] {
        assert_eq!(number(size), name);
        assert!(text.contains(&format!(r#"font-size="{name}""#)));
    }
    Ok(())
}

#[test]
fn awkward_options_still_give_a_finite_page_and_a_file_without_nan_or_inf() -> TestResult {
    let overview = Overview::new(&pattern(&showcase())?)?;
    let awkward = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -5.0,
        0.0,
        f32::MAX,
    ];
    for width in awkward {
        for label_width in awkward {
            for header_height in awkward {
                let sheet = layout(
                    &overview,
                    &LayoutOptions {
                        width,
                        label_width,
                        header_height,
                        labels: vec!["a".to_owned()],
                    },
                );
                let numbers = [
                    sheet.width(),
                    sheet.height(),
                    sheet.beat_width(),
                    sheet.left(),
                ];
                assert!(numbers.iter().all(|number| number.is_finite()));
                for shape in sheet.shapes() {
                    let rect = shape.rect;
                    assert!(
                        [rect.x, rect.y, rect.width, rect.height]
                            .iter()
                            .all(|number| number.is_finite()),
                        "{shape:?}"
                    );
                }
                let text = svg(&sheet, &style())?;
                assert!(!text.contains("NaN") && !text.contains("inf"));
            }
        }
    }
    // A width that is not a number is the default, and an enormous one is the most.
    let wide = |width| {
        let mut options = options(width, 3);
        options.label_width = 0.0;
        layout(&overview, &options).width()
    };
    assert_eq!(wide(f32::NAN), DEFAULT_PAGE_WIDTH);
    assert_eq!(wide(f32::INFINITY), MAX_PAGE_WIDTH);
    assert_eq!(wide(f32::MAX), MAX_PAGE_WIDTH);
    assert_eq!(
        wide(-3.0),
        MARGIN * 2.0 + 4.0 * 40.0 - 4.0 * 40.0 + 32.0 * 0.0 + 40.0
    );
    Ok(())
}

#[test]
fn numbers_that_are_not_finite_are_written_as_zero() {
    assert_eq!(number(f32::NAN), "0");
    assert_eq!(number(f32::INFINITY), "0");
    assert_eq!(number(f32::NEG_INFINITY), "0");
}

#[test]
fn the_file_draws_a_tail_as_a_plain_bar_and_a_run_on_as_a_square_ended_shape() -> TestResult {
    let sheet = sheet_of(&three_over_four()?, 940.0)?;
    let mut look_of_it = style();
    look_of_it.lanes = vec![Colour::rgb(255, 0, 0), Colour::rgb(0, 0, 255)];
    let text = svg(&sheet, &look_of_it)?;
    let document = roxmltree::Document::parse(&text)?;
    let red = |node: &roxmltree::Node| node.attribute("fill") == Some("#ff0000");
    let height = number(LANE_HEIGHT);
    // Attacks of the snare: boxes of the lane's height, rounded or (where they run on) a path.
    let boxes = document
        .descendants()
        .filter(|node| {
            node.has_tag_name("rect")
                && red(node)
                && node.attribute("height") == Some(height.as_str())
        })
        .count();
    let runs_on = document
        .descendants()
        .filter(|node| node.has_tag_name("path") && red(node))
        .count();
    assert_eq!((boxes, runs_on), (20, 1));
    // The one that runs on: rounded at the left and square at the right.
    let first = |shape: &&Shape| {
        matches!(
            shape.role,
            Role::Step {
                lane: 0,
                piece: Piece::First,
                ..
            }
        )
    };
    let rect = sheet
        .shapes()
        .iter()
        .find(first)
        .ok_or("none runs on")?
        .rect;
    let r = look::STEP_RADIUS.min(rect.width / 2.0);
    let [left, inner, right] = [rect.x, rect.x + r, rect.right()].map(number);
    let [top, high, low, bottom] =
        [rect.y, rect.y + r, rect.bottom() - r, rect.bottom()].map(number);
    let r = number(r);
    let shape = format!(
        "M{inner} {top} H{right} V{bottom} H{inner} A{r} {r} 0 0 1 {left} {low} \
         V{high} A{r} {r} 0 0 1 {inner} {top} Z"
    );
    let drawn = document
        .descendants()
        .find(|node| node.has_tag_name("path") && red(node));
    assert_eq!(
        drawn.and_then(|node| node.attribute("d")),
        Some(shape.as_str())
    );
    // The tail is a bar with no rounding, a third as tall, and fainter.
    let bars: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("rect") && red(node) && node.attribute("rx") == Some("0"))
        .collect();
    assert_eq!(bars.len(), 1);
    let bar = bars.first().ok_or("no tail")?;
    assert_eq!(
        bar.attribute("height"),
        Some(number(LANE_HEIGHT * look::TAIL_HEIGHT_SHARE).as_str())
    );
    let opacity: f32 = bar.attribute("fill-opacity").ok_or("no opacity")?.parse()?;
    assert!((opacity - 0.6 * look::step_opacity(Step::Stroke)).abs() < 0.01);
    Ok(())
}
