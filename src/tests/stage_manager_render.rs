use clarion_config::{Config, Workspace, WorkspaceName};
use smithay::utils::{Logical, Point};

use super::client::ClientId;
use super::Fixture;
use crate::layout::workspace::WorkspaceId;

fn add_window(f: &mut Fixture, client: ClientId) {
    let window = f.client(client).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let window = f.client(client).window(&surface);
    let buffer = window
        .spbm
        .create_u32_rgba_buffer(u32::MAX, 0, 0, u32::MAX, &window.qh, ());
    window.surface.attach(Some(&buffer), 0, 0);
    window.set_size(1100, 700);
    window.ack_last_and_commit();
    f.double_roundtrip(client);
}

fn setup_workspace_rail() -> Fixture {
    let mut config = Config {
        workspaces: ["first", "second"]
            .into_iter()
            .map(|name| Workspace {
                name: WorkspaceName(name.into()),
                open_on_output: None,
                layout: None,
            })
            .collect(),
        ..Default::default()
    };
    config.hotkey_overlay.skip_at_startup = true;
    config.overview.stage_manager.on = true;
    config.layout.auto_stack_new_windows = false;
    config.animations.workspace_switch.1.off = true;

    let mut f = Fixture::with_config(config);
    f.init_gles_renderer();
    f.add_output(1, (1280, 800));
    let output = f.clarion_output(1);
    output.change_current_state(
        None,
        None,
        Some(smithay::output::Scale::Fractional(1.)),
        None,
    );
    f.clarion().output_resized(&output);
    let client = f.add_client();
    add_window(&mut f, client);
    add_window(&mut f, client);
    f.clarion().update_render_elements(None);
    f.double_roundtrip(client);
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();

    let output = f.clarion_output(1);
    let window = f
        .clarion()
        .layout
        .windows()
        .next()
        .unwrap()
        .1
        .window
        .clone();
    let target = f
        .clarion()
        .layout
        .stage_manager_workspaces(&output)
        .into_iter()
        .find(|card| !card.active)
        .unwrap();
    let target_index = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .idx_of_ws(target.id)
        .unwrap();
    f.clarion().layout.move_to_workspace(
        Some(&window),
        target_index,
        crate::layout::ActivateWindow::No,
    );
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();
    f
}

#[test]
fn workspace_rail_lists_a_workspace_and_clicking_it_switches() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let target = f
        .clarion()
        .layout
        .stage_manager_workspaces(&output)
        .into_iter()
        .find(|card| !card.active)
        .unwrap();
    let target = WorkspaceId::specific(target.id.get());
    let source = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .active_workspace_ref()
        .id();

    f.clarion()
        .stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    let clarion = f.clarion();
    let plan = clarion.stage_manager_ui.plan(
        &output,
        &clarion.layout,
        clarion.config.borrow().animations.off,
    );
    assert!(plan.alpha > 0.5, "the edge reveals the workspace rail");
    let rail_card = plan
        .cards
        .iter()
        .find(|card| card.workspace == Some(target.get()))
        .expect("the inactive workspace is a card");
    assert!(!rail_card.members.is_empty());
    let card = rail_card.geometry;
    let center: Point<f64, Logical> =
        Point::from((card.loc.x + card.size.w / 2., card.loc.y + card.size.h / 2.));
    assert_eq!(
        f.clarion().stage_manager_ui.workspace_at(&output, center),
        Some(target.get())
    );
    f.clarion().stage_manager_ui.update_config(false);
    assert!(f.clarion().stage_manager_click(&output, center));
    assert!(f.clarion().workspace_swap_output.is_some());
    let (flying, has_departing_card, has_hidden_returning_card) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        (
            plan.cards.iter().filter(|card| !card.interactive).count(),
            plan.cards
                .iter()
                .any(|card| !card.interactive && card.workspace == Some(target.get())),
            plan.cards.iter().any(|card| {
                !card.interactive && card.workspace == Some(source.get()) && card.alpha <= 0.01
            }),
        )
    };
    assert!(flying >= 2, "both workspaces contribute flight cards");
    assert!(
        has_departing_card,
        "the clicked workspace card leaves the rail"
    );
    assert!(
        has_hidden_returning_card,
        "the receiving card stays hidden until the flight lands"
    );
    f.clarion_complete_animations();
    f.clarion().update_render_elements(None);
    assert!(f.clarion().workspace_swap_output.is_none());
    assert!(f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .stage_hidden()
        .is_empty());
    assert_eq!(
        f.clarion()
            .layout
            .monitor_for_output(&output)
            .unwrap()
            .active_workspace_ref()
            .id(),
        target
    );
}

#[test]
fn an_empty_workspace_still_flies_the_target_windows_in() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let target = f
        .clarion()
        .layout
        .stage_manager_workspaces(&output)
        .into_iter()
        .find(|card| !card.active)
        .unwrap();
    let target = WorkspaceId::specific(target.id.get());
    let target_index = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .idx_of_ws(target)
        .unwrap();
    let windows: Vec<_> = f
        .clarion()
        .layout
        .windows()
        .map(|(_, window)| window.window.clone())
        .collect();
    for window in windows {
        f.clarion().layout.move_to_workspace(
            Some(&window),
            target_index,
            crate::layout::ActivateWindow::No,
        );
    }
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();

    let active = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .active_workspace_ref()
        .id();
    assert!(
        f.clarion()
            .layout
            .stage_manager_workspace_rects(&output, active)
            .is_empty(),
        "the source workspace has no windows"
    );
    assert!(
        !f.clarion()
            .layout
            .stage_manager_workspace_rects(&output, target)
            .is_empty(),
        "the target workspace has renderable windows"
    );
    f.clarion()
        .stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    let clarion = f.clarion();
    let plan = clarion.stage_manager_ui.plan(
        &output,
        &clarion.layout,
        clarion.config.borrow().animations.off,
    );
    let card = plan
        .cards
        .iter()
        .find(|card| card.workspace == Some(target.get()))
        .expect("the inactive workspace is a card")
        .geometry;
    let center: Point<f64, Logical> =
        Point::from((card.loc.x + card.size.w / 2., card.loc.y + card.size.h / 2.));
    f.clarion().stage_manager_ui.update_config(false);
    assert!(f.clarion().stage_manager_click(&output, center));
    assert!(
        f.clarion().workspace_swap_output.is_some(),
        "an empty source must still use the workspace flight"
    );
    let incoming_flights = {
        let clarion = f.clarion();
        clarion
            .stage_manager_ui
            .plan(
                &output,
                &clarion.layout,
                clarion.config.borrow().animations.off,
            )
            .cards
            .iter()
            .filter(|card| !card.interactive)
            .count()
    };
    assert!(
        incoming_flights >= 2,
        "the target workspace windows fly from the card"
    );
    f.clarion_complete_animations();
    f.clarion().update_render_elements(None);
    assert!(f.clarion().workspace_swap_output.is_none());
}

#[test]
fn workspace_card_is_a_drop_target_for_a_window() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let target = f
        .clarion()
        .layout
        .stage_manager_workspaces(&output)
        .into_iter()
        .find(|card| !card.active)
        .unwrap();
    let target = WorkspaceId::specific(target.id.get());
    f.clarion()
        .stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    let clarion = f.clarion();
    let plan = clarion.stage_manager_ui.plan(
        &output,
        &clarion.layout,
        clarion.config.borrow().animations.off,
    );
    let card = plan
        .cards
        .iter()
        .find(|card| card.workspace == Some(target.get()))
        .expect("the inactive workspace is a card")
        .geometry;
    let center: Point<f64, Logical> =
        Point::from((card.loc.x + card.size.w / 2., card.loc.y + card.size.h / 2.));
    assert_eq!(
        f.clarion().stage_manager_ui.workspace_at(&output, center),
        Some(target.get())
    );
    assert!(f
        .clarion()
        .stage_manager_ui
        .set_drop_target(&output, Some(target.get())));
    let clarion = f.clarion();
    let plan = clarion.stage_manager_ui.plan(
        &output,
        &clarion.layout,
        clarion.config.borrow().animations.off,
    );
    assert!(plan
        .cards
        .iter()
        .any(|card| card.workspace == Some(target.get()) && card.drop_target));
}
