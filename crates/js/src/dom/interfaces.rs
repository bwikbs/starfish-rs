//! E107-M4: DOM interface objects. `interfaces.js` builds the interface
//! objects (`EventTarget` … `HTMLDivElement`, `DOMException`, the `Event`
//! family) around the one Rust `Node` class; this module evaluates it, keeps
//! every interface's `(constructor, prototype)` in [`DomState`] so
//! [`set_proto`] gives each new node wrapper the prototype of its interface,
//! and tracks element / attribute namespaces (`createElementNS`,
//! `setAttributeNS`) in side tables, since the arena stores names only.

use std::collections::HashMap;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{
    js_string, Context, JsError, JsNativeError, JsObject, JsResult, JsString, JsValue,
    NativeFunction,
};
use starfish_dom::{Document, NodeId, NodeKind};

use super::DomState;

const SHIM: &str = include_str!("interfaces.js");

pub(crate) const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";
pub(crate) const SVG_NS: &str = "http://www.w3.org/2000/svg";
pub(crate) const MATHML_NS: &str = "http://www.w3.org/1998/Math/MathML";
pub(crate) const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
pub(crate) const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";

/// HTML element interfaces and the tags they cover (HTML §4). The shim makes
/// each one extend `HTMLElement` (`HTMLMediaElement` for video / audio).
const HTML_INTERFACES: &[(&str, &[&str])] = &[
    ("HTMLMediaElement", &[]),
    ("HTMLUnknownElement", &[]),
    ("HTMLAnchorElement", &["a"]),
    ("HTMLAreaElement", &["area"]),
    ("HTMLAudioElement", &["audio"]),
    ("HTMLBaseElement", &["base"]),
    ("HTMLBodyElement", &["body"]),
    ("HTMLBRElement", &["br"]),
    ("HTMLButtonElement", &["button"]),
    ("HTMLCanvasElement", &["canvas"]),
    ("HTMLDataElement", &["data"]),
    ("HTMLDataListElement", &["datalist"]),
    ("HTMLDetailsElement", &["details"]),
    ("HTMLDialogElement", &["dialog"]),
    ("HTMLDirectoryElement", &["dir"]),
    ("HTMLDivElement", &["div"]),
    ("HTMLDListElement", &["dl"]),
    ("HTMLEmbedElement", &["embed"]),
    ("HTMLFieldSetElement", &["fieldset"]),
    ("HTMLFontElement", &["font"]),
    ("HTMLFormElement", &["form"]),
    ("HTMLFrameElement", &["frame"]),
    ("HTMLFrameSetElement", &["frameset"]),
    ("HTMLHeadElement", &["head"]),
    ("HTMLHeadingElement", &["h1", "h2", "h3", "h4", "h5", "h6"]),
    ("HTMLHRElement", &["hr"]),
    ("HTMLHtmlElement", &["html"]),
    ("HTMLIFrameElement", &["iframe"]),
    ("HTMLImageElement", &["img"]),
    ("HTMLInputElement", &["input"]),
    ("HTMLLabelElement", &["label"]),
    ("HTMLLegendElement", &["legend"]),
    ("HTMLLIElement", &["li"]),
    ("HTMLLinkElement", &["link"]),
    ("HTMLMapElement", &["map"]),
    ("HTMLMarqueeElement", &["marquee"]),
    ("HTMLMenuElement", &["menu"]),
    ("HTMLMetaElement", &["meta"]),
    ("HTMLMeterElement", &["meter"]),
    ("HTMLModElement", &["ins", "del"]),
    ("HTMLObjectElement", &["object"]),
    ("HTMLOListElement", &["ol"]),
    ("HTMLOptGroupElement", &["optgroup"]),
    ("HTMLOptionElement", &["option"]),
    ("HTMLOutputElement", &["output"]),
    ("HTMLParagraphElement", &["p"]),
    ("HTMLParamElement", &["param"]),
    ("HTMLPictureElement", &["picture"]),
    ("HTMLPreElement", &["pre", "listing", "xmp"]),
    ("HTMLProgressElement", &["progress"]),
    ("HTMLQuoteElement", &["q", "blockquote"]),
    ("HTMLScriptElement", &["script"]),
    ("HTMLSelectElement", &["select"]),
    ("HTMLSlotElement", &["slot"]),
    ("HTMLSourceElement", &["source"]),
    ("HTMLSpanElement", &["span"]),
    ("HTMLStyleElement", &["style"]),
    ("HTMLTableCaptionElement", &["caption"]),
    ("HTMLTableCellElement", &["td", "th"]),
    ("HTMLTableColElement", &["col", "colgroup"]),
    ("HTMLTableElement", &["table"]),
    ("HTMLTableRowElement", &["tr"]),
    ("HTMLTableSectionElement", &["thead", "tbody", "tfoot"]),
    ("HTMLTemplateElement", &["template"]),
    ("HTMLTextAreaElement", &["textarea"]),
    ("HTMLTimeElement", &["time"]),
    ("HTMLTitleElement", &["title"]),
    ("HTMLTrackElement", &["track"]),
    ("HTMLUListElement", &["ul"]),
    ("HTMLVideoElement", &["video"]),
];

/// HTML elements whose interface is plain `HTMLElement`.
const PLAIN_HTML: &[&str] = &[
    "abbr",
    "acronym",
    "address",
    "article",
    "aside",
    "b",
    "basefont",
    "bdi",
    "bdo",
    "big",
    "center",
    "cite",
    "code",
    "dd",
    "dfn",
    "dt",
    "em",
    "figcaption",
    "figure",
    "footer",
    "header",
    "hgroup",
    "i",
    "kbd",
    "main",
    "mark",
    "nav",
    "nobr",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
    "rb",
    "rp",
    "rt",
    "rtc",
    "ruby",
    "s",
    "samp",
    "search",
    "section",
    "small",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "tt",
    "u",
    "var",
    "wbr",
];

/// The interface of an HTML element by local name (`HTMLUnknownElement` for
/// unknown names, `HTMLElement` for valid custom-element names).
/// E117-M1: the SVG element interfaces (SVG 2, Filter Effects 1), each
/// after its parent: (interface, parent, local names).
const SVG_INTERFACES: &[(&str, &str, &[&str])] = &[
    ("SVGGraphicsElement", "SVGElement", &[]),
    ("SVGGeometryElement", "SVGGraphicsElement", &[]),
    ("SVGSVGElement", "SVGGraphicsElement", &["svg"]),
    ("SVGGElement", "SVGGraphicsElement", &["g"]),
    ("SVGDefsElement", "SVGGraphicsElement", &["defs"]),
    ("SVGUseElement", "SVGGraphicsElement", &["use"]),
    ("SVGImageElement", "SVGGraphicsElement", &["image"]),
    ("SVGSwitchElement", "SVGGraphicsElement", &["switch"]),
    ("SVGForeignObjectElement", "SVGGraphicsElement", &["foreignObject"]),
    ("SVGAElement", "SVGGraphicsElement", &["a"]),
    ("SVGRectElement", "SVGGeometryElement", &["rect"]),
    ("SVGCircleElement", "SVGGeometryElement", &["circle"]),
    ("SVGEllipseElement", "SVGGeometryElement", &["ellipse"]),
    ("SVGLineElement", "SVGGeometryElement", &["line"]),
    ("SVGPathElement", "SVGGeometryElement", &["path"]),
    ("SVGPolygonElement", "SVGGeometryElement", &["polygon"]),
    ("SVGPolylineElement", "SVGGeometryElement", &["polyline"]),
    ("SVGTextContentElement", "SVGGraphicsElement", &[]),
    ("SVGTextPositioningElement", "SVGTextContentElement", &[]),
    ("SVGTextElement", "SVGTextPositioningElement", &["text"]),
    ("SVGTSpanElement", "SVGTextPositioningElement", &["tspan"]),
    ("SVGTextPathElement", "SVGTextContentElement", &["textPath"]),
    ("SVGSymbolElement", "SVGElement", &["symbol"]),
    ("SVGMarkerElement", "SVGElement", &["marker"]),
    ("SVGGradientElement", "SVGElement", &[]),
    ("SVGLinearGradientElement", "SVGGradientElement", &["linearGradient"]),
    ("SVGRadialGradientElement", "SVGGradientElement", &["radialGradient"]),
    ("SVGStopElement", "SVGElement", &["stop"]),
    ("SVGPatternElement", "SVGElement", &["pattern"]),
    ("SVGClipPathElement", "SVGElement", &["clipPath"]),
    ("SVGMaskElement", "SVGElement", &["mask"]),
    ("SVGFilterElement", "SVGElement", &["filter"]),
    ("SVGViewElement", "SVGElement", &["view"]),
    ("SVGDescElement", "SVGElement", &["desc"]),
    ("SVGTitleElement", "SVGElement", &["title"]),
    ("SVGMetadataElement", "SVGElement", &["metadata"]),
    ("SVGScriptElement", "SVGElement", &["script"]),
    ("SVGStyleElement", "SVGElement", &["style"]),
    ("SVGMPathElement", "SVGElement", &["mpath"]),
    ("SVGAnimationElement", "SVGElement", &[]),
    ("SVGAnimateElement", "SVGAnimationElement", &["animate"]),
    ("SVGSetElement", "SVGAnimationElement", &["set"]),
    ("SVGAnimateMotionElement", "SVGAnimationElement", &["animateMotion"]),
    ("SVGAnimateTransformElement", "SVGAnimationElement", &["animateTransform"]),
    ("SVGFEBlendElement", "SVGElement", &["feBlend"]),
    ("SVGFEColorMatrixElement", "SVGElement", &["feColorMatrix"]),
    ("SVGFEComponentTransferElement", "SVGElement", &["feComponentTransfer"]),
    ("SVGFECompositeElement", "SVGElement", &["feComposite"]),
    ("SVGFEConvolveMatrixElement", "SVGElement", &["feConvolveMatrix"]),
    ("SVGFEDiffuseLightingElement", "SVGElement", &["feDiffuseLighting"]),
    ("SVGFEDisplacementMapElement", "SVGElement", &["feDisplacementMap"]),
    ("SVGFEDistantLightElement", "SVGElement", &["feDistantLight"]),
    ("SVGFEDropShadowElement", "SVGElement", &["feDropShadow"]),
    ("SVGFEFloodElement", "SVGElement", &["feFlood"]),
    ("SVGComponentTransferFunctionElement", "SVGElement", &[]),
    ("SVGFEFuncAElement", "SVGComponentTransferFunctionElement", &["feFuncA"]),
    ("SVGFEFuncBElement", "SVGComponentTransferFunctionElement", &["feFuncB"]),
    ("SVGFEFuncGElement", "SVGComponentTransferFunctionElement", &["feFuncG"]),
    ("SVGFEFuncRElement", "SVGComponentTransferFunctionElement", &["feFuncR"]),
    ("SVGFEGaussianBlurElement", "SVGElement", &["feGaussianBlur"]),
    ("SVGFEImageElement", "SVGElement", &["feImage"]),
    ("SVGFEMergeElement", "SVGElement", &["feMerge"]),
    ("SVGFEMergeNodeElement", "SVGElement", &["feMergeNode"]),
    ("SVGFEMorphologyElement", "SVGElement", &["feMorphology"]),
    ("SVGFEOffsetElement", "SVGElement", &["feOffset"]),
    ("SVGFEPointLightElement", "SVGElement", &["fePointLight"]),
    ("SVGFESpecularLightingElement", "SVGElement", &["feSpecularLighting"]),
    ("SVGFESpotLightElement", "SVGElement", &["feSpotLight"]),
    ("SVGFETileElement", "SVGElement", &["feTile"]),
    ("SVGFETurbulenceElement", "SVGElement", &["feTurbulence"]),
];

/// E117-M1: the interface of the SVG element named `local`.
fn svg_interface(local: &str) -> &'static str {
    SVG_INTERFACES
        .iter()
        .find(|(_, _, names)| names.contains(&local))
        .map_or("SVGElement", |(iface, _, _)| iface)
}

pub(crate) fn html_interface(tag: &str) -> &'static str {
    for (iface, tags) in HTML_INTERFACES {
        if tags.contains(&tag) {
            return iface;
        }
    }
    if PLAIN_HTML.contains(&tag) || tag.contains('-') {
        "HTMLElement"
    } else {
        "HTMLUnknownElement"
    }
}

/// Evaluate the shim and record the interface objects. `document` is the main
/// document wrapper (made before the interfaces existed; re-prototyped here).
pub(crate) fn install(ctx: &mut Context, document: &JsObject) -> JsResult<()> {
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| super::type_err("interfaces shim is not a function"))?;
    let node = ctx.global_object().get(js_string!("Node"), ctx)?;
    let names: Vec<JsValue> = HTML_INTERFACES
        .iter()
        .map(|(n, _)| JsString::from(*n).into())
        .collect();
    let names = JsArray::from_iter(names, ctx);
    let svg: Vec<JsValue> = SVG_INTERFACES
        .iter()
        .map(|(n, p, _)| {
            let pair = [JsString::from(*n).into(), JsString::from(*p).into()];
            JsArray::from_iter(pair, ctx).into()
        })
        .collect();
    let svg = JsArray::from_iter(svg, ctx);
    let native = ObjectInitializer::new(ctx)
        .function(
            super::on_this(super::event::add_event_listener),
            js_string!("addEventListener"),
            2,
        )
        .function(
            super::on_this(super::event::remove_event_listener),
            js_string!("removeEventListener"),
            2,
        )
        .function(
            super::on_this(super::event::dispatch_event),
            js_string!("dispatchEvent"),
            1,
        )
        .function(NativeFunction::from_fn_ptr(super::event::create), js_string!("event"), 7)
        .function(
            NativeFunction::from_fn_ptr(super::custom_elements::construct),
            js_string!("constructCustom"),
            2,
        )
        .property(
            js_string!("htmlInterfaces"),
            names,
            boa_engine::property::Attribute::all(),
        )
        .property(
            js_string!("svgInterfaces"),
            svg,
            boa_engine::property::Attribute::all(),
        )
        .build();
    let ifaces = shim.call(
        &JsValue::undefined(),
        &[node, document.clone().into(), native.into()],
        ctx,
    )?;
    let ifaces = ifaces
        .as_object()
        .ok_or_else(|| super::type_err("interfaces shim returned no object"))?;
    let mut map = HashMap::new();
    for key in ifaces.own_property_keys(ctx)? {
        let Some(ctor) = ifaces.get(key.clone(), ctx)?.as_object() else {
            continue;
        };
        let Some(proto) = ctor.get(js_string!("prototype"), ctx)?.as_object() else {
            continue;
        };
        map.insert(key.to_string(), (ctor, proto));
    }
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        *state.ifaces.borrow_mut() = map;
    }
    super::members::install(ctx)?;
    // window → Window.prototype → EventTarget.prototype → Object.prototype.
    if let Some(p) = proto(ctx, "Window") {
        ctx.global_object().set_prototype(Some(p));
    }
    let root = super::doc_state_shared(ctx)?.borrow().root();
    set_proto(document, root, ctx);
    Ok(())
}

/// The interface object `name` as the shim made it (unaffected by pages
/// overwriting the global).
pub(crate) fn ctor(ctx: &Context, name: &str) -> Option<JsObject> {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>()?;
    let found = state.ifaces.borrow().get(name).map(|(c, _)| c.clone());
    found
}

/// `name.prototype` as the shim made it.
pub(crate) fn proto(ctx: &Context, name: &str) -> Option<JsObject> {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>()?;
    let found = state.ifaces.borrow().get(name).map(|(_, p)| p.clone());
    found
}

/// A thrown `DOMException` named `name` (falls back to a `TypeError` that
/// names it if the interfaces failed to install).
pub(crate) fn dom_err(ctx: &mut Context, name: &str, msg: &str) -> JsError {
    let made = ctor(ctx, "DOMException").and_then(|c| {
        c.construct(
            &[JsString::from(msg).into(), JsString::from(name).into()],
            None,
            ctx,
        )
        .ok()
    });
    match made {
        Some(o) => JsError::from_opaque(o.into()),
        None => JsNativeError::typ()
            .with_message(format!("{name}: {msg}"))
            .into(),
    }
}

/// The namespace of element `id`: what `createElement(NS)` recorded, else
/// the document's. `""` is the null namespace.
pub(crate) fn element_ns(state: &DomState, doc: &Document, id: NodeId) -> String {
    if let Some(ns) = state.element_ns.borrow().get(&id.index()) {
        return ns.clone();
    }
    doc.namespace(id).to_string()
}

/// Whether what is before a `:` in the name of element `id` is a prefix.
pub(crate) fn has_prefix(state: &DomState, doc: &Document, id: NodeId) -> bool {
    !state.unprefixed.borrow().contains(&id.index())
        && (state.element_ns.borrow().contains_key(&id.index()) || doc.has_own_namespace(id))
}

/// E157-M3: the type of the XML document that node `id` is in, if it is in one.
pub(crate) fn xml_type(state: &DomState, doc: &Document, id: NodeId) -> Option<String> {
    // E198-M2: a page or frame that came as XML.
    let page = Some(doc.content_type()).filter(|t| starfish_net::is_xml(t));
    let docs = state.xml_docs.borrow();
    if docs.is_empty() && page.is_none() {
        return None;
    }
    let owner = state.document_of(doc, id);
    match docs.get(&owner.index()) {
        Some(d) => Some(d.0.clone()),
        None => page.filter(|_| owner == doc.root()).map(str::to_string),
    }
}

/// `(prefix, localName)` of a qualified name created through `createElementNS`
/// / `setAttributeNS` (`namespaced`); others never have a prefix.
pub(crate) fn split_qname(name: &str, namespaced: bool) -> (Option<&str>, &str) {
    match name.split_once(':') {
        Some((p, l)) if namespaced => (Some(p), l),
        _ => (None, name),
    }
}

/// The interface name of the node `id`.
fn interface_name(state: &DomState, doc: &Document, id: NodeId) -> &'static str {
    match doc.kind(id) {
        NodeKind::Document => state.xml_docs.borrow().get(&id.index()).map_or("HTMLDocument", |d| d.1),
        NodeKind::Doctype(_) => "DocumentType",
        NodeKind::Text(_) if state.cdata.borrow().contains(&id.index()) => "CDATASection", // E198-M5
        NodeKind::Text(_) => "Text",
        NodeKind::Comment(_) => "Comment",
        NodeKind::ProcessingInstruction(..) => "ProcessingInstruction", // E110-M1
        NodeKind::ShadowRoot(_) => "ShadowRoot",
        NodeKind::DocumentFragment => "DocumentFragment",
        NodeKind::Element(e) => {
            let ns = element_ns(state, doc, id);
            let namespaced = has_prefix(state, doc, id);
            let (_, local) = split_qname(&e.name, namespaced);
            match ns.as_str() {
                XHTML_NS => html_interface(local),
                SVG_NS => svg_interface(local), // E117-M1
                MATHML_NS => "MathMLElement",
                _ => "Element",
            }
        }
    }
}

/// Give a fresh node wrapper the prototype of its interface; its name.
pub(crate) fn set_proto(obj: &JsObject, id: NodeId, ctx: &Context) -> Option<&'static str> {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>()?;
    let (name, proto) = {
        let doc = state.doc.borrow();
        if id.index() >= doc.node_count() {
            return None;
        }
        let name = interface_name(state, &doc, id);
        let proto = state.ifaces.borrow().get(name).map(|(_, p)| p.clone());
        (name, proto)
    };
    if let Some(p) = proto {
        obj.set_prototype(Some(p));
    }
    Some(name)
}

#[cfg(test)]
mod e107_tests {
    use std::rc::Rc;

    use starfish_net::{LocalLoader, Url};

    /// Console output of `js` run in a small page (asserting no script errors).
    fn one(js: &str) -> String {
        let html = format!("<body><div id=d><p id=p>x</p></div><script>{js}</script>");
        let mut doc = starfish_html::parse(&html);
        let base = Url::parse("file:///x/index.html").unwrap();
        let out = crate::run_scripts(&mut doc, &base, &LocalLoader, Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let lines: Vec<String> = out.console.iter().map(|m| m.text.clone()).collect();
        lines.join("|")
    }

    #[test]
    fn interface_objects_and_prototype_chain() {
        assert_eq!(
            one("var p=document.getElementById('p');\
                 console.log(p instanceof HTMLParagraphElement, p instanceof HTMLElement,\
                 p instanceof Element, p instanceof Node, p instanceof EventTarget,\
                 document instanceof Document, document.createTextNode('') instanceof CharacterData,\
                 window instanceof EventTarget, String(p), Node.ELEMENT_NODE)"),
            "true true true true true true true true [object HTMLParagraphElement] 1"
        );
    }

    // E117-M1: each SVG element has its SVG 2 interface; the timeline is
    // the script's to pause and seek.
    #[test]
    fn svg_interfaces_and_the_smil_timeline() {
        assert_eq!(
            one("var n='http://www.w3.org/2000/svg', s=document.createElementNS(n,'svg');\
                 var r=document.createElementNS(n,'rect'), f=document.createElementNS(n,'feFuncR');\
                 var x=[r instanceof SVGGeometryElement, String(f), String(document.createElementNS(n,'foo')),\
                 document.createElementNS(n,'animate') instanceof SVGAnimationElement];\
                 x.push(s.animationsPaused(), s.getCurrentTime()); s.pauseAnimations(); s.setCurrentTime(-3);\
                 x.push(s.animationsPaused(), s.getCurrentTime()); s.setCurrentTime(2.5);\
                 try { s.setCurrentTime(NaN); } catch (e) { x.push(e.name); }\
                 console.log(x.join(), s.getCurrentTime())"),
            "true,[object SVGFEFuncRElement],[object SVGElement],true,false,0,true,0,TypeError 2.5"
        );
    }

    // E117-M2: animated attributes reflect their attribute; lists copy the
    // items they are given; animVal is read-only.
    #[test]
    fn svg_animated_attributes() {
        assert_eq!(
            one("var n='http://www.w3.org/2000/svg', r=document.createElementNS(n,'rect');\
                 r.setAttribute('x','2in'); var x=r.x.baseVal, o=[x.value, x.unitType, r.x===r.x];\
                 x.value=48; o.push(r.getAttribute('x')); x.convertToSpecifiedUnits(5); o.push(r.getAttribute('x'));\
                 try { r.x.animVal.value=1; } catch (e) { o.push(e.name); }\
                 var t=document.createElementNS(n,'text'); t.setAttribute('x','1, 2 3'); var l=t.x.baseVal;\
                 l.appendItem(l.getItem(0)); l[1].value=9; o.push(t.getAttribute('x'), l.length);\
                 var g=document.createElementNS(n,'g'); g.setAttribute('transform','translate(5) scale(2)');\
                 var m=g.transform.baseVal.consolidate().matrix; o.push(m.a, m.e, g.getAttribute('transform'));\
                 var f=document.createElementNS(n,'feTurbulence'); o.push(f.type.baseVal); f.type.baseVal=1;\
                 try { f.type.baseVal=3; } catch (e) { o.push(e.name); }\
                 console.log(o.join(), f.getAttribute('type'))"),
            "192,8,true,0.5in,48px,NoModificationAllowedError,1 9 3 1,4,2,5,matrix(2 0 0 2 5 0),2,TypeError fractalNoise"
        );
    }

    #[test]
    fn constructors_and_illegal_constructors() {
        assert_eq!(
            one("var r=[new Text('a').data, new Comment('c').nodeType, new DocumentFragment().nodeType];\
                 try { new Node(); } catch (e) { r.push(e.name); }\
                 try { HTMLElement(); } catch (e) { r.push(e.name); }\
                 console.log(r.join())"),
            "a,8,11,TypeError,TypeError"
        );
    }

    #[test]
    fn dom_exception_shape() {
        assert_eq!(
            one("var e=new DOMException('m','NotFoundError');\
                 var r=[e.name,e.message,e.code,DOMException.NOT_FOUND_ERR,e instanceof Error];\
                 try { document.body.removeChild(document.createElement('i')); } catch (x) { r.push(x.name, x.code); }\
                 console.log(r.join())"),
            "NotFoundError,m,8,8,true,NotFoundError,8"
        );
    }

    #[test]
    fn event_phases_capture_and_window() {
        assert_eq!(
            one("var log=[], p=document.getElementById('p'), d=document.getElementById('d');\
                 window.addEventListener('go', function(e){log.push('wc'+e.eventPhase)}, true);\
                 d.addEventListener('go', function(e){log.push('dc'+e.eventPhase)}, {capture:true});\
                 p.addEventListener('go', function(e){log.push('p'+e.eventPhase)});\
                 d.addEventListener('go', function(e){log.push('db'+e.eventPhase)});\
                 window.addEventListener('go', function(e){log.push('wb'+e.eventPhase)});\
                 p.dispatchEvent(new Event('go', {bubbles:true}));\
                 p.dispatchEvent(new Event('go'));\
                 console.log(log.join())"),
            "wc1,dc1,p2,db3,wb3,wc1,dc1,p2"
        );
    }

    #[test]
    fn listener_once_signal_and_passive() {
        assert_eq!(
            one(
                "var n=0, p=document.getElementById('p'), c=new AbortController();\
                 p.addEventListener('a', function(){n++}, {once:true});\
                 p.addEventListener('b', function(){n+=10}, {signal:c.signal});\
                 p.addEventListener('c', function(e){e.preventDefault()}, {passive:true});\
                 p.dispatchEvent(new Event('a')); p.dispatchEvent(new Event('a'));\
                 p.dispatchEvent(new Event('b')); c.abort(); p.dispatchEvent(new Event('b'));\
                 var e=new Event('c',{cancelable:true}); p.dispatchEvent(e);\
                 console.log(n, e.defaultPrevented)"
            ),
            "11 false"
        );
    }

    #[test]
    fn create_event_and_legacy_init() {
        assert_eq!(
            one("var e=document.createEvent('MouseEvents');\
                 var r=[e instanceof MouseEvent, e.type === ''];\
                 e.initMouseEvent('click', true, true, window, 1, 0, 0, 5, 6);\
                 r.push(e.type, e.bubbles, e.clientX, e.clientY);\
                 var c=document.createEvent('CustomEvent'); c.initCustomEvent('x', false, false, 7);\
                 r.push(c.detail);\
                 try { document.createEvent('Nope'); } catch (x) { r.push(x.name); }\
                 console.log(r.join())"),
            "true,true,click,true,5,6,7,NotSupportedError"
        );
    }

    /// E108-M1.
    #[test]
    fn token_lists_and_attribute_case() {
        assert_eq!(
            one("var d=document.createElement('div'), l=d.classList;\
                 l.add('a','b','c'); l.remove('a','c'); l.replace('b','z'); l.toggle('y', true);\
                 var s=document.createElementNS('http://www.w3.org/2000/svg','svg');\
                 s.setAttribute('viewBox','0 0 1 1'); d.setAttribute('viewBox','1');\
                 console.log([[...l].join('+'), l.length, l === d.classList, l.contains('z'),\
                 [...new URLSearchParams('a=1&b=2')].join(';'), s.outerHTML, s.getAttribute('viewBox'),\
                 s.hasAttribute('viewbox'), d.getAttributeNames()].join())"),
            "z+y,2,true,true,a,1;b,2,<svg viewBox=\"0 0 1 1\"></svg>,0 0 1 1,false,class,viewbox"
        );
    }

    #[test]
    fn namespaced_elements_and_attributes() {
        assert_eq!(
            one(
                "var s=document.createElementNS('http://www.w3.org/2000/svg','svg:rect');\
                 s.setAttributeNS('http://www.w3.org/1999/xlink','xlink:href','#a');\
                 var r=[s.namespaceURI, s.prefix, s.localName, s.tagName, s instanceof SVGElement,\
                 s.getAttributeNS('http://www.w3.org/1999/xlink','href'),\
                 s.hasAttributeNS('http://www.w3.org/1999/xlink','href')];\
                 s.removeAttributeNS('http://www.w3.org/1999/xlink','href');\
                 r.push(s.hasAttributes());\
                 try { document.createElementNS(null, 'a:b'); } catch (x) { r.push(x.name); }\
                 console.log(r.join())"
            ),
            "http://www.w3.org/2000/svg,svg,rect,svg:rect,true,#a,true,false,NamespaceError"
        );
    }

    #[test]
    fn character_data_and_node_members() {
        assert_eq!(
            one("var t=new Text('hello'); t.insertData(5,' world'); t.deleteData(0,1);\
                 var r=[t.data, t.substringData(0,3), t.length];\
                 var d=document.getElementById('d'); d.appendChild(new Text('a')); d.appendChild(new Text('b'));\
                 d.normalize(); r.push(d.childNodes.length, d.lastChild.data);\
                 r.push(d.getRootNode() === document, d.isEqualNode(d.cloneNode(true)), d.isSameNode(d));\
                 d.replaceChildren('z'); r.push(d.textContent);\
                 try { d.appendChild(document.documentElement); } catch (x) { r.push(x.name); }\
                 console.log(r.join())"),
            "ello world,ell,10,2,ab,true,true,true,z,HierarchyRequestError"
        );
    }

    #[test]
    fn html_element_members() {
        assert_eq!(
            one("var p=document.getElementById('p'), a=document.createElement('a'), n=0;\
                 p.addEventListener('click', function(e){ n += e instanceof MouseEvent ? 1 : 0; });\
                 p.click(); p.hidden=true;\
                 var r=[n, p.tabIndex, document.createElement('button').tabIndex, p.hasAttribute('hidden')];\
                 a.href='http://h.test:81/p?q#f'; r.push(a.host, a.pathname, a.search, a.hash);\
                 var o=document.createElement('option'); o.textContent=' a  b '; r.push(o.text);\
                 document.title='  t   u '; r.push(document.title);\
                 console.log(r.join())"),
            "1,-1,0,true,h.test:81,/p,?q,#f,a b,t u"
        );
    }

    #[test]
    fn custom_element_constructor_and_connected() {
        assert_eq!(
            one("var log=[];\
                 class X extends HTMLElement { constructor(){ super(); log.push('c'); }\
                   connectedCallback(){ log.push('in'); } }\
                 customElements.define('x-y', X);\
                 var x=document.createElement('x-y'); log.push(x instanceof X);\
                 document.body.appendChild(x);\
                 console.log(log.join())"),
            "c,true,in"
        );
    }

    #[test]
    fn window_named_access() {
        assert_eq!(
            one("console.log(window.p === document.getElementById('p'), typeof nope)"),
            "true undefined"
        );
    }
}
