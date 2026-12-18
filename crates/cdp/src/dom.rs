//! The `DOM` and `Accessibility` domains. A node id is the node's place in the document's arena plus
//! one: the same for every client, for as long as the document lives, so
//! `nodeId` and `backendNodeId` are one number.

use serde_json::{json, Value as Json};
use starfish::a11y::AxNode;
use starfish::{Argument, EvalOptions, Evaluated, NodeId, NodeKind, Rect};

use crate::browser::{failed, text, Answer};
use crate::page::Tab;

const HANDLE: EvalOptions = EvalOptions { by_value: false, await_promise: false };

fn number_of(node: NodeId) -> u64 {
    u64::from(node.index()) + 1
}

impl Tab {
    pub fn dom_method(&mut self, method: &str, params: &Json) -> Option<Answer> {
        let answer = match method {
            // Changes of the document are not reported.
            "DOM.enable" | "DOM.disable" => Ok(json!({})),
            "DOM.getDocument" => {
                let root = self.view.page().root();
                Ok(json!({ "root": self.describe(root, depth(params, 2)) }))
            }
            "DOM.describeNode" => {
                self.node(params).map(|n| json!({ "node": self.describe(n, depth(params, 1)) }))
            }
            "DOM.requestNode" => self.node(params).map(|n| json!({ "nodeId": number_of(n) })),
            "DOM.resolveNode" => self.resolve(params),
            "DOM.querySelector" | "DOM.querySelectorAll" => self.query(method, params),
            "DOM.getOuterHTML" => self
                .node(params)
                .map(|n| json!({ "outerHTML": self.view.page().document().outer_html(n) })),
            "DOM.getAttributes" => {
                self.node(params).map(|n| json!({ "attributes": self.describe(n, 0)["attributes"] }))
            }
            "DOM.getBoxModel" => self.box_model(params),
            "DOM.getContentQuads" => self.quads(params),
            "DOM.scrollIntoViewIfNeeded" => self.scroll_to_node(params),
            "Accessibility.enable" | "Accessibility.disable" => Ok(json!({})),
            "Accessibility.getFullAXTree" => {
                let mut nodes = Vec::new();
                list(&self.view.accessibility(|ax| ax.tree()), None, &mut nodes);
                Ok(json!({ "nodes": nodes }))
            }
            "Accessibility.queryAXTree" => self.query_ax(params),
            "DOM.focus" => self.call(params, "function () { this.focus(); }").map(|_| json!({})),
            _ => return None,
        };
        Some(answer)
    }

    /// The node that `nodeId`, `backendNodeId` or `objectId` names.
    fn node(&mut self, params: &Json) -> Result<NodeId, (i64, String)> {
        let count = u64::from(self.view.page().document().node_count());
        let number = params["nodeId"].as_u64().filter(|&n| n > 0);
        let found = if let Some(n) = number.or(params["backendNodeId"].as_u64()) {
            (1..=count).contains(&n).then(|| NodeId::from_index(n as u32 - 1))
        } else {
            let handle = self.handle(&params["objectId"])?;
            self.view.script_session().node_of(handle)
        };
        found.map_or_else(|| failed("Could not find node with given id"), Ok)
    }

    fn describe(&self, node: NodeId, depth: i64) -> Json {
        let doc = self.view.page().document();
        let (kind, name, value) = match doc.kind(node) {
            NodeKind::Element(e) => (1, e.name.to_ascii_uppercase(), ""),
            NodeKind::Text(t) => (3, "#text".into(), t.as_str()),
            NodeKind::Comment(c) => (8, "#comment".into(), c.as_str()),
            NodeKind::ProcessingInstruction(t, d) => (7, t.clone(), d.as_str()),
            NodeKind::Document => (9, "#document".into(), ""),
            NodeKind::Doctype(d) => (10, d.name.clone(), ""),
            NodeKind::ShadowRoot(_) | NodeKind::DocumentFragment => (11, "#document-fragment".into(), ""),
        };
        let children = doc.children(node);
        let mut out = json!({
            "nodeId": number_of(node), "backendNodeId": number_of(node), "nodeType": kind,
            "nodeName": name, "localName": doc.tag_name(node).unwrap_or_default(), "nodeValue": value,
        });
        if let NodeKind::Element(e) = doc.kind(node) {
            let pairs = e.attrs.iter().flat_map(|a| [a.name.as_str(), a.value.as_str()]);
            out["attributes"] = pairs.collect();
            out["childNodeCount"] = children.len().into();
        }
        if kind == 9 {
            out["documentURL"] = self.view.url().as_str().into();
            out["childNodeCount"] = children.len().into();
        }
        if let Some(root) = doc.shadow_root(node) {
            out["shadowRoots"] = json!([self.describe(root, depth - 1)]);
        }
        if depth > 0 && !children.is_empty() {
            out["children"] = children.iter().map(|&c| self.describe(c, depth - 1)).collect();
        }
        out
    }

    fn resolve(&mut self, params: &Json) -> Answer {
        let node = self.node(params)?;
        let object = self.view.with_script(|s| (s.object_of(node), Default::default()));
        match object {
            Some(object) => Ok(json!({ "object": self.remote(&object) })),
            None => failed("No node with given id found"),
        }
    }

    /// Call a function with the named node as `this`.
    fn call(&mut self, params: &Json, code: &str) -> Result<starfish::RemoteValue, (i64, String)> {
        let node = self.node(params)?;
        let selector = Argument::Json(params["selector"].clone());
        let result = self.view.with_script(|s| {
            let this = s.object_of(node).and_then(|o| o.object);
            let this = this.map_or(Argument::Undefined, Argument::Object);
            let out = s.call_function(code, &this, &[selector], HANDLE);
            if let Argument::Object(handle) = this {
                s.release(handle);
            }
            out
        });
        match result {
            Evaluated::Value(v) => Ok(v),
            Evaluated::Thrown(v) => failed(v.description.unwrap_or_default()),
            Evaluated::Pending(_) => unreachable!("not asked to wait"),
        }
    }

    fn query(&mut self, method: &str, params: &Json) -> Answer {
        text(params, "selector")?;
        let all = self.call(params, "function (s) { return [...this.querySelectorAll(s)]; }")?;
        let session = self.view.script_session();
        let list = all.object.map(|o| session.properties(o, true)).unwrap_or_default();
        let objects = list.iter().filter(|p| p.enumerable).filter_map(|p| p.value.as_ref()?.object);
        let ids: Vec<_> = objects.filter_map(|o| session.node_of(o)).map(number_of).collect();
        Ok(if method == "DOM.querySelector" {
            json!({ "nodeId": ids.first().copied().unwrap_or(0) }) // 0: none
        } else {
            json!({ "nodeIds": ids })
        })
    }

    /// The exposed elements in a node, by role and name (`aria/…` selectors).
    fn query_ax(&mut self, params: &Json) -> Answer {
        let within = self.node(params)?;
        let mut nodes = Vec::new();
        list(&self.view.accessibility(|ax| ax.tree()), None, &mut nodes);
        let doc = self.view.page().document();
        let same = |node: &Json, field: &str, param: &str| {
            params[param].as_str().is_none_or(|wanted| node[field]["value"] == wanted)
        };
        nodes.retain(|n| {
            let id = NodeId::from_index(n["backendDOMNodeId"].as_u64().unwrap_or(1) as u32 - 1);
            same(n, "role", "role")
                && same(n, "name", "accessibleName")
                && std::iter::successors(Some(id), |&n| doc.parent(n)).any(|a| a == within)
        });
        Ok(json!({ "nodes": nodes }))
    }

    /// The boxes of the node, or of what is in it, in view coordinates.
    fn rects(&mut self, params: &Json) -> Result<Vec<Rect>, (i64, String)> {
        let node = self.node(params)?;
        // What scripts changed since the last frame counts.
        self.view.advance(std::time::Duration::ZERO);
        let y = self.view.scroll();
        let rects = self.view.rects_of(node);
        if rects.is_empty() {
            return failed("Node does not have a layout object");
        }
        Ok(rects.into_iter().map(|r| Rect { y: r.y - y, ..r }).collect())
    }

    fn quads(&mut self, params: &Json) -> Answer {
        let quads: Vec<_> = self.rects(params)?.iter().map(quad).collect();
        Ok(json!({ "quads": quads }))
    }

    fn box_model(&mut self, params: &Json) -> Answer {
        let all = self.rects(params)?.into_iter().reduce(|a, b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            let right = (a.x + a.width).max(b.x + b.width);
            let bottom = (a.y + a.height).max(b.y + b.height);
            Rect { x, y, width: right - x, height: bottom - y }
        });
        let all = all.expect("not empty");
        // shortcut: the border box for all four; take the others from the layout
        // when a client draws them.
        let border = quad(&all);
        let model = json!({
            "content": border, "padding": border, "border": border, "margin": border,
            "width": all.width.round(), "height": all.height.round(),
        });
        Ok(json!({ "model": model }))
    }

    fn scroll_to_node(&mut self, params: &Json) -> Answer {
        let rect = self.rects(params)?[0];
        let height = self.view.size().1 as f32;
        if rect.y < 0.0 || rect.y + rect.height > height {
            let middle = (height - rect.height).max(0.0) / 2.0;
            self.view.scroll_to((self.view.scroll() + rect.y - middle).round());
        }
        Ok(json!({}))
    }
}

/// An accessibility tree as the protocol's flat list, parents first.
fn list(ax: &AxNode, parent: Option<usize>, out: &mut Vec<Json>) {
    let id = out.len();
    let text = |s: &str| json!({ "type": "computedString", "value": s });
    let states = ax.states.iter().map(|(name, value)| {
        let value = match (*name, value.as_str()) {
            ("level", v) => json!({ "type": "integer", "value": v.parse::<i64>().unwrap_or(0) }),
            ("checked" | "pressed", v) => json!({ "type": "tristate", "value": v }),
            (_, v) => json!({ "type": "boolean", "value": v == "true" }),
        };
        json!({ "name": name, "value": value })
    });
    let mut node = json!({
        "nodeId": id.to_string(), "ignored": false, "backendDOMNodeId": number_of(ax.node),
        "role": { "type": "role", "value": ax.role }, "name": text(&ax.name),
        "properties": states.collect::<Vec<_>>(),
    });
    if !ax.value.is_empty() {
        node["value"] = text(&ax.value);
    }
    if !ax.description.is_empty() {
        node["description"] = text(&ax.description);
    }
    if let Some(parent) = parent {
        node["parentId"] = parent.to_string().into();
    }
    out.push(node);
    let mut children = Vec::new();
    for child in &ax.children {
        children.push(out.len().to_string());
        list(child, Some(id), out);
    }
    out[id]["childIds"] = children.into();
}

/// `depth` of `getDocument` and `describeNode`; -1 is everything.
fn depth(params: &Json, default: i64) -> i64 {
    match params["depth"].as_i64() {
        Some(-1) => 512,
        Some(n) => n.clamp(0, 512),
        None => default,
    }
}

/// The corners, clockwise from the top left.
fn quad(r: &Rect) -> Json {
    let (right, bottom) = (r.x + r.width, r.y + r.height);
    json!([r.x, r.y, right, r.y, right, bottom, r.x, bottom])
}
