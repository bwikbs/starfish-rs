//! The `Runtime` domain, over `starfish_js::inspect`.

use serde_json::{json, Value as Json};
use starfish::{Argument, EvalOptions, Evaluated, RemoteValue};

use crate::browser::{failed, text, Answer, Browser};
use crate::page::Tab;

/// An evaluation whose promise has not settled.
pub(crate) struct Waiting {
    pub session: String,
    request: Json,
    tab: String,
    document: u64,
    promise: u32,
    how: EvalOptions,
}

impl Tab {
    /// An object as clients name it: its document and its handle.
    fn object_id(&self, handle: u32) -> String {
        format!("{}.{handle}", self.document)
    }

    /// The handle behind an object id; an object of an earlier document is
    /// gone.
    pub fn handle(&self, id: &Json) -> Result<u32, (i64, String)> {
        let parts = id.as_str().and_then(|id| id.split_once('.'));
        let found = parts.filter(|(document, _)| *document == self.document.to_string());
        let handle = found.and_then(|(_, handle)| handle.parse().ok());
        handle.map_or_else(|| failed("Could not find object with given id"), Ok)
    }

    pub fn remote(&self, v: &RemoteValue) -> Json {
        let mut out = json!({ "type": v.kind });
        let mut put = |name: &str, value: Option<Json>| {
            if let Some(value) = value {
                out[name] = value;
            }
        };
        put("subtype", v.subtype.as_deref().map(Into::into));
        put("className", v.class_name.as_deref().map(Into::into));
        put("description", v.description.as_deref().map(Into::into));
        put("value", v.value.clone());
        put("unserializableValue", v.unserializable.as_deref().map(Into::into));
        put("objectId", v.object.map(|h| self.object_id(h).into()));
        out
    }

    fn thrown(&self, v: &RemoteValue) -> Json {
        let exception = self.remote(v);
        json!({
            "result": exception,
            "exceptionDetails": {
                "exceptionId": 0, "text": "Uncaught", "lineNumber": 0, "columnNumber": 0,
                "exception": exception,
            },
        })
    }

    fn argument(&self, arg: &Json) -> Result<Argument, (i64, String)> {
        if arg["objectId"].is_string() {
            return self.handle(&arg["objectId"]).map(Argument::Object);
        }
        if let Some(text) = arg["unserializableValue"].as_str() {
            return Ok(Argument::Unserializable(text.into()));
        }
        Ok(arg.get("value").map_or(Argument::Undefined, |v| Argument::Json(v.clone())))
    }

    /// Whether a context id is one of the page as it is now.
    fn check_context(&self, id: &Json) -> Result<(), (i64, String)> {
        let there = id.as_u64().is_none_or(|id| {
            let first = self.context_id(None);
            (first..=first + self.worlds.len() as u64).contains(&id)
        });
        if there { Ok(()) } else { failed("Cannot find context with specified id") }
    }
}

impl Browser {
    /// Tell a session about one execution context: the page's or a world's.
    pub fn tell_context(&mut self, key: &str, tab: usize, world: Option<&str>) {
        let t = &self.tabs[tab];
        let id = t.context_id(world);
        let kind = if world.is_some() { "isolated" } else { "default" };
        let context = json!({
            "id": id, "uniqueId": format!("{}.{id}", t.id), "name": world.unwrap_or_default(),
            "origin": t.view.url().origin().ascii_serialization(),
            "auxData": { "isDefault": world.is_none(), "type": kind, "frameId": t.id },
        });
        self.send(key, "Runtime.executionContextCreated", json!({ "context": context }));
    }

    pub fn tell_contexts(&mut self, key: &str, tab: usize) {
        self.tell_context(key, tab, None);
        for world in self.tabs[tab].worlds.clone() {
            self.tell_context(key, tab, Some(&world));
        }
    }

    pub fn runtime_method(
        &mut self,
        key: &str,
        tab: usize,
        id: &Json,
        method: &str,
        params: &Json,
    ) -> Option<Option<Answer>> {
        let done = |answer| Some(Some(answer));
        match method {
            "Runtime.enable" => {
                if !std::mem::replace(&mut self.session(key).runtime, true) {
                    self.tell_contexts(key, tab);
                }
                done(Ok(json!({})))
            }
            "Runtime.disable" => {
                self.session(key).runtime = false;
                done(Ok(json!({})))
            }
            "Runtime.evaluate" | "Runtime.callFunctionOn" => {
                match self.evaluate(key, tab, id, method, params) {
                    Ok(Some(answer)) => done(Ok(answer)),
                    Ok(None) => Some(None),
                    Err(e) => done(Err(e)),
                }
            }
            _ => self.tabs[tab].runtime_method(method, params).map(Some),
        }
    }

    /// `Ok(None)`: the answer comes when the promise has settled.
    fn evaluate(
        &mut self,
        key: &str,
        tab: usize,
        id: &Json,
        method: &str,
        params: &Json,
    ) -> Result<Option<Json>, (i64, String)> {
        let how = EvalOptions {
            by_value: params["returnByValue"] == true,
            await_promise: params["awaitPromise"] == true,
        };
        let t = &mut self.tabs[tab];
        t.check_context(&params["contextId"])?;
        t.check_context(&params["executionContextId"])?;
        let result = if method == "Runtime.evaluate" {
            let code = text(params, "expression")?;
            t.view.with_script(|s| s.evaluate(code, how))
        } else {
            let code = text(params, "functionDeclaration")?;
            let args = params["arguments"].as_array().into_iter().flatten();
            let args = args.map(|a| t.argument(a)).collect::<Result<Vec<_>, _>>()?;
            let this = match &params["objectId"] {
                Json::Null => Argument::Undefined,
                object => Argument::Object(t.handle(object)?),
            };
            t.view.with_script(|s| s.call_function(code, &this, &args, how))
        };
        Ok(match result {
            Evaluated::Value(v) => Some(json!({ "result": t.remote(&v) })),
            Evaluated::Thrown(v) => Some(t.thrown(&v)),
            Evaluated::Pending(promise) => {
                let (tab, document) = (t.id.clone(), t.document);
                let (session, request) = (key.to_string(), id.clone());
                self.waiting.push(Waiting { session, request, tab, document, promise, how });
                None
            }
        })
    }

    /// Answer the evaluations whose promises have settled.
    pub fn settle_waiting(&mut self) {
        for mut w in std::mem::take(&mut self.waiting) {
            let Some(tab) = self.tab(&w.tab) else {
                continue;
            };
            let t = &mut self.tabs[tab];
            let result = t.view.script_session().settled(w.promise, w.how);
            let answer = match result {
                Evaluated::Pending(promise) => {
                    w.promise = promise;
                    self.waiting.push(w);
                    continue;
                }
                Evaluated::Value(v) => json!({ "result": t.remote(&v) }),
                Evaluated::Thrown(v) => t.thrown(&v),
            };
            self.answer_later(&w.session, &w.request, Ok(answer));
        }
    }

    /// A new document came: what waited for a promise of the old one waits in
    /// vain.
    pub fn forget_waiting(&mut self, tab: usize) {
        let t = &self.tabs[tab];
        let (id, document) = (t.id.clone(), t.document);
        let (gone, left) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|w| w.tab == id && w.document != document);
        self.waiting = left;
        for w in gone {
            let w: Waiting = w;
            self.answer_later(&w.session, &w.request, failed("Execution context was destroyed."));
        }
    }
}

impl Tab {
    fn runtime_method(&mut self, method: &str, params: &Json) -> Option<Answer> {
        Some(match method {
            "Runtime.getProperties" => self.properties(params),
            "Runtime.releaseObject" => self.handle(&params["objectId"]).map(|handle| {
                self.view.script_session().release(handle);
                json!({})
            }),
            // shortcut: groups are not kept, so their objects stay until the
            // document goes; keep them when a client lives off them.
            "Runtime.releaseObjectGroup" | "Runtime.runIfWaitingForDebugger" => Ok(json!({})),
            "Runtime.addBinding" => self.add_binding(params),
            "Runtime.removeBinding" => text(params, "name").map(|name| {
                self.bindings.retain(|(n, _)| n != name);
                self.update_setup();
                json!({})
            }),
            _ => return None,
        })
    }

    fn add_binding(&mut self, params: &Json) -> Answer {
        let name = text(params, "name")?.to_string();
        let world = params["executionContextName"].as_str().map(String::from);
        if !self.bindings.iter().any(|(n, _)| *n == name) {
            self.view.script_session().bind(&name);
            self.bindings.push((name, world));
            self.update_setup();
        }
        Ok(json!({}))
    }

    fn properties(&mut self, params: &Json) -> Answer {
        let handle = self.handle(&params["objectId"])?;
        let own = params["ownProperties"] == true;
        let list = self.view.script_session().properties(handle, own);
        let mut out = Vec::new();
        for p in list {
            let mut item = json!({
                "name": p.name, "configurable": p.configurable, "enumerable": p.enumerable,
                "isOwn": p.own,
            });
            if let Some(writable) = p.writable {
                item["writable"] = writable.into();
            }
            for (name, value) in [("value", &p.value), ("get", &p.get), ("set", &p.set)] {
                if let Some(value) = value {
                    item[name] = self.remote(value);
                }
            }
            if p.symbol {
                item["symbol"] = json!({ "type": "symbol", "description": p.name });
            }
            out.push(item);
        }
        Ok(json!({ "result": out }))
    }
}
