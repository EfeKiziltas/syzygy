//! Tests of the SVG file.

use std::io::Write;

use syzygy_engine::{Overview, Step, StepDuration};

use super::svg::number;
use super::test_support::{
    TestResult, options, pattern, sheet_of, showcase, style, svg, three_over_four,
};
use super::{
    Colour, DEFAULT_PAGE_WIDTH, LANE_HEIGHT, LayoutOptions, MARGIN, MAX_PAGE_WIDTH, Piece, Rect,
    Role, STEP_GAP, Shape, layout, look, write_overview_svg,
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
<line x1="56.5" y1="32" x2="56.5" y2="56" stroke="#000000" stroke-width="1" stroke-opacity="0.18"/>
<line x1="120.5" y1="32" x2="120.5" y2="56" stroke="#000000" stroke-width="1" stroke-opacity="0.18"/>
<rect x="56" y="32" width="63" height="20" rx="3" fill="#ff0000" fill-opacity="1"/>
<rect x="120" y="32" width="63" height="20" rx="3" fill="#ff0000" fill-opacity="0.1"/>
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
        text.matches(r##"rx="3.25" fill="none" stroke="#ffff00" stroke-width="1.5"/>"##)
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
    let diamonds = document
        .descendants()
        .filter(|n| n.has_tag_name("path"))
        .count();
    // Two kick tracks call for the same foot at steps 0, 3 and 9.
    assert_eq!(diamonds, 6);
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
    use syzygy_engine::Articulation::{HatBowOpen, HatEdgeClosed};
    // A second failure would hide a writer that ignored the first one.
    #[derive(Default)]
    struct FailOnce {
        calls: usize,
        fail_at: usize,
    }
    impl Write for FailOnce {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.calls += 1;
            if self.calls == self.fail_at {
                return Err(std::io::Error::other("disk full"));
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    // Two kicks give a conflict diamond. The hats give a slash and its legend.
    let kicks = sheet_of(
        &[("Xg", StepDuration::QUARTER), ("X.", StepDuration::QUARTER)],
        56.0 + 40.0 + MARGIN,
    )?;
    let mut music = pattern(&[("X", StepDuration::QUARTER); 2])?;
    for (track, stroke) in music.tracks.iter_mut().zip([HatEdgeClosed, HatBowOpen]) {
        track.part = stroke.into();
    }
    let hats = layout(&Overview::new(&music)?, &options(200.0, 2));
    assert!(hats.hat_legend().is_some());
    let style = style();
    for sheet in [kicks, hats] {
        let mut counter = FailOnce::default();
        write_overview_svg(&mut counter, &sheet, &style)?;
        assert!(counter.calls > 100);
        for fail_at in 1..=counter.calls {
            let mut writer = FailOnce { calls: 0, fail_at };
            let error = write_overview_svg(&mut writer, &sheet, &style)
                .err()
                .ok_or("ignored a failed write")?;
            assert_eq!(writer.calls, fail_at);
            assert_eq!(error.to_string(), "could not write the SVG file: disk full");
        }
    }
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
    // The corner in the middle of a stroke that is inside of the rectangle.
    let ring = rect_with(look::RING_RADIUS - look::RING_WIDTH / 2.0).ok_or("no ring")?;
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
        .rect
        .on_whole_units();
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
        Some(number((LANE_HEIGHT * look::TAIL_HEIGHT_SHARE).round()).as_str())
    );
    let opacity: f32 = bar.attribute("fill-opacity").ok_or("no opacity")?.parse()?;
    assert!((opacity - 0.6 * look::step_opacity(Step::Stroke)).abs() < 0.01);
    Ok(())
}

/// The number that `node` has as its attribute `name`.
fn size(node: &roxmltree::Node, name: &str) -> Result<f32, Box<dyn std::error::Error>> {
    let value = node.attribute(name).ok_or_else(|| name.to_owned())?;
    Ok(value.parse()?)
}

#[test]
fn every_side_of_a_box_a_ring_and_a_line_is_on_a_whole_unit() -> TestResult {
    // On these pages a step does not have a whole number of units.
    let (mut across, mut down) = (0, 0);
    for (tracks, width) in [
        (showcase().to_vec(), 1000.0),
        (showcase().to_vec(), 960.0),
        (three_over_four()?.to_vec(), 940.0),
    ] {
        let sheet = sheet_of(&tracks, width)?;
        let crooked = |shape: &&Shape| shape.rect.x.fract() != 0.0;
        assert!(sheet.shapes().iter().any(|shape| crooked(&shape)));
        let text = svg(&sheet, &style())?;
        let document = roxmltree::Document::parse(&text)?;
        let mut rings = 0;
        for node in document
            .descendants()
            .filter(|node| node.has_tag_name("rect"))
        {
            // Half of a stroke is outside of the rectangle that it is on.
            let stroke = if node.attribute("stroke").is_some() {
                rings += 1;
                size(&node, "stroke-width")?
            } else {
                0.0
            };
            for (from, length) in [("x", "width"), ("y", "height")] {
                let start = size(&node, from)? - stroke / 2.0;
                let end = start + size(&node, length)? + stroke;
                assert_eq!((start.fract(), end.fract()), (0.0, 0.0), "{node:?}");
            }
        }
        assert!(rings > 0);
        for line in document
            .descendants()
            .filter(|node| node.has_tag_name("line"))
        {
            let [x1, y1, x2, y2] = [
                size(&line, "x1")?,
                size(&line, "y1")?,
                size(&line, "x2")?,
                size(&line, "y2")?,
            ];
            // A stroke is as wide on either side of its line, and ends where the line does.
            let half = size(&line, "stroke-width")? / 2.0;
            let sides = if line.attribute("y1") == line.attribute("y2") {
                across += 1;
                [x1, x2, y1 - half, y1 + half]
            } else {
                assert_eq!(line.attribute("x1"), line.attribute("x2"));
                down += 1;
                [y1, y2, x1 - half, x1 + half]
            };
            assert_eq!(sides.map(f32::fract), [0.0; 4], "{line:?}");
        }
    }
    assert!(across > 0 && down > 0);
    Ok(())
}

#[test]
fn a_ring_is_as_far_from_its_box_on_every_side() -> TestResult {
    let sheet = sheet_of(&showcase(), 1000.0)?;
    let text = svg(&sheet, &style())?;
    let document = roxmltree::Document::parse(&text)?;
    let edges =
        |node: &roxmltree::Node, out: f32| -> Result<[f32; 4], Box<dyn std::error::Error>> {
            let (x, y) = (size(node, "x")?, size(node, "y")?);
            let (right, bottom) = (x + size(node, "width")?, y + size(node, "height")?);
            Ok([x - out, y - out, right + out, bottom + out])
        };
    let (mut boxes, mut rings) = (Vec::new(), Vec::new());
    for node in document.descendants() {
        match (node.attribute("rx"), node.attribute("stroke-width")) {
            (Some("3"), None) => boxes.push(edges(&node, 1.0)?),
            (Some(_), Some(width)) => rings.push(edges(&node, width.parse::<f32>()? / 2.0)?),
            _ => {}
        }
    }
    assert!(rings.len() > 1);
    for ring in rings {
        assert!(boxes.contains(&ring), "{ring:?}");
    }
    Ok(())
}

#[test]
fn a_box_keeps_its_place_and_does_not_touch_the_next_one() {
    for (x, width) in [(91.0, 9.12), (133.48, 9.12), (133.5, 9.5), (10.49, 0.3)] {
        let exact = Rect {
            x,
            y: 7.3,
            width,
            height: 20.0,
        };
        let drawn = exact.on_whole_units();
        assert!((drawn.x - x).abs() <= 0.5 && (drawn.width - width).abs() <= 0.7);
        // It is never too thin to be seen.
        assert!(drawn.width >= 1.0);
        let next = Rect {
            x: exact.right() + STEP_GAP,
            ..exact
        }
        .on_whole_units();
        assert!(drawn.right() <= next.x, "{drawn:?} {next:?}");
    }
    // A line has no width, and gets none.
    let line = Rect {
        x: 4.6,
        y: 0.0,
        width: 0.0,
        height: 24.0,
    };
    let drawn = Rect { x: 5.0, ..line };
    assert_eq!(line.on_whole_units(), drawn);
}

#[test]
fn the_svg_explains_the_hat_slash_and_dims_it_with_its_lane() -> TestResult {
    use syzygy_engine::Articulation::{HatBowOpen, HatEdgeClosed, RideBow};
    let mut tracks = pattern(&[("X", StepDuration::QUARTER); 3])?;
    for (track, stroke) in tracks
        .tracks
        .iter_mut()
        .zip([HatEdgeClosed, HatBowOpen, RideBow])
    {
        track.part = stroke.into();
    }
    let score = Overview::new(&tracks)?;
    let sheet = layout(&score, &options(1_000.0, 3));
    let rect = sheet
        .shapes()
        .iter()
        .find_map(|s| match s.role {
            Role::MeetingRing {
                lane: 1,
                conflict: true,
                looser_hat: true,
            } => Some(s.rect),
            _ => None,
        })
        .ok_or("both a slash and a diamond")?;
    let mark = rect.on_whole_units().slash();
    let path = format!(
        "M{} {}L{} {}",
        number(mark.x),
        number(mark.bottom()),
        number(mark.right()),
        number(mark.y)
    );
    let mut colours = style();
    for audible in [true, false] {
        colours.audible = vec![true, audible, true];
        let output = svg(&sheet, &colours)?;
        assert_eq!(output.matches("A slash marks").count(), 2);
        let strokes: Vec<_> = output.lines().filter(|line| line.contains(&path)).collect();
        assert_eq!(strokes.len(), 2);
        assert!(
            strokes
                .iter()
                .all(|line| line.contains("opacity=") != audible)
        );
        assert_eq!(output.matches("Z\" fill=").count(), 3);
    }
    Ok(())
}

#[test]
fn swing_meets_a_triplet_in_the_svg_only_at_the_exact_ratio() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    for (amount, count, first_x) in [
        (SwingAmount::TRIPLET, 2, "141"),
        (SwingAmount::new(67).ok_or("amount")?, 0, "142"),
    ] {
        let grid = StepDuration::EIGHTH.swung(Swing::Eighth(amount));
        let sheet = sheet_of(
            &[(".X", grid), ("..X", StepDuration::EIGHTH_TRIPLET)],
            400.0,
        )?;
        let text = svg(&sheet, &style())?;
        assert_eq!(
            text.matches(r##"rx="3.25" fill="none" stroke="#ffff00" stroke-width="1.5"/>"##)
                .count(),
            count
        );
        assert_eq!(text.matches("<path").count(), count);
        // From x=56, a beat spans 128 points. Two thirds and 67%
        // round to different pixels. The triplet itself never moves.
        let document = roxmltree::Document::parse(&text)?;
        let strokes: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("rect") && node.attribute("fill-opacity") == Some("1"))
            .map(|node| node.attribute("x"))
            .collect();
        assert_eq!(strokes, [Some(first_x), Some("141")]);
    }
    Ok(())
}
