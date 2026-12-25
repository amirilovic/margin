//! Margin's change: an export draws an angular or diamond gradient layer and a colour emoji text
//! layer as pixels, and the clipboard SVG does not.

use super::*;
use figcraft_color::{Color, Gradient, GradientKind, Paint};
use figcraft_doc::{Document, NodeKind, TextData};

fn rect(d: &mut Document, kind: Option<GradientKind>, x: f64) -> NodeId {
    let page = d.first_page().unwrap();
    let id = d.create(page, NodeKind::Rectangle, "R", x, 0.0, 100.0, 100.0).unwrap();
    let red = Color::from_hex("FF0000").unwrap();
    d.get_mut(id).unwrap().fills = vec![match kind {
        Some(k) => Paint::gradient(Gradient::default_for(k, red)),
        None => Paint::solid(red),
    }];
    id
}

fn count(svg: &str, needle: &str) -> usize {
    svg.matches(needle).count()
}

#[test]
fn an_export_embeds_an_angular_gradient_layer_as_an_image_under_the_solid_one() {
    let mut d = Document::new("t");
    let angular = rect(&mut d, Some(GradientKind::Angular), 0.0);
    let solid = rect(&mut d, None, 50.0);
    let svg = export_svg(&d, &[angular, solid], &SvgOptions::default()).unwrap();
    assert_eq!(count(&svg, "<image"), 1, "{svg}");
    let image = svg.find("<image").unwrap();
    let path = svg.rfind("<path").or_else(|| svg.rfind("<rect")).unwrap();
    assert!(image < path, "the solid layer comes after the gradient image");
    assert!(svg.contains("data:image/png;base64,"));
}

#[test]
fn a_diamond_gradient_is_an_image_and_a_linear_one_stays_vector() {
    let mut d = Document::new("t");
    let diamond = rect(&mut d, Some(GradientKind::Diamond), 0.0);
    let linear = rect(&mut d, Some(GradientKind::Linear), 200.0);
    assert_eq!(count(&export_svg(&d, &[diamond], &SvgOptions::default()).unwrap(), "<image"), 1);
    assert_eq!(count(&export_svg(&d, &[linear], &SvgOptions::default()).unwrap(), "<image"), 0);
}

#[test]
fn the_clipboard_svg_keeps_the_angular_gradient_as_vectors() {
    let mut d = Document::new("t");
    let angular = rect(&mut d, Some(GradientKind::Angular), 0.0);
    let opts = SvgOptions { clipboard_name: Some("Selection".into()), ..SvgOptions::default() };
    assert_eq!(count(&export_svg(&d, &[angular], &opts).unwrap(), "<image"), 0);
}

fn text(d: &mut Document, characters: &str) -> NodeId {
    let page = d.first_page().unwrap();
    d.create(page, NodeKind::Text(TextData::new(characters).into()), "Text", 0.0, 0.0, 200.0, 40.0).unwrap()
}

#[test]
fn a_colour_emoji_text_layer_is_an_image_in_an_export_only() {
    figcraft_text::scan_system_fonts();
    let mut d = Document::new("t");
    let emoji = text(&mut d, "Done \u{1F642}");
    let plain = text(&mut d, "Done");
    let heart = text(&mut d, "\u{2764}\u{FE0F}");
    let bare_heart = text(&mut d, "\u{2764}");
    let opts = SvgOptions::default();
    assert_eq!(count(&export_svg(&d, &[emoji], &opts).unwrap(), "<image"), 1);
    assert_eq!(count(&export_svg(&d, &[heart], &opts).unwrap(), "<image"), 1);
    assert_eq!(count(&export_svg(&d, &[plain], &opts).unwrap(), "<image"), 0);
    assert_eq!(count(&export_svg(&d, &[bare_heart], &opts).unwrap(), "<image"), 0);
    let clip = SvgOptions { clipboard_name: Some("Selection".into()), ..SvgOptions::default() };
    assert_eq!(count(&export_svg(&d, &[emoji], &clip).unwrap(), "<image"), 0);
}
