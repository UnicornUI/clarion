use clarion_config::{Action, Config, MruFilter, MruScope};
use smithay::desktop::Window;

use super::Fixture;

fn create_window(f: &mut Fixture, client: super::client::ClientId, app_id: &str) -> Window {
    let window = f.client(client).create_window();
    window.set_app_id(app_id);
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let window = f.client(client).window(&surface);
    window.attach_new_buffer();
    window.set_size(200, 150);
    window.ack_last_and_commit();
    f.double_roundtrip(client);
    f.clarion().layout.active_window().unwrap().window.clone()
}

fn id_of(f: &mut Fixture, window: &Window) -> u64 {
    f.clarion()
        .layout
        .windows()
        .find(|(_, mapped)| &mapped.window == window)
        .expect("window is in the layout")
        .1
        .id()
        .get()
}

fn focus(f: &mut Fixture, window: &Window) {
    let id = id_of(f, window);
    f.clarion_state().do_action(Action::FocusWindow(id), false);
    f.clarion_state().update_keyboard_focus();
    f.clarion_complete_animations();
}

fn previous(f: &mut Fixture, scope: MruScope, filter: MruFilter) {
    f.clarion_state()
        .do_action(Action::FocusWindowPrevious(scope, filter), false);
    f.clarion_state().update_keyboard_focus();
    f.clarion_complete_animations();
}

fn focused_is(f: &mut Fixture, window: &Window) -> bool {
    f.clarion()
        .layout
        .focus()
        .is_some_and(|mapped| &mapped.window == window)
}

/// Workspace 1: `a` (app-a) and `b` (app-b). Workspace 2: `c` (app-a).
///
/// The MRU order is built by the caller; the debounce is disabled so focus
/// timestamps update immediately.
fn setup() -> (Fixture, Window, Window, Window) {
    let mut config = Config::default();
    config.layout.auto_stack_new_windows = false;
    config.recent_windows.debounce_ms = 0;

    let mut f = Fixture::with_config(config);
    f.add_output(1, (1280, 800));
    let client = f.add_client();

    // Keep the first workspace alive with two windows before moving to the tail.
    let a = create_window(&mut f, client, "app-a");
    let b = create_window(&mut f, client, "app-b");

    let output = f.clarion_output(1);
    f.clarion()
        .layout
        .monitor_for_output_mut(&output)
        .unwrap()
        .add_workspace_bottom();
    f.clarion().layout.switch_workspace(1, false);
    let c = create_window(&mut f, client, "app-a");
    f.clarion().layout.switch_workspace(0, false);

    (f, a, b, c)
}

#[test]
fn previous_window_honours_the_workspace_scope() {
    let (mut f, a, b, c) = setup();

    // MRU: c (workspace 2) is the most recent window other than a.
    focus(&mut f, &c);
    focus(&mut f, &a);

    previous(&mut f, MruScope::Workspace, MruFilter::All);
    eprintln!("after = {:?}", f.clarion().layout.focus().map(|m| m.id().get()));
    assert!(
        focused_is(&mut f, &b),
        "workspace scope must skip the window on the other workspace"
    );

    // The same MRU with the default scope crosses workspaces.
    focus(&mut f, &c);
    focus(&mut f, &a);
    previous(&mut f, MruScope::All, MruFilter::All);
    assert!(
        focused_is(&mut f, &c),
        "the default scope must pick the most recent window on any workspace"
    );
}

#[test]
fn previous_window_honours_the_app_id_filter() {
    let (mut f, a, b, c) = setup();

    // MRU: a (current), b (app-b), c (app-a).
    focus(&mut f, &c);
    focus(&mut f, &b);
    focus(&mut f, &a);

    previous(&mut f, MruScope::All, MruFilter::All);
    assert!(focused_is(&mut f, &b), "without a filter b is the previous window");

    // Same MRU, but only app-a windows are considered: b is skipped.
    focus(&mut f, &c);
    focus(&mut f, &b);
    focus(&mut f, &a);
    previous(&mut f, MruScope::All, MruFilter::AppId);
    assert!(
        focused_is(&mut f, &c),
        "the app-id filter must skip the other application"
    );
}

#[test]
fn previous_window_with_no_matching_candidate_keeps_focus() {
    let (mut f, a, b, c) = setup();

    // MRU: a (current), b (app-b, workspace 1), c (app-a, workspace 2).
    focus(&mut f, &c);
    focus(&mut f, &b);
    focus(&mut f, &a);

    // No other app-a window on workspace 1, so nothing matches.
    previous(&mut f, MruScope::Workspace, MruFilter::AppId);
    assert!(
        focused_is(&mut f, &a),
        "focus must stay when no candidate matches scope and filter"
    );
}
