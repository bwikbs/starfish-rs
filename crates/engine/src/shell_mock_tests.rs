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
    /// `load URL` / `post URL CONTENT-TYPE BODY`, `traverse URL ID` and
    /// `TYPE NODE` (an event), in order.
    log: Vec<String>,
    /// Requests every load of a URL queues.
    on_load: HashMap<String, Vec<HostRequest>>,
    /// What the current document's scripts asked for.
    requests: Vec<HostRequest>,
    submissions: HashMap<NodeId, Url>,
    /// The bodies of the `submissions` that POST.
    posts: HashMap<NodeId, Post>,
    /// Single-line text controls.
    text: HashSet<NodeId>,
    /// Event types whose default is prevented.
    prevent: HashSet<&'static str>,
    /// Page height beyond the 100px window.
    extra: u32,
    scrollers: Vec<(Rect, NodeId)>,
    /// How far each scroller can still scroll.
    budget: HashMap<NodeId, f32>,
    /// `PageInfo::caret` of the next render.
    caret: Option<Rect>,
    /// `move_caret` / `place_caret` move the caret here; `None` = they fail.
    moved_caret: Option<Rect>,
    /// What `delete_forward` returns.
    deletes: bool,
    /// `TYPE KEY` of the key events, in order.
    keys: Vec<String>,
    /// Log `render` too.
    log_renders: bool,
    /// The document changed: the next `advance` says so, once.
    dirty: bool,
}

struct Mock(Rc<RefCell<World>>);

impl Doc for Mock {
    fn render(&self, _: f32, _: f32, _: Range<u32>) -> (Pixmap, PageInfo) {
        let row = |i: u32| Rect {
            x: 0.0,
            y: 20.0 * i as f32,
            width: 100.0,
            height: 20.0,
        };
        let hit = (0..4).map(|i| (row(i), n(i))).collect();
        let mut world = self.0.borrow_mut();
        if world.log_renders {
            world.log.push("render".into());
        }
        let info = PageInfo {
            hit,
            scrollers: world.scrollers.clone(),
            caret: world.caret,
            ..PageInfo::default()
        };
        (Pixmap::new(100, 100 + world.extra).unwrap(), info)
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
    fn event_with(&mut self, node: NodeId, ty: &str, init: &[(&str, &str)]) -> (bool, bool) {
        let mut world = self.0.borrow_mut();
        if let Some((_, key)) = init.iter().find(|(name, _)| *name == "key") {
            world.keys.push(format!("{ty} {key}"));
        }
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
    fn pre_activate(&mut self, _: NodeId) -> Option<Vec<(NodeId, bool)>> {
        None
    }
    fn undo_activation(&mut self, _: NodeId, _: &[(NodeId, bool)]) {}
    fn insert_text(&mut self, _: NodeId, _: &str) -> bool {
        false
    }
    fn delete_backward(&mut self, _: NodeId) -> bool {
        false
    }
    fn delete_forward(&mut self, node: NodeId) -> bool {
        let mut world = self.0.borrow_mut();
        world.log.push(format!("delete_forward {}", node.index()));
        world.deletes
    }
    fn move_caret(&mut self, node: NodeId, to: CaretMove) -> bool {
        let mut world = self.0.borrow_mut();
        world
            .log
            .push(format!("move_caret {} {to:?}", node.index()));
        world.caret = world.moved_caret.or(world.caret);
        world.moved_caret.is_some()
    }
    fn place_caret(&mut self, node: NodeId, (x, y): (f32, f32)) -> bool {
        let mut world = self.0.borrow_mut();
        world
            .log
            .push(format!("place_caret {} {x} {y}", node.index()));
        world.caret = world.moved_caret.or(world.caret);
        world.moved_caret.is_some()
    }
    fn advance(&mut self, _: f32) -> bool {
        std::mem::take(&mut self.0.borrow_mut().dirty)
    }
    fn take_requests(&mut self) -> Vec<HostRequest> {
        std::mem::take(&mut self.0.borrow_mut().requests)
    }
    fn form_request(&self, node: NodeId) -> Option<Submission> {
        let world = self.0.borrow();
        let url = world.submissions.get(&node)?.clone();
        let post = world.posts.get(&node).cloned();
        Some(Submission { url, post, asker: None })
    }
    fn traverse(&mut self, url: &Url, id: Option<u32>, _: bool) -> (bool, bool) {
        self.0
            .borrow_mut()
            .log
            .push(format!("traverse {url} {id:?}"));
        (false, false)
    }
    fn mouse(&mut self, node: NodeId, ty: &str, _: (f32, f32), _: f32) -> (bool, bool) {
        let mut world = self.0.borrow_mut();
        // A pointer `click` logs like a keyboard one (`event`).
        let sep = if ty == "click" { ' ' } else { '@' };
        world.log.push(format!("{ty}{sep}{}", node.index()));
        (world.prevent.contains(ty), false)
    }
    fn pointer_moved(&mut self, left: &[NodeId], entered: &[NodeId], at: (f32, f32), y: f32) -> bool {
        for (nodes, types) in [(left, ["mouseout", "mouseleave"]), (entered, ["mouseover", "mouseenter"])] {
            nodes.first().map(|&n| types.map(|ty| self.mouse(n, ty, at, y)));
        }
        false
    }
    fn focus_moved(&mut self, old: Option<NodeId>, new: Option<NodeId>) -> bool {
        for (node, types) in [(old, ["blur", "focusout"]), (new, ["focus", "focusin"])] {
            node.map(|n| types.map(|ty| self.event(n, ty)));
        }
        false
    }
    fn scroll_by(&mut self, node: NodeId, _: f32, dy: f32) -> bool {
        let mut world = self.0.borrow_mut();
        let left = world.budget.entry(node).or_default();
        if *left <= 0.0 {
            return false;
        }
        *left -= dy.abs();
        world.log.push(format!("scroll_by {} {dy}", node.index()));
        true
    }
}

type MockShell = Shell<Mock, Box<dyn FnMut(&Url, Option<&Post>) -> Result<Mock, String>>>;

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
        Box::new(move |u: &Url, post: Option<&Post>| {
            let mut world = w.borrow_mut();
            world.log.push(match post {
                Some((ty, body)) => format!("post {u} {ty} {}", String::from_utf8_lossy(body)),
                None => format!("load {u}"),
            });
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
/// what it logged, without the pointer leaving the window.
fn request(
    shell: &mut MockShell,
    world: &RefCell<World>,
    requests: Vec<HostRequest>,
) -> Vec<String> {
    world.borrow_mut().requests = requests;
    world.borrow_mut().log.clear();
    idle(shell);
    events(world)
}

fn log(world: &RefCell<World>) -> Vec<String> {
    std::mem::take(&mut world.borrow_mut().log)
}

/// `log` without the pointer events (`TYPE@NODE`).
fn events(world: &RefCell<World>) -> Vec<String> {
    let mut log = log(world);
    log.retain(|l| !l.contains('@'));
    log
}

/// A point over node `i`.
fn over(i: u32) -> Option<(f32, f32)> {
    Some((10.0, 20.0 * i as f32 + 10.0))
}

/// A frame with the pointer at `at`; returns what it logged.
fn point(
    shell: &mut MockShell,
    world: &RefCell<World>,
    at: Option<(f32, f32)>,
    left_down: bool,
) -> Vec<String> {
    frame(
        shell,
        Input {
            mouse: at,
            mouse_clamped: at,
            left_down,
            ..Input::default()
        },
    );
    log(world)
}

#[test]
fn script_navigation() {
    let (mut shell, world) = open(World::default());
    idle(&mut shell);
    let go = |shell: &mut MockShell, r| request(shell, &world, vec![r]);

    let logged = go(&mut shell, HostRequest::Navigate(url("b"), None, false));
    assert_eq!(logged, ["load http://site.test/b"]);
    assert_eq!((shell.history.len(), shell.cur), (2, 1));
    // A fragment of the current document: a history entry, but no load.
    let logged = go(&mut shell, HostRequest::Navigate(url("b#x"), None, false));
    assert_eq!(logged, ["traverse http://site.test/b#x Some(1)"]);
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
        HostRequest::Navigate(url("b"), None, false),
        HostRequest::Navigate(url("c"), None, false),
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
        (url("a").into(), vec![HostRequest::Navigate(url("b"), None, false)]),
        (url("b").into(), vec![HostRequest::Navigate(url("a"), None, false)]),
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
    let to_c = || vec![HostRequest::Navigate(url("c"), None, false)];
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
    assert_eq!(events(&world), ["focus 0", "focusin 0", "click 0"]);
    click(&mut shell, 1);
    assert_eq!(
        events(&world),
        ["blur 0", "focusout 0", "focus 1", "focusin 1", "click 1"]
    );
    // Several requests in a frame: applied in order, one net change.
    let all = vec![HostRequest::Focus(Some(n(2))), HostRequest::Focus(None)];
    assert_eq!(request(&mut shell, &world, all), ["blur 1", "focusout 1"]);

    // A load drops the focus without events; the new document's own
    // `focus()` during the load still counts.
    click(&mut shell, 1);
    let logged = request(&mut shell, &world, vec![HostRequest::Navigate(url("b"), None, false)]);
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
    assert_eq!(events(&world)[3..], ["click 1", "submit 1"]);
    assert_eq!(shell.history.len(), 1);

    world.borrow_mut().prevent.clear();
    click(&mut shell, 1);
    assert_eq!(
        events(&world),
        ["click 1", "submit 1", "load http://site.test/b?q=1"]
    );
    assert_eq!(shell.history, [url("a"), url("b?q=1")]);
    // A cancelled click submits nothing.
    world.borrow_mut().prevent.insert("click");
    click(&mut shell, 1);
    assert_eq!(events(&world), ["focus 1", "focusin 1", "click 1"]);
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
    assert_eq!(events(&world), ["keydown 2", "keypress 2", "keyup 2"]);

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
            "keypress 1",
            "keyup 1",
            "submit 1",
            "load http://site.test/b?q=1"
        ]
    );
    assert_eq!(shell.history, [url("a"), url("b?q=1")]);
}

#[test]
fn pointer_motion_events() {
    let (mut shell, world) = open(World::default());
    idle(&mut shell);
    log(&world);
    // Entering the window.
    assert_eq!(
        point(&mut shell, &world, over(0), false),
        ["mouseover@0", "mouseenter@0", "mousemove@0"]
    );
    assert_eq!(
        point(&mut shell, &world, over(1), false),
        [
            "mouseout@0",
            "mouseleave@0",
            "mouseover@1",
            "mouseenter@1",
            "mousemove@1"
        ]
    );
    // No motion: nothing.
    assert!(point(&mut shell, &world, over(1), false).is_empty());
    // Within the element.
    assert_eq!(
        point(&mut shell, &world, Some((11.0, 30.0)), false),
        ["mousemove@1"]
    );
    // Leaving the window.
    assert_eq!(
        point(&mut shell, &world, None, false),
        ["mouseout@1", "mouseleave@1"]
    );
}

#[test]
fn click_fires_on_release() {
    let (mut shell, world) = open(World::default());
    idle(&mut shell);
    point(&mut shell, &world, over(0), false);
    assert_eq!(
        point(&mut shell, &world, over(0), true),
        ["mousedown@0", "focus 0", "focusin 0"]
    );
    // Holding the button: nothing.
    assert!(point(&mut shell, &world, over(0), true).is_empty());
    assert_eq!(
        point(&mut shell, &world, over(0), false),
        ["mouseup@0", "click 0"]
    );

    // Press on one element, release on another: no click.
    assert_eq!(point(&mut shell, &world, over(0), true), ["mousedown@0"]);
    assert_eq!(
        point(&mut shell, &world, over(1), false),
        [
            "mouseout@0",
            "mouseleave@0",
            "mouseover@1",
            "mouseenter@1",
            "mousemove@1",
            "mouseup@1"
        ]
    );
    // The stale press does not pair with a later release.
    assert_eq!(point(&mut shell, &world, over(1), true)[0], "mousedown@1");
    point(&mut shell, &world, over(1), false);

    // A cancelled `mousedown` does not move the focus; the click still fires.
    world.borrow_mut().prevent.insert("mousedown");
    point(&mut shell, &world, over(2), false);
    assert_eq!(point(&mut shell, &world, over(2), true), ["mousedown@2"]);
    assert_eq!(
        point(&mut shell, &world, over(2), false),
        ["mouseup@2", "click 2"]
    );
    assert_eq!(shell.state.focus, Some(n(1)));
}

#[test]
fn thumb_press_is_not_a_mouse_press() {
    let (mut shell, world) = open(World {
        extra: 100,
        ..World::default()
    });
    idle(&mut shell);
    log(&world);
    // On the thumb, which covers node 0's right end.
    let at = Some((95.0, 10.0));
    assert!(point(&mut shell, &world, at, true).is_empty());
    // Released: the pointer is over the page again, but nothing was pressed.
    assert_eq!(
        point(&mut shell, &world, at, false),
        ["mouseover@0", "mouseenter@0"]
    );
    // The same press off the thumb.
    assert_eq!(
        point(&mut shell, &world, over(0), true)[..2],
        ["mousemove@0", "mousedown@0"]
    );
}

#[test]
fn double_click() {
    let (mut shell, world) = open(World::default());
    idle(&mut shell);
    click(&mut shell, 0);
    log(&world);
    click(&mut shell, 0);
    assert_eq!(
        log(&world),
        ["mousedown@0", "mouseup@0", "click 0", "dblclick@0"]
    );
    // A third click starts over.
    click(&mut shell, 0);
    assert_eq!(log(&world), ["mousedown@0", "mouseup@0", "click 0"]);
    // Too slow.
    frame(
        &mut shell,
        Input {
            mouse: over(0),
            dt: 1.0,
            ..Input::default()
        },
    );
    click(&mut shell, 0);
    assert_eq!(log(&world), ["mousedown@0", "mouseup@0", "click 0"]);
    // Another element.
    click(&mut shell, 1);
    assert!(!log(&world).contains(&"dblclick@1".to_string()));
}

#[test]
fn no_pointer_events_at_stale_nodes_after_a_load() {
    let (mut shell, world) = open(World::default());
    idle(&mut shell);
    point(&mut shell, &world, over(1), true);
    world.borrow_mut().requests = vec![HostRequest::Navigate(url("b"), None, false)];
    assert_eq!(
        point(&mut shell, &world, over(1), true),
        ["load http://site.test/b"]
    );
    // No `mouseout` / `click` for the old document's node 1.
    assert_eq!(
        point(&mut shell, &world, over(1), false),
        ["mouseover@1", "mouseenter@1", "mouseup@1"]
    );
}

#[test]
fn wheel_scrolls_the_innermost_scroller() {
    let rect = |y, height| Rect {
        x: 0.0,
        y,
        width: 100.0,
        height,
    };
    let (mut shell, world) = open(World {
        extra: 100,
        // Node 0 spans rows 0-2, node 1 (inside it) is row 1.
        scrollers: vec![(rect(0.0, 60.0), n(0)), (rect(20.0, 20.0), n(1))],
        budget: HashMap::from([(n(0), 40.0), (n(1), 40.0)]),
        ..World::default()
    });
    idle(&mut shell);
    let mut wheel = |at| {
        let input = Input {
            mouse: at,
            wheel_y: -10.0,
            ..Input::default()
        };
        frame(&mut shell, input);
        let mut log = log(&world);
        log.retain(|l| l.starts_with("scroll_by"));
        (log, shell.scroll)
    };
    assert_eq!(wheel(over(1)), (vec!["scroll_by 1 40".to_string()], 0.0));
    // The inner one is at its limit: the outer one scrolls.
    assert_eq!(wheel(over(1)), (vec!["scroll_by 0 40".to_string()], 0.0));
    // Both are: the page scrolls.
    assert_eq!(wheel(over(1)), (vec![], 40.0));
    // Outside every scroller (page y 110) the page scrolls.
    world.borrow_mut().budget.insert(n(0), 40.0);
    assert_eq!(wheel(over(3)), (vec![], 80.0));
    // Outside the window too.
    assert_eq!(wheel(None), (vec![], 100.0));
}

/// A 1×10 caret at page-space (`x`, `y`).
fn caret(x: f32, y: f32) -> Option<Rect> {
    Some(Rect {
        x,
        y,
        width: 1.0,
        height: 10.0,
    })
}

/// A frame; returns the indices of the pixels that differ from the blank
/// (white) page, i.e. the caret's.
fn shot(shell: &mut MockShell, input: Input) -> Vec<usize> {
    let size = (100, 100);
    let out = shell.frame(&Input { size, ..input });
    let dark = |i: &usize| out.frame[*i] != 0x00FF_FFFF;
    (0..out.frame.len()).filter(dark).collect()
}

/// `shot` of a frame `dt` seconds later.
fn tick(shell: &mut MockShell, dt: f32) -> Vec<usize> {
    shot(
        shell,
        Input {
            dt,
            ..Input::default()
        },
    )
}

/// The pixels of a 1×10 caret at window-space (`x`, `y`).
fn column(x: usize, y: usize) -> Vec<usize> {
    (y..y + 10).map(|row| row * 100 + x).collect()
}

#[test]
fn caret_blinks() {
    let (mut shell, world) = open(World {
        caret: caret(30.0, 40.0),
        ..World::default()
    });
    // Solid on the first frame, off after 0.5s, back after 1s.
    assert_eq!(tick(&mut shell, 0.0), column(30, 40));
    assert_eq!(tick(&mut shell, 0.25), column(30, 40));
    assert!(tick(&mut shell, 0.25).is_empty());
    assert!(tick(&mut shell, 0.25).is_empty());
    assert_eq!(tick(&mut shell, 0.25), column(30, 40));

    // An edit in the "off" phase shows it at once at the new place, and
    // restarts the blink.
    assert!(tick(&mut shell, 0.5).is_empty());
    world.borrow_mut().caret = caret(38.0, 40.0);
    world.borrow_mut().dirty = true;
    assert_eq!(tick(&mut shell, 0.25), column(38, 40));
    assert_eq!(tick(&mut shell, 0.25), column(38, 40));
    assert!(tick(&mut shell, 0.25).is_empty());

    // Focus leaves the control: no caret, in either phase.
    world.borrow_mut().caret = None;
    world.borrow_mut().dirty = true;
    for _ in 0..4 {
        assert!(tick(&mut shell, 0.25).is_empty());
    }
    // And back: solid again.
    world.borrow_mut().caret = caret(30.0, 40.0);
    world.borrow_mut().dirty = true;
    assert_eq!(tick(&mut shell, 0.25), column(30, 40));
}

#[test]
fn caret_follows_the_scroll() {
    let (mut shell, _world) = open(World {
        extra: 100,
        caret: caret(30.0, 150.0),
        ..World::default()
    });
    // The thumb (8px at the right edge) is not white either.
    let caret_px = |shell: &mut MockShell| {
        let mut px = tick(shell, 0.0);
        px.retain(|i| i % 100 < 92);
        px
    };
    // Below the window.
    assert!(caret_px(&mut shell).is_empty());
    shell.scroll = 100.0;
    assert_eq!(caret_px(&mut shell), column(30, 50));
    // Half scrolled out at the bottom: clipped.
    shell.scroll = 55.0;
    assert_eq!(caret_px(&mut shell), column(30, 95)[..5]);
}

#[test]
fn no_caret_no_overlay() {
    let (mut with, _w) = open(World {
        caret: caret(30.0, 40.0),
        ..World::default()
    });
    let (mut without, _w) = open(World::default());
    assert!(tick(&mut without, 0.0).is_empty());
    assert_ne!(tick(&mut with, 0.0), tick(&mut without, 0.0));
    // The "off" half is the page as it is without a caret.
    assert_eq!(tick(&mut with, 0.5), tick(&mut without, 0.5));
    assert_eq!(without.caret_time, 0.0);
}

/// A frame in which `key` goes down; returns what it logged, without the
/// pointer events.
fn press(shell: &mut MockShell, world: &RefCell<World>, key: Key, alt: bool) -> Vec<String> {
    let keys = vec![key];
    frame(
        shell,
        Input {
            keys,
            alt,
            ..Input::default()
        },
    );
    events(world)
}

/// A scrollable page (scrolled by 40) whose nodes 2 and 3 are text controls,
/// with node `focus` focused.
fn editing(focus: u32) -> (MockShell, Rc<RefCell<World>>) {
    let (mut shell, world) = open(World {
        text: HashSet::from([n(2), n(3)]),
        extra: 100,
        ..World::default()
    });
    idle(&mut shell);
    request(&mut shell, &world, vec![HostRequest::Focus(Some(n(focus)))]);
    shell.scroll = 40.0;
    log(&world);
    (shell, world)
}

#[test]
fn caret_keys_move_the_caret() {
    let (mut shell, world) = editing(2);
    let keys = [
        (Key::Left, "Left", "ArrowLeft"),
        (Key::Right, "Right", "ArrowRight"),
        (Key::Home, "Home", "Home"),
        (Key::End, "End", "End"),
    ];
    for (key, to, name) in keys {
        // No `input`: the value did not change.
        assert_eq!(
            press(&mut shell, &world, key, false),
            ["keydown 2", &format!("move_caret 2 {to}"), "keyup 2"]
        );
        let sent = std::mem::take(&mut world.borrow_mut().keys);
        assert_eq!(sent, [format!("keydown {name}"), format!("keyup {name}")]);
        // The page does not scroll.
        assert_eq!(shell.scroll, 40.0);
    }
    // Up / Down move nothing.
    assert_eq!(press(&mut shell, &world, Key::Up, false), ["keydown 2", "keyup 2"]);
    assert_eq!(press(&mut shell, &world, Key::Down, false), ["keydown 2", "keyup 2"]);
    assert_eq!(shell.scroll, 40.0);
    // A cancelled `keydown` moves nothing.
    world.borrow_mut().prevent.insert("keydown");
    assert_eq!(
        press(&mut shell, &world, Key::Left, false),
        ["keydown 2", "keyup 2"]
    );
}

#[test]
fn delete_key_deletes_forward() {
    let (mut shell, world) = editing(2);
    world.borrow_mut().deletes = true;
    assert_eq!(
        press(&mut shell, &world, Key::Delete, false),
        ["keydown 2", "beforeinput 2", "delete_forward 2", "input 2", "keyup 2"]
    );
    assert_eq!(world.borrow().keys, ["keydown Delete", "keyup Delete"]);
    // Nothing after the caret: no `input`.
    world.borrow_mut().deletes = false;
    assert_eq!(
        press(&mut shell, &world, Key::Delete, false),
        ["keydown 2", "beforeinput 2", "delete_forward 2", "keyup 2"]
    );
    world.borrow_mut().prevent.insert("keydown");
    assert_eq!(
        press(&mut shell, &world, Key::Delete, false),
        ["keydown 2", "keyup 2"]
    );
}

#[test]
fn editing_keys_outside_a_text_control() {
    // Node 1 is no text control.
    let (mut shell, world) = editing(1);
    let told = ["keydown 1", "keyup 1"];
    assert_eq!(press(&mut shell, &world, Key::Left, false), told);
    assert_eq!(press(&mut shell, &world, Key::Right, false), told);
    assert_eq!(shell.scroll, 40.0);
    // Home / End scroll the page, if it lets them (E153-M3).
    assert_eq!(press(&mut shell, &world, Key::End, false), told);
    assert_eq!(shell.scroll, 100.0);
    world.borrow_mut().prevent.insert("keydown");
    assert_eq!(press(&mut shell, &world, Key::Home, false), told);
    assert_eq!(shell.scroll, 100.0);
    world.borrow_mut().prevent.clear();
    assert_eq!(press(&mut shell, &world, Key::Home, false), told);
    assert_eq!(shell.scroll, 0.0);
    // Delete is reported like Backspace, and edits nothing.
    assert_eq!(
        press(&mut shell, &world, Key::Delete, false),
        ["keydown 1", "delete_forward 1", "keyup 1"]
    );
    // Nothing focused: no key events at all.
    request(&mut shell, &world, vec![HostRequest::Focus(None)]);
    assert!(press(&mut shell, &world, Key::Delete, false).is_empty());
    assert!(press(&mut shell, &world, Key::End, false).is_empty());
    assert_eq!(shell.scroll, 100.0);
}

#[test]
fn alt_left_in_a_text_control_is_history_back() {
    let (mut shell, world) = editing(2);
    request(&mut shell, &world, vec![HostRequest::Navigate(url("b"), None, false)]);
    request(&mut shell, &world, vec![HostRequest::Focus(Some(n(2)))]);
    assert_eq!(
        press(&mut shell, &world, Key::Left, true),
        ["load http://site.test/a"]
    );
    assert_eq!(shell.cur, 0);
    request(&mut shell, &world, vec![HostRequest::Focus(Some(n(2)))]);
    assert_eq!(
        press(&mut shell, &world, Key::Right, true),
        ["load http://site.test/b"]
    );
    // At the end of the history: still no caret move.
    request(&mut shell, &world, vec![HostRequest::Focus(Some(n(2)))]);
    assert!(press(&mut shell, &world, Key::Right, true).is_empty());
    assert!(world.borrow().keys.is_empty());
}

#[test]
fn click_places_the_caret() {
    let (mut shell, world) = editing(3);
    world.borrow_mut().log_renders = true;
    // Press and release at a window point; returns what the press logged.
    let mut down = |at| {
        let mut logged = point(&mut shell, &world, at, true);
        point(&mut shell, &world, at, false);
        logged.retain(|l| !l.contains('@'));
        (logged, shell.state.focus)
    };
    // Scrolled by 40, window y 30 is page y 70: node 3, which has the focus.
    // The caret does not move, so nothing is rendered.
    assert_eq!(down(over(1)).0, ["place_caret 3 10 70"]);
    world.borrow_mut().moved_caret = caret(38.0, 60.0);
    assert_eq!(down(over(1)).0, ["place_caret 3 10 70", "render"]);

    // Node 2 (page y 50) is not focused: it is rendered focused first.
    let focused = ["blur 3", "focusout 3", "focus 2", "focusin 2", "render"];
    let mut placed = focused.to_vec();
    placed.extend(["place_caret 2 10 50", "render"]);
    assert_eq!(down(over(0)).0, placed);
    // The same when the caret is already there.
    down(over(1));
    world.borrow_mut().moved_caret = None;
    assert_eq!(down(over(0)).0[4..], ["render", "place_caret 2 10 50"]);

    // Not in a non-text element: node 1 at page y 30, once scrolled back.
    world.borrow_mut().log_renders = false;
    world.borrow_mut().prevent.insert("mousedown");
    // A cancelled `mousedown` neither focuses nor places.
    assert_eq!(down(over(1)), (vec![], Some(n(2))));
}

#[test]
fn click_outside_a_text_control_places_nothing() {
    let (mut shell, world) = editing(2);
    // Window y 10 is page y 50 (node 2); y 70 is page y 110: nothing.
    let logged = point(&mut shell, &world, Some((10.0, 70.0)), true);
    assert_eq!(logged, ["blur 2", "focusout 2"]);
    point(&mut shell, &world, None, false);
    shell.scroll = 0.0;
    // Node 1 is focusable, but no text control.
    let logged = point(&mut shell, &world, over(1), true);
    assert_eq!(logged[3..], ["mousedown@1", "focus 1", "focusin 1"]);
}

#[test]
fn no_placement_when_the_focus_moves_on() {
    let (mut shell, world) = editing(3);
    // A script takes the focus in the frame of the press.
    world.borrow_mut().requests = vec![HostRequest::Focus(Some(n(1)))];
    let logged = point(&mut shell, &world, over(1), true);
    let moved = [
        "mousedown@3",
        "blur 3",
        "focusout 3",
        "focus 1",
        "focusin 1",
    ];
    assert_eq!(logged[3..], moved);
    assert_eq!(shell.state.focus, Some(n(1)));
    point(&mut shell, &world, None, false);
    log(&world);
    // A reload in that frame, after which the new document focuses the node
    // of the same number: it is not the control that was pressed.
    let focus = vec![HostRequest::Focus(Some(n(2)))];
    world.borrow_mut().on_load.insert(url("a").into(), focus);
    shell.scroll = 40.0;
    frame(
        &mut shell,
        Input {
            mouse: over(0),
            left_down: true,
            keys: vec![Key::F5],
            ..Input::default()
        },
    );
    assert_eq!(
        log(&world)[3..],
        [
            "mousedown@2",
            "load http://site.test/a",
            "focus 2",
            "focusin 2"
        ]
    );
}

#[test]
fn caret_move_restarts_the_blink() {
    let (mut shell, world) = open(World {
        text: HashSet::from([n(2)]),
        caret: caret(30.0, 40.0),
        ..World::default()
    });
    idle(&mut shell);
    request(&mut shell, &world, vec![HostRequest::Focus(Some(n(2)))]);
    // In the "off" phase.
    assert!(tick(&mut shell, 0.5).is_empty());
    world.borrow_mut().moved_caret = caret(22.0, 40.0);
    let left = Input {
        keys: vec![Key::Left],
        dt: 0.25,
        ..Input::default()
    };
    // At the new place in the frame of the key, and solid.
    assert_eq!(shot(&mut shell, left.clone()), column(22, 40));
    assert_eq!(tick(&mut shell, 0.25), column(22, 40));
    assert!(tick(&mut shell, 0.25).is_empty());
    // A move that fails (the caret is at the edge) leaves the blink alone.
    world.borrow_mut().moved_caret = None;
    assert!(shot(&mut shell, left).is_empty());
    // A click that moves it restarts it too.
    world.borrow_mut().moved_caret = caret(30.0, 40.0);
    let at = Input {
        mouse: over(2),
        left_down: true,
        ..Input::default()
    };
    assert_eq!(shot(&mut shell, at), column(30, 40));
}

fn push(name: &str, id: u32) -> HostRequest {
    HostRequest::PushState {
        url: url(name),
        replace: false,
        id,
        jump: false,
    }
}

/// (the history's URLs as file names, `cur`).
fn entries(shell: &MockShell) -> (Vec<&str>, usize) {
    let names = shell.history.iter().map(|e| &e.url.as_str()[17..]);
    (names.collect(), shell.cur)
}

/// A shell on `a` that pushed `a1` (state 1) and `a2` (state 2).
fn pushed() -> (MockShell, Rc<RefCell<World>>) {
    let (mut shell, world) = open(World::default());
    idle(&mut shell);
    let both = vec![push("a1", 1), push("a2", 2)];
    assert!(request(&mut shell, &world, both).is_empty());
    assert_eq!(entries(&shell), (vec!["a", "a1", "a2"], 2));
    (shell, world)
}

#[test]
fn push_state_adds_entries_without_loading() {
    let (mut shell, world) = pushed();
    // Back and forward inside the document: told, not loaded.
    assert_eq!(
        press(&mut shell, &world, Key::Left, true),
        ["traverse http://site.test/a1 Some(1)"]
    );
    assert_eq!(
        press(&mut shell, &world, Key::Left, true),
        ["traverse http://site.test/a None"]
    );
    assert_eq!(entries(&shell), (vec!["a", "a1", "a2"], 0));
    assert_eq!(
        press(&mut shell, &world, Key::Right, true),
        ["traverse http://site.test/a1 Some(1)"]
    );
    assert_eq!(shell.cur, 1);
    // A push after going back drops the forward entries.
    assert!(request(&mut shell, &world, vec![push("a3", 3)]).is_empty());
    assert_eq!(entries(&shell), (vec!["a", "a1", "a3"], 2));
    assert!(press(&mut shell, &world, Key::Right, true).is_empty());
}

#[test]
fn replace_state_rewrites_the_current_entry() {
    let (mut shell, world) = pushed();
    let replace = HostRequest::PushState {
        url: url("a9"),
        replace: true,
        id: 9,
        jump: false,
    };
    assert!(request(&mut shell, &world, vec![replace]).is_empty());
    assert_eq!(entries(&shell), (vec!["a", "a1", "a9"], 2));
    assert_eq!(
        press(&mut shell, &world, Key::Left, true),
        ["traverse http://site.test/a1 Some(1)"]
    );
    assert_eq!(
        press(&mut shell, &world, Key::Right, true),
        ["traverse http://site.test/a9 Some(9)"]
    );
}

#[test]
fn script_history_go_within_and_across_documents() {
    let (mut shell, world) = pushed();
    let go = |shell: &mut MockShell, n| request(shell, &world, vec![HostRequest::HistoryGo(n)]);
    assert_eq!(go(&mut shell, -1), ["traverse http://site.test/a1 Some(1)"]);
    assert_eq!(go(&mut shell, 1), ["traverse http://site.test/a2 Some(2)"]);

    // Another document, and back into the entries of the first: that
    // document is gone, so each of them loads once, without its state.
    let to_b = vec![HostRequest::Navigate(url("b"), None, false)];
    assert_eq!(
        request(&mut shell, &world, to_b),
        ["load http://site.test/b"]
    );
    assert_eq!(go(&mut shell, -1), ["load http://site.test/a2"]);
    assert_eq!(go(&mut shell, -1), ["load http://site.test/a1"]);
    assert_eq!(go(&mut shell, 1), ["load http://site.test/a2"]);
    assert_eq!(entries(&shell), (vec!["a", "a1", "a2", "b"], 2));
    assert_eq!(shell.history[2].state, None);
    // What the reloaded document pushes is its own again.
    assert!(request(&mut shell, &world, vec![push("a4", 4)]).is_empty());
    assert_eq!(go(&mut shell, -1), ["traverse http://site.test/a2 None"]);
}

#[test]
fn push_state_is_no_navigation() {
    let on_load = HashMap::from([(url("a").into(), vec![push("a1", 1)])]);
    let (mut shell, world) = open(World {
        on_load,
        ..World::default()
    });
    // Not counted against the redirect budget.
    for _ in 0..2 * REDIRECTS {
        world.borrow_mut().requests = vec![push("a1", 1)];
        idle(&mut shell);
    }
    assert_eq!(shell.redirects, 0);
    // Does not block a navigation queued in the same frame.
    let both = vec![push("a2", 2), HostRequest::Navigate(url("b"), None, false)];
    assert_eq!(
        request(&mut shell, &world, both),
        ["load http://site.test/b"]
    );
    assert_eq!(shell.history.last().unwrap(), &url("b"));
    assert_eq!(shell.history[shell.cur - 1], url("a2"));
}

#[test]
fn fragment_entries_are_traversed() {
    let (mut shell, world) = open(World::default());
    idle(&mut shell);
    let to_x = vec![HostRequest::Navigate(url("a#x"), None, false)];
    // The page is told of the entry it got (E153-M4).
    let told = ["traverse http://site.test/a#x Some(1)"];
    assert_eq!(request(&mut shell, &world, to_x), told);
    assert_eq!(entries(&shell), (vec!["a", "a#x"], 1));
    assert_eq!(
        press(&mut shell, &world, Key::Left, true),
        ["traverse http://site.test/a None"]
    );
    assert_eq!(
        press(&mut shell, &world, Key::Right, true),
        ["traverse http://site.test/a#x Some(1)"]
    );
}

#[test]
fn f5_reloads_a_pushed_entry() {
    let (mut shell, world) = pushed();
    assert_eq!(
        press(&mut shell, &world, Key::F5, false),
        ["load http://site.test/a2"]
    );
    assert_eq!(entries(&shell), (vec!["a", "a1", "a2"], 2));
    // Its neighbours belong to the discarded document.
    assert_eq!(
        press(&mut shell, &world, Key::Left, true),
        ["load http://site.test/a1"]
    );
}

#[test]
fn untitled_page_title_follows_the_url() {
    let (mut shell, world) = open(World::default());
    let mut title = |requests| {
        world.borrow_mut().requests = requests;
        let size = (100, 100);
        shell
            .frame(&Input {
                size,
                ..Input::default()
            })
            .title
    };
    assert_eq!(title(vec![]).unwrap(), "http://site.test/a — starfish");
    assert_eq!(title(vec![]), None);
    let pushed = title(vec![push("a1", 1)]);
    assert_eq!(pushed.unwrap(), "http://site.test/a1 — starfish");
    assert_eq!(title(vec![]), None);
}

#[test]
fn post_submission() {
    let body = (
        "application/x-www-form-urlencoded".to_string(),
        b"q=1".to_vec(),
    );
    let (mut shell, world) = open(World {
        submissions: HashMap::from([(n(1), url("b")), (n(2), url("b#x"))]),
        posts: HashMap::from([(n(1), body.clone()), (n(2), body)]),
        ..World::default()
    });
    idle(&mut shell);
    world.borrow_mut().prevent.insert("submit");
    click(&mut shell, 1);
    assert_eq!(events(&world)[3..], ["click 1", "submit 1"]);
    world.borrow_mut().prevent.clear();

    let post = "post http://site.test/b application/x-www-form-urlencoded q=1";
    click(&mut shell, 1);
    assert_eq!(events(&world), ["click 1", "submit 1", post]);
    assert_eq!(entries(&shell), (vec!["a", "b"], 1));
    // Back and forward: the result is fetched again with GET.
    assert_eq!(
        press(&mut shell, &world, Key::Left, true),
        ["load http://site.test/a"]
    );
    assert_eq!(
        press(&mut shell, &world, Key::Right, true),
        ["load http://site.test/b"]
    );

    // A POST to the current URL loads, as does one to a fragment of it.
    click(&mut shell, 1);
    assert_eq!(events(&world)[2..], ["click 1", "submit 1", post]);
    assert_eq!(entries(&shell), (vec!["a", "b"], 1));
    click(&mut shell, 2);
    let post = post.replace("/b ", "/b#x ");
    assert_eq!(events(&world)[2..], ["click 2", "submit 2", &post]);
    assert_eq!(entries(&shell), (vec!["a", "b", "b#x"], 2));
    // The entries are different documents.
    assert_eq!(
        press(&mut shell, &world, Key::Left, true),
        ["load http://site.test/b"]
    );
}
