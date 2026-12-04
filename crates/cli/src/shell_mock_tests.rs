//! Tests of what `Shell` does with script requests, focus changes and form
//! submissions (E81-M4), against a scripted `Doc`: nothing real is rendered.

use super::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// What the mock documents do and what happened to them. Elements are rows:
/// node `i` is the 100×20 box at y = 20·i, and is focusable.
#[derive(Default)]
struct World {
    /// `load URL` and `TYPE NODE` (an event), in order.
    log: Vec<String>,
    /// Requests every load of a URL queues.
    on_load: HashMap<String, Vec<HostRequest>>,
    /// What the current document's scripts asked for.
    requests: Vec<HostRequest>,
    submissions: HashMap<NodeId, Url>,
    /// Single-line text controls.
    text: HashSet<NodeId>,
    /// Event types whose default is prevented.
    prevent: HashSet<&'static str>,
}

struct Mock(Rc<RefCell<World>>);

impl Doc for Mock {
    fn render(&self, _: f32, _: f32) -> (Pixmap, PageInfo) {
        let row = |i: u32| Rect {
            x: 0.0,
            y: 20.0 * i as f32,
            width: 100.0,
            height: 20.0,
        };
        let hit = (0..4).map(|i| (row(i), n(i))).collect();
        let info = PageInfo {
            hit,
            ..PageInfo::default()
        };
        (Pixmap::new(100, 100).unwrap(), info)
    }
    fn set_interaction(&mut self, _: Interaction) -> bool {
        false
    }
    fn focusable_ancestor(&self, node: NodeId) -> Option<NodeId> {
        Some(node)
    }
    fn fragment_target(&self, _: &str) -> Option<NodeId> {
        None
    }
    fn next_focusable(&self, _: Option<NodeId>, _: bool) -> Option<NodeId> {
        None
    }
    fn event_with(&mut self, node: NodeId, ty: &str, _: &[(&str, &str)]) -> (bool, bool) {
        let mut world = self.0.borrow_mut();
        world.log.push(format!("{ty} {}", node.index()));
        (world.prevent.contains(ty), false)
    }
    fn activation_target(&self, _: NodeId) -> Option<NodeId> {
        None
    }
    fn text_control(&self, node: NodeId) -> Option<bool> {
        self.0.borrow().text.contains(&node).then_some(false)
    }
    fn activate(&mut self, _: NodeId) -> bool {
        false
    }
    fn insert_text(&mut self, _: NodeId, _: &str) -> bool {
        false
    }
    fn delete_backward(&mut self, _: NodeId) -> bool {
        false
    }
    fn advance(&mut self, _: f32) -> bool {
        false
    }
    fn take_requests(&mut self) -> Vec<HostRequest> {
        std::mem::take(&mut self.0.borrow_mut().requests)
    }
    fn form_submission(&self, node: NodeId) -> Option<Url> {
        self.0.borrow().submissions.get(&node).cloned()
    }
}

type MockShell = Shell<Mock, Box<dyn FnMut(&Url) -> Result<Mock, String>>>;

fn n(i: u32) -> NodeId {
    NodeId::from_index(i)
}

fn url(name: &str) -> Url {
    Url::parse(&format!("http://site.test/{name}")).unwrap()
}

/// A shell on `a`, before its first frame.
fn open(world: World) -> (MockShell, Rc<RefCell<World>>) {
    let world = Rc::new(RefCell::new(world));
    let w = world.clone();
    let shell = Shell::new(
        url("a"),
        Box::new(move |u: &Url| {
            let mut world = w.borrow_mut();
            world.log.push(format!("load {u}"));
            world.requests = world.on_load.get(u.as_str()).cloned().unwrap_or_default();
            Ok(Mock(w.clone()))
        }) as _,
    );
    (shell.unwrap(), world)
}

fn frame(shell: &mut MockShell, input: Input) {
    let size = (100, 100);
    shell.frame(&Input { size, ..input });
}

fn idle(shell: &mut MockShell) {
    frame(shell, Input::default());
}

/// Press and release on node `i`.
fn click(shell: &mut MockShell, i: u32) {
    let at = Some((10.0, 20.0 * i as f32 + 10.0));
    for left_down in [true, false] {
        frame(
            shell,
            Input {
                mouse: at,
                mouse_clamped: at,
                left_down,
                ..Input::default()
            },
        );
    }
}

fn enter(shell: &mut MockShell) {
    let keys = vec![Key::Enter];
    frame(
        shell,
        Input {
            keys,
            ..Input::default()
        },
    );
}

/// Run a frame in which the document's scripts ask for `requests`; returns
/// what it logged.
fn request(
    shell: &mut MockShell,
    world: &RefCell<World>,
    requests: Vec<HostRequest>,
) -> Vec<String> {
    world.borrow_mut().requests = requests;
    world.borrow_mut().log.clear();
    idle(shell);
    log(world)
}

fn log(world: &RefCell<World>) -> Vec<String> {
    std::mem::take(&mut world.borrow_mut().log)
}

#[test]
fn script_navigation() {
    let (mut shell, world) = open(World::default());
    idle(&mut shell);
    let go = |shell: &mut MockShell, r| request(shell, &world, vec![r]);

    let logged = go(&mut shell, HostRequest::Navigate(url("b")));
    assert_eq!(logged, ["load http://site.test/b"]);
    assert_eq!((shell.history.len(), shell.cur), (2, 1));
    // A fragment of the current document: a history entry, but no load.
    assert!(go(&mut shell, HostRequest::Navigate(url("b#x"))).is_empty());
    assert_eq!((shell.history.len(), shell.cur), (3, 2));
    let logged = go(&mut shell, HostRequest::Reload);
    assert_eq!(logged, ["load http://site.test/b#x"]);
    assert_eq!((shell.history.len(), shell.cur), (3, 2));

    let logged = go(&mut shell, HostRequest::HistoryGo(-2));
    assert_eq!(logged, ["load http://site.test/a"]);
    assert_eq!(shell.cur, 0);
    let logged = go(&mut shell, HostRequest::HistoryGo(1));
    assert_eq!(logged, ["load http://site.test/b"]);
    assert_eq!(shell.cur, 1);
    // Out of range: ignored.
    assert!(go(&mut shell, HostRequest::HistoryGo(2)).is_empty());
    assert!(go(&mut shell, HostRequest::HistoryGo(-2)).is_empty());
    assert_eq!((shell.history.len(), shell.cur), (3, 1));
}

#[test]
fn one_script_navigation_per_frame() {
    let (mut shell, world) = open(World::default());
    idle(&mut shell);
    let both = vec![
        HostRequest::Navigate(url("b")),
        HostRequest::Navigate(url("c")),
    ];
    assert_eq!(
        request(&mut shell, &world, both),
        ["load http://site.test/b"]
    );
    idle(&mut shell);
    assert_eq!(shell.history, [url("a"), url("b")]);
}

#[test]
fn redirect_loop_stops() {
    let on_load = HashMap::from([
        (url("a").into(), vec![HostRequest::Navigate(url("b"))]),
        (url("b").into(), vec![HostRequest::Navigate(url("a"))]),
    ]);
    let (mut shell, world) = open(World {
        on_load,
        ..World::default()
    });
    for _ in 0..100 {
        idle(&mut shell);
    }
    // The first load, then the budget.
    assert_eq!(log(&world).len(), 1 + REDIRECTS as usize);
    // Script navigations are ignored until user input renews it.
    let to_c = || vec![HostRequest::Navigate(url("c"))];
    assert!(request(&mut shell, &world, to_c()).is_empty());
    click(&mut shell, 0);
    assert_eq!(
        request(&mut shell, &world, to_c()),
        ["load http://site.test/c"]
    );
}

#[test]
fn focus_events() {
    let on_load = HashMap::from([(url("b").into(), vec![HostRequest::Focus(Some(n(3)))])]);
    let (mut shell, world) = open(World {
        on_load,
        ..World::default()
    });
    idle(&mut shell);
    let logged = request(&mut shell, &world, vec![HostRequest::Focus(Some(n(2)))]);
    assert_eq!(logged, ["focus 2", "focusin 2"]);
    assert_eq!((shell.state.focus, shell.ring), (Some(n(2)), None));
    let logged = request(&mut shell, &world, vec![HostRequest::Focus(None)]);
    assert_eq!(logged, ["blur 2", "focusout 2"]);
    assert_eq!(shell.state.focus, None);

    click(&mut shell, 0);
    assert_eq!(log(&world), ["click 0", "focus 0", "focusin 0"]);
    click(&mut shell, 1);
    assert_eq!(
        log(&world),
        ["click 1", "blur 0", "focusout 0", "focus 1", "focusin 1"]
    );
    // Several requests in a frame: applied in order, one net change.
    let all = vec![HostRequest::Focus(Some(n(2))), HostRequest::Focus(None)];
    assert_eq!(request(&mut shell, &world, all), ["blur 1", "focusout 1"]);

    // A load drops the focus without events; the new document's own
    // `focus()` during the load still counts.
    click(&mut shell, 1);
    let logged = request(&mut shell, &world, vec![HostRequest::Navigate(url("b"))]);
    assert_eq!(logged, ["load http://site.test/b"]);
    assert_eq!(shell.state.focus, None);
    idle(&mut shell);
    assert_eq!(log(&world), ["focus 3", "focusin 3"]);
}

#[test]
fn click_submits_a_form() {
    let (mut shell, world) = open(World {
        submissions: HashMap::from([(n(1), url("b?q=1"))]),
        ..World::default()
    });
    idle(&mut shell);
    world.borrow_mut().prevent.insert("submit");
    click(&mut shell, 1);
    assert_eq!(log(&world)[1..3], ["click 1", "submit 1"]);
    assert_eq!(shell.history.len(), 1);

    world.borrow_mut().prevent.clear();
    click(&mut shell, 1);
    assert_eq!(
        log(&world),
        ["click 1", "submit 1", "load http://site.test/b?q=1"]
    );
    assert_eq!(shell.history, [url("a"), url("b?q=1")]);
    // A cancelled click submits nothing.
    world.borrow_mut().prevent.insert("click");
    click(&mut shell, 1);
    assert_eq!(log(&world), ["click 1", "focus 1", "focusin 1"]);
}

#[test]
fn enter_in_a_text_input_submits() {
    let (mut shell, world) = open(World {
        submissions: HashMap::from([(n(1), url("b?q=1"))]),
        text: HashSet::from([n(1), n(2)]),
        ..World::default()
    });
    idle(&mut shell);
    // A text input outside a form: the key events only.
    click(&mut shell, 2);
    log(&world);
    enter(&mut shell);
    assert_eq!(log(&world), ["keydown 2", "keyup 2"]);

    // A cancelled `keydown` submits nothing.
    request(&mut shell, &world, vec![HostRequest::Focus(Some(n(1)))]);
    world.borrow_mut().prevent.insert("keydown");
    enter(&mut shell);
    assert_eq!(log(&world), ["keydown 1", "keyup 1"]);
    world.borrow_mut().prevent.clear();
    enter(&mut shell);
    assert_eq!(
        log(&world),
        [
            "keydown 1",
            "keyup 1",
            "submit 1",
            "load http://site.test/b?q=1"
        ]
    );
    assert_eq!(shell.history, [url("a"), url("b?q=1")]);
}
