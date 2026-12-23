//! E147: ES modules (HTML §8.1.3, §8.1.5). A document's module map, import maps, and
//! what `<script type=module>`, `import()`, `<link rel=modulepreload>` and module
//! workers do with them. [`Loader`] is what Boa asks; nothing else of the page's code
//! has a say in what is loaded: [`ask`] decides that, for all of them.
//!
//! A graph is loaded here, not by Boa: level by level, so that what a level imports is
//! asked for together ([`load`]), and before it is linked. The loader of the engine is
//! synchronous: a script of the document has its graph when the parser reaches it, an
//! `import()` that needs a request goes on in a task of its own.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use boa_engine::builtins::promise::ResolvingFunctions;
use boa_engine::job::PromiseJob;
use boa_engine::module::{ModuleLoader, ModuleRequest, Referrer};
use boa_engine::object::builtins::JsPromise;
use boa_engine::{
    js_string, Context, Finalize, HostDefined, JsData, JsError, JsNativeError, JsObject, JsResult,
    JsString, JsValue, Module, NativeFunction, Script, Source, Trace,
};
use starfish_dom::{Document, NodeId};
use starfish_net::csp::Csp;
use starfish_net::fetch::{Client, Credentials, FetchRequest, Mode};
use starfish_net::{Redirect, ResourceLoader, Url};

use super::{script, type_err, DomState};
use crate::importmap::ImportMap;

/// "Module type".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Js,
    Json,
    Css,
    Text,
}

impl Kind {
    /// By the `type` of the import attributes.
    fn of(request: &ModuleRequest) -> JsResult<Kind> {
        let Some(ty) = request.get_attribute("type") else {
            return Ok(Kind::Js);
        };
        Ok(match ty.to_std_string_escaped().as_str() {
            "json" => Kind::Json,
            "css" => Kind::Css,
            "text" => Kind::Text,
            other => return Err(type_err(&format!("{other:?} is not a type of modules"))),
        })
    }

    /// The `Accept` header of its request.
    fn accept(self) -> &'static str {
        match self {
            Kind::Js => "*/*",
            Kind::Json => "application/json,*/*;q=0.5",
            Kind::Css => "text/css,*/*;q=0.1",
            Kind::Text => "text/plain,*/*;q=0.5",
        }
    }

    fn directive(self) -> &'static str {
        match self {
            Kind::Js => "script-src",
            Kind::Css => "style-src",
            Kind::Json | Kind::Text => "connect-src",
        }
    }
}

/// "Script fetch options": what a script and all it imports are asked for with.
#[derive(Clone)]
struct Options {
    nonce: Option<String>,
    credentials: Credentials,
    /// The referrer policy, or empty: the document's.
    policy: String,
    /// The parser made the script.
    parser: bool,
}

impl Default for Options {
    fn default() -> Options {
        let credentials = Credentials::SameOrigin;
        Options { nonce: None, credentials, policy: String::new(), parser: false }
    }
}

impl Options {
    fn of(doc: &Document, id: NodeId, parser: bool) -> Options {
        let attr = |n| doc.get_attribute(id, n);
        let include = |c: &str| c.eq_ignore_ascii_case("use-credentials");
        let credentials = match attr("crossorigin").is_some_and(include) {
            true => Credentials::Include,
            false => Credentials::SameOrigin,
        };
        let policy = attr("referrerpolicy").unwrap_or_default().trim().to_ascii_lowercase();
        Options { nonce: attr("nonce").map(str::to_string), credentials, policy, parser }
    }
}

/// What a module or a script keeps for what it imports ([[HostDefined]]).
#[derive(Clone, Default, Trace, Finalize, JsData)]
#[boa_gc(unsafe_no_drop)]
pub(crate) struct Origin {
    /// Its base URL; `None`: the document's, as it is then.
    #[unsafe_ignore_trace]
    base: Option<Url>,
    #[unsafe_ignore_trace]
    options: Arc<Options>,
    /// What a module imports: they are resolved when it is parsed.
    #[unsafe_ignore_trace]
    wants: Rc<RefCell<Vec<(ModuleRequest, Want)>>>,
    /// All it imports, and all those import, is loaded.
    #[unsafe_ignore_trace]
    complete: Rc<Cell<bool>>,
}

impl Origin {
    /// Of the classic script `id`, which came from `base` unless it is inline.
    pub(crate) fn of(doc: &Document, id: NodeId, base: Option<Url>, parser: bool) -> Origin {
        let options = Arc::new(Options::of(doc, id, parser));
        Origin { base, options, ..Origin::default() }
    }

    fn host(self) -> HostDefined {
        let mut host: HostDefined = HostDefined::default();
        host.insert(self);
        host
    }
}

/// Why a module is not in the module map, or a graph has none to run.
#[derive(Clone, Trace, Finalize)]
#[boa_gc(unsafe_no_drop)]
enum Refused {
    /// A script is wrong: its "parse error", or the "error to rethrow".
    Error(JsValue),
    /// One could not be fetched (a null script): why.
    Fetch(#[unsafe_ignore_trace] String),
}

type Loaded = Result<Module, Refused>;

/// `(module map key: URL, type)`.
type Key = (String, u8);

/// The modules of a document (in `DomState`).
#[derive(Default, Trace, Finalize)]
pub(crate) struct Modules {
    map: boa_gc::GcRefCell<HashMap<Key, Loaded>>,
    #[unsafe_ignore_trace]
    import_map: RefCell<ImportMap>,
    /// The module scripts of elements that wait for their turn.
    ready: boa_gc::GcRefCell<HashMap<u32, Loaded>>,
    /// While the script of a module worker loads: the policy of the page that made the
    /// worker, which is asked for it and for what it imports; an `import()` later asks
    /// the worker's own.
    #[unsafe_ignore_trace]
    outside: RefCell<Option<Csp>>,
    /// The `import()` calls whose modules are to be fetched.
    waiting: boa_gc::GcRefCell<Vec<Call>>,
}

/// An `import()`.
#[derive(Trace, Finalize)]
#[boa_gc(unsafe_no_drop)]
struct Call {
    #[unsafe_ignore_trace]
    want: Want,
    promise: ResolvingFunctions,
}

/// A module to have.
#[derive(Clone)]
struct Want {
    url: Url,
    kind: Kind,
    /// The script that imports it; `None`: the document asks.
    referrer: Option<Url>,
    options: Arc<Options>,
    /// Its `integrity` metadata, or empty.
    integrity: String,
}

impl Want {
    fn key(&self) -> Key {
        (self.url.to_string(), self.kind as u8)
    }
}

fn with<R>(ctx: &Context, f: impl FnOnce(&DomState) -> R) -> Option<R> {
    ctx.realm().host_defined().get::<DomState>().map(f)
}

fn integrity_of(ctx: &Context, url: &Url) -> String {
    let found = with(ctx, |s| {
        s.modules.import_map.borrow().integrity(url).map(str::to_string)
    });
    found.flatten().unwrap_or_default()
}

// --- fetching ---

/// Who asks: the document or worker, as it is when a graph starts to load.
struct Asker {
    client: Client,
    csp: Csp,
    /// `csp` is `Modules::outside`.
    outside: bool,
    /// The referrer policy of the document.
    policy: String,
}

impl Asker {
    fn directive(&self, kind: Kind) -> &'static str {
        match kind {
            Kind::Js if self.outside => "worker-src",
            kind => kind.directive(),
        }
    }
}

pub(crate) struct Answer {
    pub bytes: Vec<u8>,
    pub content_type: Option<String>,
    /// After redirects.
    pub url: Url,
    /// The referrer policy its script asks for.
    pub policy: Option<String>,
}

/// Why [`ask`] gave nothing, and whether the policy of the page refused it.
type Denied = (String, bool);

/// The one place that says whether a module may be loaded and read. The rules are those
/// of `starfish_net::fetch`: modules are always asked for with CORS, and the policy
/// is asked about each URL on the way.
fn ask(loader: &dyn ResourceLoader, asker: &Asker, want: &Want) -> Result<Answer, Denied> {
    let options = &want.options;
    let mut refused = false;
    let mut may = |to: &Url, redirected: bool| {
        let nonce = options.nonce.as_deref();
        let directive = asker.directive(want.kind);
        let ok = asker.csp.allows_script(directive, (to, redirected), nonce, options.parser);
        refused |= !ok;
        ok
    };
    let policy = Some(&options.policy).filter(|p| !p.is_empty()).unwrap_or(&asker.policy);
    let request = FetchRequest {
        method: "GET".into(),
        url: want.url.clone(),
        headers: vec![("Accept".into(), want.kind.accept().into())],
        body: None,
        streamed: false,
        mode: Mode::Cors,
        credentials: options.credentials,
        redirect: Redirect::Follow,
        referrer: None,
        policy: policy.clone(),
        integrity: want.integrity.clone(),
    };
    // The request is the client's; its referrer is the script that imports, which may
    // be of another origin than the page and is no URL the page chose.
    let mut client = asker.client.clone();
    client.url = want.referrer.clone().unwrap_or(client.url);
    let res = starfish_net::fetch::fetch(loader, &client, request, &mut may);
    let failed = |why: &str| (format!("failed to load module {}: {why}", want.url), refused);
    let res = match res {
        Ok(res) if (200..300).contains(&res.status) => res,
        _ if refused => return Err(failed("Content-Security-Policy refused it")),
        _ => return Err(failed("there is no such file, or its server does not share it")),
    };
    let ty = res.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("content-type"));
    let mut url = match Url::parse(&res.url) {
        Ok(url) if res.redirected => url,
        _ => want.url.clone(), // with its fragment
    };
    // A script is not told of a password (`import.meta.url`).
    let _ = url.set_username("").and_then(|()| url.set_password(None));
    let answer = Answer {
        content_type: ty.map(|(_, v)| v.clone()),
        policy: res.policy,
        bytes: res.body.unwrap_or_default(),
        url,
    };
    accept(want, answer).map_err(|why| (why, false))
}

/// Has `res`, which the page may read, the type `want` asks for?
fn accept(want: &Want, res: Answer) -> Result<Answer, String> {
    let ty = res.content_type.as_deref().unwrap_or_default();
    let essence = starfish_net::mime_essence(ty);
    let ok = match want.kind {
        // A local file has no type.
        _ if res.url.scheme() == "file" && ty.is_empty() => true,
        Kind::Js => starfish_net::is_javascript(ty),
        Kind::Json => is_json(&essence),
        Kind::Css => essence == "text/css",
        Kind::Text => true,
    };
    if !ok {
        return Err(format!("failed to load module {}: {essence:?} is not its MIME type", want.url));
    }
    Ok(res)
}

/// The referrer policy of `doc`: its last valid `<meta name=referrer>`, as fetch.js
/// reads it.
fn document_policy(doc: &Document) -> String {
    let mut policy = String::new();
    let mut stack = vec![doc.root()];
    while let Some(n) = stack.pop() {
        stack.extend(doc.children(n).into_iter().rev());
        let attr = |name| doc.get_attribute(n, name).map(|v| v.trim().to_ascii_lowercase());
        if doc.tag_name(n) != Some("meta") || attr("name").as_deref() != Some("referrer") {
            continue;
        }
        let content = attr("content").unwrap_or_default();
        let content = match content.as_str() {
            "never" => "no-referrer",
            "default" => "strict-origin-when-cross-origin",
            "always" => "unsafe-url",
            "origin-when-crossorigin" => "origin-when-cross-origin",
            other => other,
        };
        let header = [("referrer-policy".to_string(), content.to_string())];
        policy = starfish_net::fetch::header_policy(&header).unwrap_or(policy);
    }
    policy
}

/// "JSON MIME type".
fn is_json(essence: &str) -> bool {
    let token = |s: &str| {
        s.chars().all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c))
    };
    let valid = |(ty, sub): (&str, &str)| !ty.is_empty() && token(ty) && token(sub);
    matches!(essence, "application/json" | "text/json")
        || essence.ends_with("+json") && essence.split_once('/').is_some_and(valid)
}

/// Have the map entries of `wants`; what is missing is asked for together. Returns why
/// those that failed did. (They get no entry: the next one that wants them asks again,
/// as in Chrome; HTML would keep them.)
fn fill(ctx: &mut Context, wants: &[Want]) -> HashMap<Key, String> {
    let mut failed = HashMap::new();
    let mut seen = HashSet::new();
    let missing = with(ctx, |s| {
        let map = s.modules.map.borrow();
        let new = |w: &&Want| !map.contains_key(&w.key()) && seen.insert(w.key());
        wants.iter().filter(new).cloned().collect::<Vec<_>>()
    });
    let missing = missing.filter(|m| !m.is_empty()).unwrap_or_default();
    let Some((loader, _)) = super::loader_and_base(ctx).filter(|_| !missing.is_empty()) else {
        return failed;
    };
    let client = crate::frames::client(ctx);
    let asker = with(ctx, |s| {
        let outside = s.modules.outside.borrow().clone();
        let doc = s.doc.borrow();
        let (policy, own) = (document_policy(&doc), || Csp::of(doc.csp()));
        Asker { client, outside: outside.is_some(), csp: outside.unwrap_or_else(own), policy }
    });
    let Some(asker) = asker else { return failed };
    // Several at once, if the loader can.
    let ahead: Vec<Mutex<Option<Result<Answer, Denied>>>> =
        missing.iter().map(|_| Mutex::default()).collect();
    if missing.len() > 1 {
        loader.parallel(missing.len(), &|net, i| {
            let got = ask(net, &asker, &missing[i]);
            *ahead[i].lock().unwrap_or_else(PoisonError::into_inner) = Some(got);
        });
    }
    let ahead = ahead.into_iter().map(|a| a.into_inner().unwrap_or_else(PoisonError::into_inner));
    let got: Vec<Result<Answer, Denied>> = missing
        .iter()
        .zip(ahead)
        .map(|(want, got)| got.unwrap_or_else(|| ask(loader, &asker, want)))
        .collect();
    for (want, got) in missing.iter().zip(&got) {
        if matches!(got, Err((_, true))) {
            super::csp::violation(ctx, None, asker.directive(want.kind), want.url.as_str());
        }
    }
    for (want, got) in missing.into_iter().zip(got) {
        match got {
            Ok(answer) => {
                let entry = create(ctx, &want, answer).map_err(|e| refused_by(e, ctx));
                with(ctx, |s| s.modules.map.borrow_mut().insert(want.key(), entry));
            }
            Err((why, _)) => drop(failed.insert(want.key(), why)),
        }
    }
    failed
}

/// The module script `want` came as.
fn create(ctx: &mut Context, want: &Want, answer: Answer) -> JsResult<Module> {
    // "UTF-8 decode": modules have no other encoding.
    let bytes = answer.bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&answer.bytes);
    let text = String::from_utf8_lossy(bytes);
    match want.kind {
        Kind::Js => {
            let mut options = want.options.clone();
            if let Some(policy) = answer.policy.clone() {
                Arc::make_mut(&mut options).policy = policy;
            }
            let origin = Origin { base: Some(answer.url.clone()), options, ..Origin::default() };
            parse(ctx, &text, &answer.url, origin)
        }
        Kind::Json => Module::parse_json(JsString::from(&*text), ctx),
        Kind::Text => Ok(Module::from_value_as_default(JsString::from(&*text).into(), ctx)),
        Kind::Css => sheet(ctx, &text).map(|sheet| Module::from_value_as_default(sheet, ctx)),
    }
}

/// `new CSSStyleSheet()` with the rules of `text`.
fn sheet(ctx: &mut Context, text: &str) -> JsResult<JsValue> {
    let class = ctx.global_object().get(js_string!("CSSStyleSheet"), ctx)?;
    let class = class.as_constructor().ok_or_else(|| type_err("no style sheets here"))?;
    let sheet = class.construct(&[], None, ctx)?;
    let replace = sheet.get(js_string!("replaceSync"), ctx)?;
    let replace = replace.as_callable().ok_or_else(|| type_err("not a function"))?;
    replace.call(&sheet.clone().into(), &[JsString::from(text).into()], ctx)?;
    Ok(sheet.into())
}

/// `code` as a module; `at`: what its errors name.
fn parse(ctx: &mut Context, code: &str, at: &Url, origin: Origin) -> JsResult<Module> {
    let source = Source::from_bytes(code).with_path(Path::new(at.as_str()));
    let module = Module::parse_with(source, None, origin.clone().host(), ctx)?;
    // HostGetSupportedImportAttributes: an early error.
    for request in module.requests() {
        if let Some(a) = request.attributes().iter().find(|a| *a.key() != "type") {
            let name = a.key().to_std_string_escaped();
            let message = format!("the import attribute {name:?} is not supported");
            return Err(JsNativeError::syntax().with_message(message).into());
        }
    }
    let wants = module.requests().into_iter().map(|r| want(ctx, &origin, &r).map(|w| (r, w)));
    *origin.wants.borrow_mut() = wants.collect::<JsResult<_>>()?;
    Ok(module)
}

// --- graphs ---

/// What a graph starts from.
enum Root {
    Want(Want),
    Inline(Module),
    Refused(Refused),
}

/// A graph being loaded.
struct Graph {
    root: Option<Module>,
    /// Modules whose imports are to be looked at, and all that were.
    level: Vec<Module>,
    seen: HashSet<Module>,
    /// What this round waits for, and which module asked for it as what.
    wants: Vec<(Want, Option<(Module, ModuleRequest)>)>,
    refused: Option<Refused>,
}

impl Graph {
    fn new(root: Root) -> Graph {
        let mut graph = Graph {
            root: None,
            level: Vec::new(),
            seen: HashSet::new(),
            wants: Vec::new(),
            refused: None,
        };
        match root {
            Root::Want(want) => graph.wants.push((want, None)),
            Root::Inline(module) => graph.found(module, None),
            Root::Refused(why) => graph.refused = Some(why),
        }
        graph
    }

    /// `module` is there, for what `by` asked for.
    fn found(&mut self, module: Module, by: Option<(Module, ModuleRequest)>) {
        match by {
            Some((by, request)) => by.set_loaded(request, module.clone()),
            None => self.root = Some(module.clone()),
        }
        if !complete(&module) && self.seen.insert(module.clone()) {
            self.level.push(module);
        }
    }

    /// Look at the imports of the modules that are there.
    fn go_on(&mut self) {
        for i in 0.. {
            let Some(module) = self.level.get(i).cloned() else { break };
            let origin = module.host_defined().get::<Origin>().cloned().unwrap_or_default();
            for (request, want) in origin.wants.borrow().iter() {
                let by = Some((module.clone(), request.clone()));
                match module.loaded(request) {
                    Some(to) => self.found(to, by),
                    None => self.wants.push((want.clone(), by)),
                }
            }
        }
        self.level.clear();
    }
}

/// Is all there that `module` imports, and what that imports?
fn complete(module: &Module) -> bool {
    module.host_defined().get::<Origin>().is_none_or(|o| o.complete.get())
}

fn refused_by(e: JsError, ctx: &mut Context) -> Refused {
    let engine = |e: JsError| Refused::Fetch(e.to_string());
    e.into_opaque(ctx).map_or_else(engine, Refused::Error)
}

/// Load the graphs of `roots`, all at the same time, and `also` these modules. That one
/// cannot be fetched counts more than that one is wrong, so the rest is loaded then, too.
fn load(ctx: &mut Context, mut also: Vec<Want>, roots: Vec<Root>) -> Vec<Loaded> {
    let mut graphs: Vec<Graph> = roots.into_iter().map(Graph::new).collect();
    loop {
        graphs.iter_mut().for_each(Graph::go_on);
        let busy = graphs.iter();
        let mut wants = std::mem::take(&mut also);
        wants.extend(busy.flat_map(|g| &g.wants).map(|(want, _)| want.clone()));
        if wants.is_empty() {
            break;
        }
        let failed = fill(ctx, &wants);
        for graph in &mut graphs {
            for (want, by) in std::mem::take(&mut graph.wants) {
                let entry = with(ctx, |s| s.modules.map.borrow().get(&want.key()).cloned());
                let missing = || failed.get(&want.key()).map_or("no loader", String::as_str);
                match entry.flatten().unwrap_or_else(|| Err(Refused::Fetch(missing().into()))) {
                    Ok(module) => graph.found(module, by),
                    Err(Refused::Error(e)) => {
                        graph.refused.get_or_insert(Refused::Error(e));
                    }
                    Err(why) => {
                        graph.refused = Some(why);
                        graph.level.clear();
                        break;
                    }
                }
            }
        }
    }
    let ended = graphs.into_iter().map(|graph| match (graph.refused, graph.root) {
        (Some(why), _) => Err(why),
        (None, Some(root)) => {
            for module in &graph.seen {
                module.host_defined().get::<Origin>().inspect(|o| o.complete.set(true));
            }
            Ok(root)
        }
        (None, None) => Err(Refused::Fetch("no module".into())),
    });
    ended.collect()
}

/// "Resolve a module specifier" in a script, and what to ask for then.
fn want(ctx: &Context, origin: &Origin, request: &ModuleRequest) -> JsResult<Want> {
    let kind = Kind::of(request)?;
    if kind == Kind::Css && with(ctx, |s| s.window.get()) != Some(true) {
        return Err(type_err("a worker has no style sheets"));
    }
    let url = resolve(ctx, origin, &request.specifier().to_std_string_lossy())?;
    let (options, integrity) = (origin.options.clone(), integrity_of(ctx, &url));
    Ok(Want { url, kind, referrer: origin.base.clone(), options, integrity })
}

fn resolve(ctx: &Context, origin: &Origin, specifier: &str) -> JsResult<Url> {
    let url = with(ctx, |s| {
        let base = origin.base.clone().unwrap_or_else(|| s.document_base());
        s.modules.import_map.borrow_mut().resolve(specifier, &base)
    });
    url.unwrap_or_else(|| Err("no document".into())).map_err(|why| type_err(&why))
}

/// Run a graph; the promise of its end.
fn evaluate(ctx: &mut Context, module: &Module) -> JsResult<JsPromise> {
    module.link(ctx)?;
    module.evaluate(ctx)
}

// --- `import()` and `import.meta` ---

/// What Boa asks. It never reads a file by itself.
pub(crate) struct Loader;

impl ModuleLoader for Loader {
    /// Graphs are loaded here before Boa links them, so it asks for nothing.
    async fn load_imported_module(
        self: Rc<Self>,
        _referrer: Referrer,
        _request: ModuleRequest,
        _context: &RefCell<&mut Context>,
    ) -> JsResult<Module> {
        Err(type_err("the module was not loaded"))
    }

    fn import_call(
        self: Rc<Self>,
        referrer: &Referrer,
        request: &ModuleRequest,
        promise: ResolvingFunctions,
        ctx: &mut Context,
    ) -> Option<ResolvingFunctions> {
        let host = match referrer {
            Referrer::Module(m) => m.host_defined().get::<Origin>().cloned(),
            Referrer::Script(s) => s.host_defined().get::<Origin>().cloned(),
            Referrer::Realm(_) => None,
        };
        let known = request.attributes().iter().all(|a| *a.key() == "type");
        let wanted = match known {
            true => want(ctx, &host.unwrap_or_default(), request),
            false => Err(type_err("an import attribute is not supported")),
        };
        let want = match wanted {
            Ok(want) => want,
            Err(e) => {
                let why = refused_by(e, ctx);
                settle(ctx, Err(why), promise);
                return None;
            }
        };
        if want.url.scheme() == "blob" {
            fill(ctx, std::slice::from_ref(&want)); // the URL may be revoked after the call
        }
        let entry = with(ctx, |s| s.modules.map.borrow().get(&want.key()).cloned()).flatten();
        let there = entry.filter(|entry| entry.as_ref().map_or(true, complete));
        let realm = ctx.realm().clone();
        if let Some(result) = there {
            let job = move |ctx: &mut Context| {
                crate::frames::run_own(ctx, |ctx| settle(ctx, result, promise)); // E145-M10
                Ok(JsValue::undefined())
            };
            ctx.enqueue_job(PromiseJob::with_realm(job, realm).into());
            return None;
        }
        // All that is asked for before the task runs is asked for together.
        let first = with(ctx, |s| {
            let mut waiting = s.modules.waiting.borrow_mut();
            waiting.push(Call { want, promise });
            waiting.len() == 1
        });
        if first == Some(true) {
            let task = NativeFunction::from_fn_ptr(|_, _, ctx| {
                run_calls(ctx);
                Ok(JsValue::undefined())
            });
            let task = JsObject::from(task.to_js_function(&realm));
            super::timer::enqueue(ctx, task, 0, None, false, &[]);
        }
        None
    }

    fn init_import_meta(self: Rc<Self>, meta: &JsObject, module: &Module, ctx: &mut Context) {
        let origin = module.host_defined().get::<Origin>().cloned().unwrap_or_default();
        let url = origin.base.as_ref().map_or("", Url::as_str);
        let resolve = |_: &JsValue, args: &[JsValue], origin: &Origin, ctx: &mut Context| {
            let specifier = args.first().cloned().unwrap_or_default().to_string(ctx)?;
            let url = resolve(ctx, origin, &specifier.to_std_string_lossy())?;
            Ok(JsString::from(url.as_str()).into())
        };
        let resolve = NativeFunction::from_copy_closure_with_captures(resolve, origin.clone());
        let resolve = boa_engine::object::FunctionObjectBuilder::new(ctx.realm(), resolve)
            .name(js_string!("resolve"))
            .length(1)
            .build();
        for (name, value) in
            [("url", JsValue::from(JsString::from(url))), ("resolve", resolve.into())]
        {
            let property = boa_engine::property::PropertyDescriptor::builder()
                .value(value)
                .writable(true)
                .enumerable(true)
                .configurable(true);
            let _ = meta.define_property_or_throw(JsString::from(name), property, ctx);
        }
    }
}

/// Go on with the `import()` calls that waited for a request.
fn run_calls(ctx: &mut Context) {
    let calls = with(ctx, |s| std::mem::take(&mut *s.modules.waiting.borrow_mut()));
    let calls = calls.unwrap_or_default();
    let roots = calls.iter().map(|c| Root::Want(c.want.clone())).collect();
    for (result, call) in load(ctx, Vec::new(), roots).into_iter().zip(calls) {
        settle(ctx, result, call.promise);
    }
}

/// "ContinueDynamicImport": link and run the graph, then tell the promise.
fn settle(ctx: &mut Context, result: Loaded, promise: ResolvingFunctions) {
    let ended = match result {
        Err(Refused::Error(error)) => Err(JsError::from_opaque(error)),
        Err(Refused::Fetch(why)) => Err(type_err(&why)),
        Ok(module) => evaluate(ctx, &module).and_then(|done| {
            type Captures = (Module, ResolvingFunctions);
            let namespace = |_: &JsValue, _: &[JsValue], of: &Captures, ctx: &mut Context| {
                let namespace = of.0.namespace(ctx);
                of.1.resolve.call(&JsValue::undefined(), &[namespace.into()], ctx)
            };
            let captures = (module, promise.clone());
            let namespace = NativeFunction::from_copy_closure_with_captures(namespace, captures);
            let namespace = namespace.to_js_function(ctx.realm());
            done.then(Some(namespace), Some(promise.reject.clone()), ctx)
        }),
    };
    let error = ended.err().and_then(|e| e.into_opaque(ctx).ok());
    if let Some(error) = error {
        let _ = promise.reject.call(&JsValue::undefined(), &[error], ctx);
    }
}

// --- elements ---

/// Evaluate `code` as a classic script of the current realm, at `url` if it is known.
pub(crate) fn run_classic(
    ctx: &mut Context,
    code: &str,
    url: Option<&Url>,
    origin: Option<Origin>,
) -> JsResult<JsValue> {
    let source = Source::from_bytes(code.as_bytes());
    let host = origin.unwrap_or_default().host();
    let script = match url {
        Some(url) => {
            let source = source.with_path(Path::new(url.as_str()));
            Script::parse_with(source, None, host, ctx)
        }
        None => Script::parse_with(source, None, host, ctx),
    };
    script?.evaluate(ctx)
}

/// What the element `id` makes a module script of. `None`: the policy of the page
/// does not let it run.
fn root(ctx: &mut Context, id: NodeId, parser: bool) -> Option<Root> {
    let refused = |why: &str| Some(Root::Refused(Refused::Fetch(why.to_string())));
    let found = with(ctx, |s| {
        let doc = s.doc.borrow();
        let src = crate::collect::script_src(&doc, id).map(|src| src.trim().to_string());
        let integrity = doc.get_attribute(id, "integrity").map(str::to_string);
        let options = Arc::new(Options::of(&doc, id, parser));
        let code = crate::collect::inline_text(&doc, id);
        (src, integrity, options, code, s.current_url.borrow().clone())
    });
    let (src, integrity, options, code, page) = found?;
    let base = with(ctx, DomState::document_base)?;
    let Some(src) = src else {
        if !super::csp::allows_inline(ctx, "script-src", Some(id), Some(&code)) {
            return None;
        }
        let origin = Origin { base: Some(base), options, ..Origin::default() };
        return Some(match parse(ctx, &code, &page, origin) {
            Ok(module) => Root::Inline(module),
            Err(e) => Root::Refused(refused_by(e, ctx)),
        });
    };
    let Some(url) = Some(&src).filter(|s| !s.is_empty()).and_then(|s| base.join(s).ok()) else {
        return refused(&format!("failed to load module script {src:?}: bad URL"));
    };
    let integrity = integrity.unwrap_or_else(|| integrity_of(ctx, &url));
    Some(Root::Want(Want { url, kind: Kind::Js, referrer: None, options, integrity }))
}

/// Prepare the module scripts `scripts`; [`run`] runs one. `parser`: they were parsed,
/// with the `links` that preload modules. `false`: the page's policy lets none run.
pub(crate) fn start(ctx: &mut Context, links: &[NodeId], scripts: &[NodeId], parser: bool) -> bool {
    let also = links.iter().filter_map(|&id| preloaded(ctx, id)).collect();
    let mut roots = Vec::new();
    let mut ids = Vec::new();
    for &id in scripts {
        if let Some(root) = root(ctx, id, parser) {
            roots.push(root);
            ids.push(id);
        }
    }
    let some = !ids.is_empty();
    for (id, result) in ids.into_iter().zip(load(ctx, also, roots)) {
        with(ctx, |s| s.modules.ready.borrow_mut().insert(id.index(), result));
    }
    some
}

/// Run the module script `id` that [`start`] prepared, and fire its event. `false`:
/// it is none.
pub(crate) fn run(ctx: &mut Context, id: NodeId) -> bool {
    let ready = with(ctx, |s| s.modules.ready.borrow_mut().remove(&id.index())).flatten();
    let Some(ready) = ready else {
        return false;
    };
    let external = with(ctx, |s| crate::collect::script_src(&s.doc.borrow(), id).is_some());
    let module = match ready {
        Err(Refused::Fetch(why)) => {
            script::record(ctx, why);
            script::fire(ctx, id, "error");
            return true;
        }
        Err(Refused::Error(error)) => Err(JsError::from_opaque(error)),
        Ok(module) => Ok(module),
    };
    if let Err(e) = module.and_then(|m| run_reporting(ctx, &m)) {
        script::record_throw(ctx, &e);
    }
    crate::run_jobs(ctx, script::record_throw);
    if external == Some(true) {
        script::fire(ctx, id, "load");
    }
    true
}

/// Run a graph; what it throws, now or later, is reported.
fn run_reporting(ctx: &mut Context, module: &Module) -> JsResult<()> {
    let done = script::outside(ctx, |ctx| evaluate(ctx, module))?;
    let report = NativeFunction::from_fn_ptr(|_, args, ctx| {
        let error = JsError::from_opaque(args.first().cloned().unwrap_or_default());
        script::record_throw(ctx, &error);
        Ok(JsValue::undefined())
    });
    done.then(None, Some(report.to_js_function(ctx.realm())), ctx).map(|_| ())
}

/// The `<script type=importmap>` `id`: add its map to the document's.
pub(crate) fn import_map(ctx: &mut Context, id: NodeId) {
    let found = with(ctx, |s| {
        let doc = s.doc.borrow();
        (doc.get_attribute(id, "src").is_some(), crate::collect::inline_text(&doc, id))
    });
    let Some((external, text)) = found else { return };
    if external {
        script::record(ctx, "an import map cannot have a src".into());
        return script::fire(ctx, id, "error");
    }
    if !super::csp::allows_inline(ctx, "script-src", Some(id), Some(&text)) {
        return;
    }
    let Some(base) = with(ctx, DomState::document_base) else { return };
    match ImportMap::parse(&text, &base) {
        Ok(map) => {
            with(ctx, |s| s.modules.import_map.borrow_mut().merge(map));
        }
        Err((syntax, why)) => {
            let kind = if syntax { JsNativeError::syntax() } else { JsNativeError::typ() };
            script::record_throw(ctx, &kind.with_message(why).into());
        }
    }
}

/// Fetch what the `<link rel=modulepreload>`s `links` name into the module map:
/// whether each is there.
pub(crate) fn preload(ctx: &mut Context, links: &[NodeId]) -> Vec<bool> {
    let wants: Vec<Option<Want>> = links.iter().map(|&id| preloaded(ctx, id)).collect();
    fill(ctx, &wants.iter().flatten().cloned().collect::<Vec<_>>());
    let there = |want: Option<Want>| {
        let entry = with(ctx, |s| s.modules.map.borrow().get(&want?.key()).cloned());
        matches!(entry.flatten(), Some(Ok(_) | Err(Refused::Error(_))))
    };
    wants.into_iter().map(there).collect()
}

fn preloaded(ctx: &Context, id: NodeId) -> Option<Want> {
    let (url, kind, integrity, options) = with(ctx, |s| {
        let base = s.document_base();
        let doc = s.doc.borrow();
        let href = doc.get_attribute(id, "href")?.trim();
        let url = Some(href).filter(|h| !h.is_empty()).and_then(|h| base.join(h).ok())?;
        let to = doc.get_attribute(id, "as").unwrap_or_default().trim().to_ascii_lowercase();
        let kind = match to.as_str() {
            "json" => Kind::Json,
            "style" => Kind::Css,
            "text" => Kind::Text,
            // What is loaded, but as no module; other words mean nothing.
            "audio" | "document" | "embed" | "fetch" | "font" | "frame" | "iframe" | "image"
            | "manifest" | "object" | "report" | "track" | "video" | "webidentity" | "xslt" => {
                return None
            }
            _ => Kind::Js,
        };
        let integrity = doc.get_attribute(id, "integrity").map(str::to_string);
        Some((url, kind, integrity, Arc::new(Options::of(&doc, id, false))))
    })??;
    let integrity = integrity.unwrap_or_else(|| integrity_of(ctx, &url));
    Some(Want { url, kind, referrer: None, options, integrity })
}

/// Run the module script of a worker, which came from `url` as `answer`: the promise of
/// its end, or why a part of its graph could not be loaded or is wrong. `outside`: the
/// policy of the page that made the worker.
#[cfg(feature = "workers")]
pub(crate) fn run_worker(
    ctx: &mut Context,
    (url, credentials): (&Url, Credentials),
    answer: Answer,
    outside: Csp,
) -> Result<JsPromise, String> {
    let options = Arc::new(Options { credentials, ..Options::default() });
    let (url, integrity) = (url.clone(), String::new());
    let want = Want { url, kind: Kind::Js, referrer: None, options, integrity };
    let answer = accept(&want, answer)?;
    let made = create(ctx, &want, answer).map_err(|e| e.to_string())?;
    with(ctx, |s| {
        s.modules.map.borrow_mut().insert(want.key(), Ok(made.clone()));
        s.modules.outside.replace(Some(outside));
    });
    let loaded = load(ctx, Vec::new(), vec![Root::Inline(made)]).pop();
    with(ctx, |s| s.modules.outside.take());
    let module = loaded.unwrap_or(Err(Refused::Fetch("no module".into()))).map_err(|e| match e {
        Refused::Error(error) => JsError::from_opaque(error).to_string(),
        Refused::Fetch(why) => why,
    })?;
    evaluate(ctx, &module).map_err(|e| e.to_string())
}
