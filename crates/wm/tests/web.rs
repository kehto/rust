//! Replay the sequence in web.mjs against the Rust service.

use kehto_wm::*;
use serde_json::{Value, json};
use std::cell::RefCell;

struct Record<'a>(&'a RefCell<Vec<Value>>);

fn rect_json(rect: Rect) -> Value {
    json!({ "x": number(rect.x), "y": number(rect.y), "w": number(rect.w), "h": number(rect.h) })
}

// JSON.stringify prints a whole number without the trailing ".0".
fn number(value: f64) -> Value {
    serde_json::from_str(&value.to_string()).unwrap()
}

fn label(id: WorkspaceId) -> Value {
    match id {
        WorkspaceId::Number(n) => number(n),
        WorkspaceId::Label(label) => Value::String(label),
    }
}

impl WmHostHooks for Record<'_> {
    fn on_window_created(&mut self, id: &str, rect: Rect) {
        self.0
            .borrow_mut()
            .push(json!(["create", id, rect_json(rect)]));
    }

    fn on_window_destroyed(&mut self, id: &str) {
        self.0.borrow_mut().push(json!(["close", id]));
    }

    fn on_window_moved(&mut self, id: &str, from: Rect, to: Rect) {
        self.0
            .borrow_mut()
            .push(json!(["move", id, rect_json(from), rect_json(to)]));
    }

    fn select_layout(&mut self, name: &str) {
        self.0.borrow_mut().push(json!(["select", name]));
    }
}

struct ExplicitPassOnly;

impl LayoutStrategy for ExplicitPassOnly {
    fn arrange(&self, _: &[WindowState], _: Rect) -> Vec<WindowPlacement> {
        panic!("window lifecycle started a layout pass");
    }
}

fn snapshot<H, S>(wm: &mut WmService<H, S>) -> Value {
    let state = wm.state().get();
    let workspaces = wm
        .workspace()
        .list()
        .into_iter()
        .map(|w| json!({"id": label(w.id), "windowCount": w.window_count}))
        .collect::<Vec<_>>();
    json!([{
        "focusedWindowId": state.focused_window_id,
        "activeWorkspace": label(state.active_workspace)
    }, workspaces])
}

#[test]
fn web_lifecycle() {
    let notifications = RefCell::new(Vec::new());
    let mut wm =
        create_wm_service(WmOptions::new(Record(&notifications)).with_strategy(ExplicitPassOnly));
    let mut snapshots = vec![snapshot(&mut wm)];
    let notes = WindowOptions::new("Notes", "editor");
    let first = wm.window().create(notes.clone()).unwrap();
    let second = wm
        .window()
        .create(WindowOptions {
            iframe_src: Some("about:blank".into()),
            ..notes.clone()
        })
        .unwrap();
    wm.window().focus(&first);
    wm.window().move_to(&second, "mail");
    wm.window().move_to("missing", "mail");
    snapshots.push(snapshot(&mut wm));
    wm.workspace().switch("mail");
    wm.window().close(&second);
    wm.window().close(&second);
    snapshots.push(snapshot(&mut wm));
    wm.window().close(&first);
    snapshots.push(snapshot(&mut wm));
    wm.window().focus("external");
    wm.workspace().switch(3.5);
    wm.window().create(notes.clone()).unwrap();
    snapshots.push(snapshot(&mut wm));
    wm.destroy();
    snapshots.push(snapshot(&mut wm));
    wm.window().create(notes).unwrap();
    snapshots.push(snapshot(&mut wm));

    let actual = json!({"notifications": notifications, "snapshots": snapshots});
    let reference: Value = serde_json::from_str(include_str!("web.json")).unwrap();
    assert_eq!(actual, reference);
}

#[test]
fn identity_strategy_retains_minimized_and_fractional_geometry() {
    let mut wm = create_wm_service(WmOptions::new(()));
    let rect = Rect {
        x: -0.5,
        y: 1.25,
        w: 42.0,
        h: 31.0,
    };
    let id = wm.window().create(WindowOptions::default()).unwrap();
    let windows = [WindowState {
        id: id.clone(),
        focused: false,
        minimized: true,
        rect,
    }];
    assert_eq!(
        wm.strategy().arrange(&windows, Rect::default()),
        [WindowPlacement {
            id: id.clone(),
            rect
        }]
    );
    assert!(wm.strategy().arrange(&[], rect).is_empty());
    let original = wm.state().get();
    wm.workspace().switch(7);
    let numeric = wm.state().get();
    wm.workspace().switch(String::from("7"));
    assert_eq!(original.active_workspace, WorkspaceId::Number(0.0));
    assert_ne!(numeric, wm.state().get());
    ().select_layout("host");
    wm.window().move_to(&id, 1);
    wm.window().focus(&id);
    wm.window().close(&id);
    wm.window().move_to(&id, 1);
    assert_eq!(wm.workspace().list()[0].window_count, 0);
}
