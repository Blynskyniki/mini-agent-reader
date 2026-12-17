//! Geometry only. Untrusted pages may call the binding, so validate the
//! flattened tree and bound depth before letting Taffy recurse.
use serde::Deserialize;
use taffy::prelude::*;

#[derive(Deserialize)]
struct BoxSpec {
    parent: usize,
    display: String,
    column: bool,
    wrap: bool,
    width: String,
    height: String,
    min_height: f32,
    gap: f32,
    padding: f32,
    margin: f32,
    grow: f32,
    columns: Vec<String>,
    align: String,
    justify: String,
}

fn number(s: &str) -> f32 {
    s.trim_end_matches("px")
        .parse::<f32>()
        .ok()
        .filter(|x| x.is_finite())
        .unwrap_or_default()
        .clamp(0., 100000.)
}

fn dimension(s: &str) -> Dimension {
    if let Some(p) = s.strip_suffix('%') {
        percent(number(p) / 100.)
    } else if s.ends_with("px") {
        length(number(s))
    } else {
        auto()
    }
}

fn style(b: &BoxSpec) -> Style {
    let tracks = b
        .columns
        .iter()
        .take(64)
        .map(|s| {
            if let Some(n) = s.strip_suffix("fr") {
                fr(number(n))
            } else if let Some(n) = s.strip_suffix('%') {
                percent(number(n) / 100.)
            } else if s.ends_with("px") {
                length(number(s))
            } else {
                auto()
            }
        })
        .collect();
    Style {
        display: match b.display.as_str() {
            "grid" => Display::Grid,
            "flex" => Display::Flex,
            _ => Display::Block,
        },
        flex_direction: if b.column {
            FlexDirection::Column
        } else {
            FlexDirection::Row
        },
        flex_wrap: if b.wrap {
            FlexWrap::Wrap
        } else {
            FlexWrap::NoWrap
        },
        flex_grow: b.grow.max(0.),
        size: Size {
            width: dimension(&b.width),
            height: dimension(&b.height),
        },
        min_size: Size {
            width: length(0_f32),
            height: length(b.min_height),
        },
        gap: Size {
            width: length(b.gap),
            height: length(b.gap),
        },
        padding: Rect {
            top: length(b.padding),
            bottom: length(b.padding),
            left: length(b.padding),
            right: length(b.padding),
        },
        margin: Rect {
            top: length(b.margin),
            bottom: length(b.margin),
            left: length(b.margin),
            right: length(b.margin),
        },
        align_items: match b.align.as_str() {
            "center" => Some(AlignItems::CENTER),
            "end" | "flex-end" => Some(AlignItems::END),
            _ => None,
        },
        justify_content: match b.justify.as_str() {
            "space-between" => Some(JustifyContent::SPACE_BETWEEN),
            "center" => Some(JustifyContent::CENTER),
            "end" | "flex-end" => Some(JustifyContent::END),
            _ => None,
        },
        grid_template_columns: tracks,
        ..Default::default()
    }
}

fn compute(nodes: &[BoxSpec]) -> Option<Vec<[f32; 4]>> {
    if nodes.is_empty() || nodes.len() > 10000 {
        return None;
    }
    let mut tree = TaffyTree::<()>::new();
    let mut ids = Vec::new();
    let mut depth = vec![0; nodes.len()];
    for (i, b) in nodes.iter().enumerate() {
        let id = tree.new_leaf(style(b)).ok()?;
        if i > 0 {
            if b.parent >= i {
                return None;
            }
            depth[i] = depth[b.parent] + 1;
            if depth[i] > 96 {
                return None;
            }
            tree.add_child(ids[b.parent], id).ok()?;
        }
        ids.push(id);
    }
    tree.compute_layout(
        ids[0],
        Size {
            width: length(1280_f32),
            height: length(800_f32),
        },
    )
    .ok()?;
    let mut boxes = vec![[0.; 4]; nodes.len()];
    for (i, id) in ids.into_iter().enumerate() {
        let l = tree.layout(id).ok()?;
        let [x, y, ..] = if i == 0 {
            [0.; 4]
        } else {
            boxes[nodes[i].parent]
        };
        boxes[i] = [
            x + l.location.x,
            y + l.location.y,
            l.size.width,
            l.size.height,
        ];
    }
    Some(boxes)
}

pub fn layout(json: String) -> String {
    if json.len() > 8 * 1024 * 1024 {
        return "[]".into();
    }
    serde_json::from_str::<Vec<BoxSpec>>(&json)
        .ok()
        .and_then(|nodes| compute(&nodes))
        .and_then(|boxes| serde_json::to_string(&boxes).ok())
        .unwrap_or_else(|| "[]".into())
}

/// Lazy single-face metrics. No font scan at startup, and no path or font
/// bytes from the page. A missing glyph gets a conservative estimated advance.
pub fn measure(text: String, px: f32) -> f32 {
    use skrifa::{FontRef, MetadataProvider, instance::LocationRef};
    use std::sync::OnceLock;
    static FONT: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    let bytes = FONT.get_or_init(|| {
        if let Some(path) = std::env::var_os("MAR_FONT") {
            return std::fs::read(path).ok();
        }
        [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
            r"C:\Windows\Fonts\arial.ttf",
        ]
        .iter()
        .find_map(|p| std::fs::read(p).ok())
    });
    let px = px.clamp(1., 500.);
    let Some(font) = bytes.as_deref().and_then(|b| FontRef::new(b).ok()) else {
        return text.chars().count() as f32 * px * 0.6;
    };
    let map = font.charmap();
    let metrics = font.glyph_metrics(skrifa::instance::Size::new(px), LocationRef::default());
    text.chars()
        .map(|ch| {
            map.map(ch)
                .and_then(|g| metrics.advance_width(g))
                .unwrap_or(px * 0.6)
        })
        .sum()
}
