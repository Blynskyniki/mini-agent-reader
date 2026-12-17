//! Passive view of the actual arena. Never serialize the page's HTML or JS.
//! Node IDs refer to the current document generation, including text nodes.
use mar_dom::{Document, LocalName, NodeData, NodeId};
use serde_json::{Value, json};
use std::collections::HashMap;

const HTML: &str = "html head body slot main section header footer nav article aside div span p br hr a img picture source figure figcaption h1 h2 h3 h4 h5 h6 small strong b em i u del mark sup sub s pre code kbd blockquote time abbr address ul ol li dl dt dd table thead tbody tfoot tr td th caption colgroup col form fieldset legend label button input select option optgroup textarea details summary dialog style";
const SVG: &str = "svg g path circle rect ellipse line polyline polygon defs lineargradient radialgradient stop clippath title text tspan";
const ATTR: &str = "class id slot lang dir style title alt width height role hidden open placeholder disabled readonly multiple selected colspan rowspan span align for tabindex aria-hidden aria-label aria-expanded aria-pressed aria-selected aria-current aria-disabled aria-checked";
const SVG_ATTR: &str = "viewBox preserveAspectRatio d x y x1 y1 x2 y2 cx cy r rx ry points fill stroke stroke-width stroke-linecap stroke-linejoin fill-rule clip-rule transform opacity offset stop-color";
const SKIP: &str = "script meta base iframe frame object embed template noscript track audio video canvas foreignobject title math portal";
fn allowed(list: &str, s: &str) -> bool {
    list.split_ascii_whitespace().any(|v| v == s)
}

const WINDOW: usize = 5000;

/// Keep the document head and ancestors intact across body windows. The
/// interval for each subtree lets a viewer skip whole off-screen branches.
#[derive(Default)]
struct Window {
    intervals: HashMap<NodeId, (usize, usize)>,
    index: usize,
    count: usize,
}
impl Window {
    fn new(doc: &Document, index: usize) -> Self {
        let mut window = Self {
            count: 1,
            ..Default::default()
        };
        if doc.len() <= 2 * WINDOW {
            return window;
        }
        let Some(body) = doc.body() else {
            return window;
        };
        let nodes: Vec<_> = doc.descendants(body).collect();
        if nodes.len() <= 2 * WINDOW {
            return window;
        }
        window.count = nodes.len().div_ceil(WINDOW);
        window.index = index.min(window.count - 1);
        for (start, &id) in nodes.iter().enumerate().rev() {
            let end = doc
                .node(id)
                .last_child
                .and_then(|c| window.intervals.get(&c))
                .map_or(start + 1, |(_, end)| *end);
            window.intervals.insert(id, (start, end));
        }
        window
    }
    fn contains(&self, id: NodeId) -> bool {
        self.intervals.get(&id).is_none_or(|&(start, end)| {
            start < (self.index + 1) * WINDOW && end > self.index * WINDOW
        })
    }
}

struct Projection<'a> {
    window: Window,
    doc: &'a Document,
    controls: HashMap<&'a str, &'a Value>,
    nodes: serde_json::Map<String, Value>,
    bytes: usize,
    limited: bool,
}
impl Projection<'_> {
    fn visit(&mut self, id: NodeId, depth: usize, svg: bool) -> Option<String> {
        if !self.window.contains(id) {
            return None;
        }
        if self.limited || depth > 128 || self.nodes.len() >= 20000 || self.bytes > 4 * 1024 * 1024
        {
            self.limited = true;
            return None;
        }
        let key = format!("e{}", id.as_u32());
        let doc = self.doc;
        let mut row = match doc.data(id) {
            NodeData::Text(s) => json!({"text":s.as_ref() as &str}),
            NodeData::Element(el) => {
                let raw = el.local_name().to_ascii_lowercase();
                let tag: &str = raw.as_ref();
                let svg = svg || tag == "svg";
                let attr = |name: &str| el.attr(&LocalName::from(name)).unwrap_or("");
                let css = tag == "link"
                    && attr("rel")
                        .split_whitespace()
                        .any(|r| r.eq_ignore_ascii_case("stylesheet"));
                if (svg && !allowed(SVG, tag))
                    || (!svg && allowed(SKIP, tag))
                    || (tag == "link" && !css)
                    || (tag == "input" && attr("type").eq_ignore_ascii_case("hidden"))
                {
                    return None;
                }
                let name = if css {
                    "style"
                } else if svg || allowed(HTML, tag) {
                    tag
                } else {
                    "div"
                };
                let mut attrs = serde_json::Map::new();
                for a in &el.attrs {
                    let n = a.name.local.as_ref();
                    if allowed(ATTR, n) || (svg && allowed(SVG_ATTR, n)) {
                        attrs.insert(n.to_string(), Value::String(a.value.to_string()));
                    }
                }
                let mut node = json!({"tag":name,"attrs":attrs,"svg":svg});
                if tag == "slot" {
                    node["attrs"]["name"] = json!(attr("name"));
                }
                // Preserve declarative slots on inert custom-element stand-ins.
                // Slot children use the same allowlist as the rest of the tree.
                if name == "div"
                    && tag.contains('-')
                    && let Some(fragment) = doc.children(id).find_map(|child| {
                        let tpl = doc.element(child)?;
                        let mode = tpl.attr(&LocalName::from("shadowrootmode"))?;
                        if mode.eq_ignore_ascii_case("open") {
                            tpl.template_contents
                        } else {
                            None
                        }
                    })
                {
                    let mut shadow = Vec::new();
                    for child in doc.children(fragment) {
                        if let Some(k) = self.visit(child, depth + 1, false) {
                            shadow.push(k)
                        }
                        if self.limited {
                            break;
                        }
                    }
                    node["shadow"] = json!(shadow);
                }
                if css {
                    node["sheet"] = json!(attr("href"));
                    node["attrs"]["media"] = json!(attr("media"));
                }
                if matches!(tag, "img" | "source") && !attr("srcset").is_empty() {
                    node["candidates"] = json!(attr("srcset"));
                    node["media"] = json!(attr("media"));
                    node["mime"] = json!(attr("type"));
                }
                if tag == "img" {
                    node["image"] = json!(attr("src"));
                }
                if tag == "style" {
                    node["css"] = json!(doc.text_content(id));
                }
                if tag == "input" {
                    node["type"] = json!(attr("type").to_ascii_lowercase());
                }
                if let Some(control) = self.controls.get(key.as_str()) {
                    node["ref"] = control["ref"].clone();
                    if matches!(tag, "input" | "select" | "textarea") {
                        node["value"] = if attr("type").eq_ignore_ascii_case("password")
                            || ["password", "one-time-code", "cc-"]
                                .iter()
                                .any(|key| attr("autocomplete").to_ascii_lowercase().contains(key))
                        {
                            json!("••••")
                        } else {
                            control["value"].clone()
                        };
                        node["checked"] = control["checked"].clone();
                    }
                }
                if tag == "option" {
                    node["value"] = json!(
                        el.attr(&LocalName::from("value"))
                            .map(str::to_string)
                            .unwrap_or_else(|| doc.text_content(id))
                    );
                }
                if !matches!(name, "style" | "textarea" | "input" | "img") {
                    let mut children = vec![];
                    for child in doc.children(id) {
                        if let Some(k) = self.visit(child, depth + 1, svg) {
                            children.push(k);
                        }
                        if self.limited {
                            break;
                        }
                    }
                    node["children"] = json!(children);
                }
                node
            }
            _ => return None,
        };
        let size = row.to_string().len();
        if size > 2 * 1024 * 1024 {
            self.limited = true;
            row = json!({"text":""});
        }
        self.bytes += size;
        self.nodes.insert(key.clone(), row);
        Some(key)
    }
}

#[cfg(test)]
fn tree(doc: &Document, rows: &[Value], prefix: &str) -> Value {
    window_tree(doc, rows, prefix, 0)
}
pub fn window_tree(doc: &Document, rows: &[Value], prefix: &str, index: usize) -> Value {
    let controls = rows
        .iter()
        .filter_map(|row| Some((row["ref"].as_str()?.strip_prefix(prefix)?, row)))
        .collect();
    let mut projection = Projection {
        window: Window::new(doc, index),
        doc,
        controls,
        nodes: Default::default(),
        bytes: 0,
        limited: false,
    };
    let root = doc
        .document_element()
        .and_then(|id| projection.visit(id, 0, false));
    json!({"root":root,"tree":projection.nodes,"limited":projection.limited,"window":projection.window.index,"windows":projection.window.count})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projects_only_open_shadow_templates_with_passive_slot_content() {
        let doc=mar_dom::parse_html(r#"<x-menu><template shadowrootmode="open"><style>slot{display:none}</style><slot name="panel"></slot><script>BAD</script></template><span slot="panel">Menu</span></x-menu><x-secret><template shadowrootmode="closed">BAD</template></x-secret>"#).document;
        let data = tree(&doc, &[], "test-");
        let nodes = data["tree"].as_object().unwrap();
        assert_eq!(nodes.values().filter(|n| n["shadow"].is_array()).count(), 1);
        assert!(
            nodes
                .values()
                .any(|n| n["tag"] == "slot" && n["attrs"]["name"] == "panel")
        );
        assert!(!data.to_string().contains("BAD"));
    }

    #[test]
    fn only_passive_nodes_and_masked_values_reach_the_wire() {
        let doc = mar_dom::parse_html(
            r#"<base href="https://invalid.test/"><script>BAD</script>
        <body onload="BAD"><h1><span>A</span><span>B</span></h1>
        <input type=password value="BAD"><input type=hidden value="BAD">
        <a href="javascript:BAD()" onclick="BAD()">Next</a><iframe srcdoc="BAD"></iframe>
        <svg><script>BAD</script><path d="M1 2"/></svg><form action="BAD"></form></body>"#,
        )
        .document;
        let password = mar_dom::query_selector(&doc, doc.root(), "input")
            .unwrap()
            .unwrap();
        let data = tree(
            &doc,
            &[json!({"ref":format!("d1-e{}",password.as_u32()),"value":"BAD"})],
            "d1-",
        );
        let text = data.to_string();
        assert!(!text.contains("BAD") && !text.contains("invalid.test"));
        assert!(text.contains("••••") && text.contains("M1 2"));
        let nodes = data["tree"].as_object().unwrap();
        assert_eq!(nodes.values().filter(|n| n["tag"] == "span").count(), 2);
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;
    #[test]
    fn later_parts_retain_ancestors_and_styles_without_early_cards() {
        let html = format!(
            "<style>p{{color:blue}}</style><main><p>First marker</p>{}<p>Last marker</p></main>",
            "<p>Text</p>".repeat(6000)
        );
        let doc = mar_dom::parse_html(&html).document;
        let first = window_tree(&doc, &[], "t-", 0);
        let last = window_tree(&doc, &[], "t-", 999);
        assert!(first["windows"].as_u64().unwrap() >= 3);
        assert!(first.to_string().contains("First marker"));
        let text = last.to_string();
        assert!(
            !text.contains("First marker")
                && text.contains("Last marker")
                && text.contains("color:blue")
        );
        assert!(last["tree"].as_object().unwrap().len() < WINDOW + 20);
    }
}
