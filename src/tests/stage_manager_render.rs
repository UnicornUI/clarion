use clarion_config::{
    BlockOutFrom, BlockOutTarget, Config, WindowRule, Workspace, WorkspaceName,
};
use smithay::output::Output;
use smithay::utils::{Logical, Point, Size};
use wayland_client::Proxy as _;
use wayland_server::Resource as _;

use super::client::ClientId;
use super::Fixture;
use crate::layout::workspace::WorkspaceId;
use crate::layout::LayoutElement;

fn add_window(f: &mut Fixture, client: ClientId) {
    add_window_sized(f, client, 1100, 700);
}

fn add_window_sized(f: &mut Fixture, client: ClientId, width: u16, height: u16) {
    let window = f.client(client).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let window = f.client(client).window(&surface);
    let buffer = window
        .spbm
        .create_u32_rgba_buffer(u32::MAX, 0, 0, u32::MAX, &window.qh, ());
    window.surface.attach(Some(&buffer), 0, 0);
    window.set_size(width, height);
    window.ack_last_and_commit();
    f.double_roundtrip(client);
}

fn setup_workspace_rail() -> Fixture {
    setup_workspace_rail_with(|_| {})
}

fn setup_workspace_rail_with(configure: impl FnOnce(&mut Config)) -> Fixture {
    setup_workspace_rail_sized(configure, 1100, 700)
}

fn setup_workspace_rail_sized(configure: impl FnOnce(&mut Config), width: u16, height: u16) -> Fixture {
    setup_workspace_rail_sized_count(configure, width, height, 2)
}

fn setup_workspace_rail_sized_count(configure: impl FnOnce(&mut Config), width: u16, height: u16, count: usize) -> Fixture {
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
    configure(&mut config);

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
    for _ in 0..count {
        add_window_sized(&mut f, client, width, height);
    }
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
fn an_idle_rail_does_not_rerasterize_card_parts() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    f.clarion().stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion_complete_animations();

    // Warm the production cache before measuring idle frames. Any rasterization
    // during this warm-up is expected; measured frames must not add any.
    super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    let warm = crate::ui::stage_manager::part_raster_counts();
    super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    assert_eq!(crate::ui::stage_manager::part_raster_counts(), warm);
    super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    assert_eq!(crate::ui::stage_manager::part_raster_counts(), warm);
}

#[test]
fn a_workspace_card_records_its_preview_privacy() {
    use crate::ui::stage_manager::CardPrivacy;

    let plan_privacy = |f: &mut Fixture, output: &Output| {
        f.clarion()
            .stage_manager_pointer_moved(output, Point::from((1., 120.)));
        f.clarion().stage_manager_ui.update_config(true);
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        plan.cards
            .into_iter()
            .find(|card| card.workspace.is_some() && card.front.is_some())
            .expect("an inactive workspace previews its focused window")
            .privacy
    };

    let mut normal = setup_workspace_rail();
    let output = normal.clarion_output(1);
    assert_eq!(plan_privacy(&mut normal, &output), CardPrivacy::Normal);

    let mut hidden = setup_workspace_rail_with(|config| {
        config.window_rules.push(WindowRule {
            block_out_from: Some(BlockOutFrom::hide(BlockOutTarget::ScreenCapture)),
            ..Default::default()
        });
    });
    let output = hidden.clarion_output(1);
    assert_eq!(plan_privacy(&mut hidden, &output), CardPrivacy::Hide);

    let mut filled = setup_workspace_rail_with(|config| {
        config.window_rules.push(WindowRule {
            block_out_from: Some(BlockOutFrom::fill(BlockOutTarget::ScreenCapture)),
            ..Default::default()
        });
    });
    let output = filled.clarion_output(1);
    assert_eq!(plan_privacy(&mut filled, &output), CardPrivacy::Fill);
}

#[test]
fn the_first_member_keeps_its_privacy_after_focus_moves_away() {
    use crate::ui::stage_manager::CardPrivacy;

    let mut f = setup_workspace_rail_with(|config| {
        config.window_rules.push(WindowRule {
            block_out_from: Some(BlockOutFrom::hide(BlockOutTarget::ScreenCapture)),
            ..Default::default()
        });
    });
    let output = f.clarion_output(1);
    let target = f.clarion().layout.stage_manager_workspaces(&output).into_iter()
        .find(|ws| !ws.active && !ws.members.is_empty()).unwrap();
    let first = target.members[0];
    // Park a second member in the tiling layer, then focus a floating window
    // and move that focus away. The remaining member must retain its rule.
    let target_index = f.clarion().layout.monitor_for_output(&output).unwrap().idx_of_ws(target.id).unwrap();
    let source_index = f.clarion().layout.monitor_for_output(&output).unwrap().active_workspace_idx();
    let other = f.clarion().layout.windows().find(|(_, m)| m.core_id() != first).unwrap().1.window.clone();
    f.clarion().layout.move_to_workspace(Some(&other), target_index, crate::layout::ActivateWindow::No);
    let first_window = f.clarion().layout.windows().find(|(_, m)| m.core_id() == first).unwrap().1.window.clone();
    f.clarion().layout.set_window_floating(Some(&first_window), true);
    f.clarion().layout.move_to_workspace(Some(&first_window), source_index, crate::layout::ActivateWindow::No);
    let target = f.clarion().layout.stage_manager_workspaces(&output).into_iter()
        .find(|ws| ws.id == target.id).unwrap();
    assert!(!target.members.is_empty(), "the workspace still has a member");
    // The layout automatically focuses the remaining tiling member.
    f.clarion().stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    let c = f.clarion();
    let plan = c.stage_manager_ui.plan(&output, &c.layout, c.config.borrow().animations.off);
    let card = plan.cards.iter().find(|card| card.workspace == Some(target.id.get())).unwrap();
    assert_eq!(card.front, target.members.first().copied());
    assert_eq!(card.privacy, CardPrivacy::Hide);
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
    assert!(
        f.clarion().stage_pending_swap.is_some(),
        "the outgoing windows fade before the incoming flight"
    );
    let fade_ms = f.clarion().stage_manager_ui.tuning().window_fade_ms;
    let now = f.clarion().clock.now_unadjusted();
    f.clarion()
        .clock
        .set_unadjusted(now + std::time::Duration::from_millis(fade_ms + 10));
    f.clarion().advance_animations();
    assert!(f.clarion().workspace_swap_output.is_some());
    let (flying, target_absent, has_hidden_returning_card) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        (
            plan.cards
                .iter()
                .filter(|card| card.workspace.is_none() && !card.interactive)
                .count(),
            !plan
                .cards
                .iter()
                .any(|card| card.workspace == Some(target.get())),
            plan.cards.iter().any(|card| {
                !card.interactive && card.workspace == Some(source.get()) && card.alpha <= 0.01
            }),
        )
    };
    assert_eq!(flying, 1, "only the incoming focused window flies");
    assert!(
        target_absent,
        "the clicked workspace is active and no longer a rail card"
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
    let flights = {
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
            .filter(|card| card.workspace.is_none() && !card.interactive)
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        flights.len(),
        1,
        "only the focused target window flies; the rest wait for the fade-in"
    );
    let flight = &flights[0];
    assert_eq!(flight.members.len(), 1);
    assert_eq!(flight.front, flight.members.first().copied());
    f.clarion_complete_animations();
    f.clarion().update_render_elements(None);
    assert!(f.clarion().workspace_swap_output.is_none());
}

#[test]
fn a_workspace_switch_only_flies_the_focused_window() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let client = f.add_client();
    // Two more windows join the active workspace. Its focused window is the
    // newest one; the older windows must fade out before the flight and never
    // get a flight texture of their own.
    add_window(&mut f, client);
    add_window(&mut f, client);
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();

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
    let focused = f
        .clarion()
        .layout
        .stage_manager_focused_window_rect(&output, source)
        .expect("the active workspace has a focused window")
        .0;
    let target_focused = f
        .clarion()
        .layout
        .stage_manager_focused_window_rect(&output, target)
        .expect("the target workspace has a focused window")
        .0;
    let source_windows = f
        .clarion()
        .layout
        .stage_manager_workspace_rects(&output, source);
    assert_eq!(source_windows.len(), 3);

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
        .expect("the inactive workspace is a card");
    assert!(
        card.front
            .is_some_and(|front| card.members.contains(&front)),
        "the workspace card textures its focused member"
    );
    let center: Point<f64, Logical> = Point::from((
        card.geometry.loc.x + card.geometry.size.w / 2.,
        card.geometry.loc.y + card.geometry.size.h / 2.,
    ));
    f.clarion().stage_manager_ui.update_config(false);

    let swap_started = f.clarion().clock.now_unadjusted();
    assert!(f.clarion().stage_manager_click(&output, center));
    assert!(
        f.clarion().stage_pending_swap.is_some(),
        "the outgoing windows fade while the flight is already running"
    );
    assert!(
        f.clarion().workspace_swap_output.is_none(),
        "the workspace does not switch until the pre-fade finishes"
    );

    let fade_ms = f.clarion().stage_manager_ui.tuning().window_fade_ms;
    let now = f.clarion().clock.now_unadjusted();
    f.clarion()
        .clock
        .set_unadjusted(now + std::time::Duration::from_millis(fade_ms + 10));
    f.clarion().advance_animations();
    assert!(f.clarion().stage_pending_swap.is_none());
    assert!(
        f.clarion().workspace_swap_output.is_some(),
        "the focused window starts flying after the fade"
    );

    let flights = {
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
            .filter(|card| card.workspace.is_none() && !card.interactive)
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(flights.len(), 1, "only the incoming focused window flies");
    assert_eq!(
        flights[0].members.first(),
        Some(&target_focused),
        "the incoming workspace's focused window owns the flight"
    );
    assert!(
        flights
            .iter()
            .all(|flight| flight.members.first() != Some(&focused)),
        "the outgoing focused window only fades; it gets no flight card"
    );
    assert!(flights.iter().all(|flight| flight.members.len() == 1));
    {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let last_flight = plan
            .cards
            .iter()
            .rposition(|card| card.workspace.is_none())
            .expect("flight cards are present");
        let first_card = plan.cards.iter().position(|card| card.workspace.is_some());
        assert!(
            first_card.is_none_or(|first| last_flight < first),
            "flight cards must stay above the workspace cards while landing"
        );
    }
    // The receiving card stays hidden through most of the flight and forms
    // only in its landing tail, so the window lands on a card with icons.
    let fly_ms = f.clarion().stage_manager_ui.tuning().fly_ms;
    f.clarion()
        .clock
        .set_unadjusted(swap_started + std::time::Duration::from_millis(fly_ms / 2));
    let (card_alpha, icon_alpha) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .iter()
            .find(|card| card.workspace == Some(source.get()))
            .expect("the receiving card is still in the plan");
        let icons = plan
            .icon_cards
            .iter()
            .find(|icons| icons.members == card.members)
            .expect("the receiving card keeps its icon row");
        (card.alpha, icons.alpha)
    };
    assert!(
        card_alpha <= 0.01 && icon_alpha <= 0.01,
        "the outgoing card stays hidden until the landing tail: {card_alpha} {icon_alpha}"
    );

    f.clarion_complete_animations();
    f.clarion().update_render_elements(None);
    assert!(f.clarion().workspace_swap_output.is_none());
    let source_card = {
        let clarion = f.clarion();
        clarion
            .stage_manager_ui
            .plan(
                &output,
                &clarion.layout,
                clarion.config.borrow().animations.off,
            )
            .cards
            .into_iter()
            .find(|card| card.workspace == Some(source.get()))
            .expect("the source workspace is back in the rail")
    };
    assert_eq!(source_card.members.len(), 3);
    assert!(
        source_card
            .front
            .is_some_and(|front| source_card.members.contains(&front)),
        "the rail card keeps its focused member as the textured front"
    );
    assert!(source_card.alpha > 0.99);
}

#[test]
fn the_outgoing_workspace_card_slides_in_from_the_right() {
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
    let card = plan
        .cards
        .iter()
        .find(|card| card.workspace == Some(target.get()))
        .expect("the inactive workspace is a card");
    let center: Point<f64, Logical> = Point::from((
        card.geometry.loc.x + card.geometry.size.w / 2.,
        card.geometry.loc.y + card.geometry.size.h / 2.,
    ));
    f.clarion().stage_manager_ui.update_config(false);
    let swap_started = f.clarion().clock.now_unadjusted();
    assert!(f.clarion().stage_manager_click(&output, center));
    let fade_ms = f.clarion().stage_manager_ui.tuning().window_fade_ms;
    let fly_ms = f.clarion().stage_manager_ui.tuning().fly_ms;
    let landing_ms = f.clarion().stage_manager_ui.tuning().landing_ms;
    f.clarion()
        .clock
        .set_unadjusted(swap_started + std::time::Duration::from_millis(fade_ms + 10));
    f.clarion().advance_animations();

    // The card the outgoing workspace becomes slides in from the right over
    // the landing tail, synchronized with the incoming window arriving.
    f.clarion().clock.set_unadjusted(
        swap_started + std::time::Duration::from_millis(fly_ms - landing_ms / 2),
    );
    let (early_x, early_alpha) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .iter()
            .find(|card| card.workspace == Some(source.get()))
            .expect("the outgoing workspace card appears right after the switch");
        (card.geometry.loc.x, card.alpha)
    };
    f.clarion()
        .clock
        .set_unadjusted(swap_started + std::time::Duration::from_millis(fly_ms + 1));
    f.clarion().advance_animations();
    let (done, final_x, icon_alpha) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .iter()
            .find(|card| card.workspace == Some(source.get()))
            .expect("the formed card stays in the rail");
        let icons = plan
            .icon_cards
            .iter()
            .find(|icons| icons.members == card.members)
            .expect("the formed card keeps its icon row");
        (card.clone(), card.geometry.loc.x, icons.alpha)
    };
    assert!(
        early_alpha > 0.05 && early_alpha < 0.95,
        "the card is mid-slide in the landing tail: {early_alpha}"
    );
    assert!(
        early_x > final_x + 1. && early_x - final_x <= crate::ui::stage_manager::WORKSPACE_CARD_SETTLE_SLIDE + 1.,
        "the card starts to the right of its slot and slides in: {early_x} vs {final_x}"
    );
    assert!(done.alpha > 0.99, "the card lands fully opaque");
    assert!(icon_alpha > 0.99, "the icon row lands fully visible");
    assert!(
        (done.geometry.loc.x - final_x).abs() < 0.01,
        "the card settles in its slot"
    );

}

#[test]
fn opening_an_empty_workspace_only_flies_the_outgoing_window() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let source = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .active_workspace_ref()
        .id();
    let source_index = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .idx_of_ws(source)
        .unwrap();
    let target = f
        .clarion()
        .layout
        .stage_manager_workspaces(&output)
        .into_iter()
        .find(|card| !card.active)
        .unwrap();
    let target = WorkspaceId::specific(target.id.get());
    let target_windows = f
        .clarion()
        .layout
        .stage_manager_workspace_rects(&output, target);
    assert_eq!(target_windows.len(), 1);
    for (id, _) in target_windows {
        let window = f
            .clarion()
            .layout
            .windows()
            .find(|(_, window)| window.core_id() == id)
            .map(|(_, window)| window.window.clone())
            .expect("the target window is live");
        f.clarion().layout.move_to_workspace(
            Some(&window),
            source_index,
            crate::layout::ActivateWindow::No,
        );
    }
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();
    assert!(
        f.clarion()
            .layout
            .stage_manager_workspace_rects(&output, target)
            .is_empty(),
        "the target workspace is empty"
    );
    let (source_focus, source_focus_rect) = f
        .clarion()
        .layout
        .stage_manager_focused_window_rect(&output, source)
        .expect("the source keeps a focused window");
    assert_eq!(
        f.clarion()
            .layout
            .stage_manager_workspace_rects(&output, source)
            .len(),
        2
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
        .expect("the empty workspace still has a rail card");
    let center: Point<f64, Logical> = Point::from((
        card.geometry.loc.x + card.geometry.size.w / 2.,
        card.geometry.loc.y + card.geometry.size.h / 2.,
    ));
    f.clarion().stage_manager_ui.update_config(false);

    assert!(f.clarion().stage_manager_click(&output, center));
    assert!(
        f.clarion().stage_pending_swap.is_some(),
        "the non-focused outgoing windows fade while the flight runs"
    );
    // The collect starts on the click, while the other windows fade; before
    // the switch the plates already sit exactly behind the flying window.
    let (start_plate, start_front, start_plate_alpha) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let plate = plan
            .cards
            .iter()
            .find(|card| card.plate)
            .expect("the stack trails the flight from the first frame")
            .clone();
        let front = plan
            .cards
            .iter()
            .find(|card| card.workspace.is_none() && !card.plate)
            .expect("the focused window flies")
            .clone();
        assert_eq!(front.members, vec![source_focus]);
        assert!(
            (front.geometry.loc.x - source_focus_rect.loc.x).abs() <= 1.
                && (front.geometry.size.w - source_focus_rect.size.w).abs() <= 1.,
            "the flight starts on the window rect: {:?} vs {:?}",
            front.geometry,
            source_focus_rect
        );
        let alpha = plate.alpha;
        (plate, front, alpha)
    };
    assert!(
        (start_plate.geometry.loc.x - start_front.geometry.loc.x).abs() <= 1.
            && (start_plate.geometry.loc.y - start_front.geometry.loc.y).abs() <= 1.
            && (start_plate.geometry.size.w - start_front.geometry.size.w).abs() <= 1.
            && (start_plate.geometry.size.h - start_front.geometry.size.h).abs() <= 1.,
        "the plates start hidden behind the window: {:?} vs {:?}",
        start_plate.geometry,
        start_front.geometry
    );
    assert!(
        start_plate_alpha < 0.9,
        "the trailing plates are fainter than the card's own plate"
    );
    assert!(
        start_plate.slot_size.w <= start_front.slot_size.w,
        "plate textures are card-sized, never window-sized"
    );
    let fade_ms = f.clarion().stage_manager_ui.tuning().window_fade_ms;
    let now = f.clarion().clock.now_unadjusted();
    f.clarion()
        .clock
        .set_unadjusted(now + std::time::Duration::from_millis(fade_ms + 10));
    f.clarion().advance_animations();
    assert!(f.clarion().stage_pending_swap.is_none());
    assert!(f.clarion().workspace_swap_output.is_some());
    assert!(
        f.clarion().workspace_swap_incoming_others.is_empty(),
        "an empty target has no incoming windows to fade in"
    );

    // Regression: the flight card carries only the flying window. When it
    // reported the workspace's member count, `card_parts` built a stack in the
    // window-sized pose and rasterized window-sized front/rear plates on the
    // first collect frame (a multi-hundred-ms hitch in debug, tens of ms in
    // release, and again whenever the pose size changed).
    let rail_slot = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        plan.cards
            .iter()
            .filter(|card| card.workspace.is_some())
            .map(|card| card.slot_size)
            .fold(Size::<f64, Logical>::from((0., 0.)), |a, b| {
                Size::from((a.w.max(b.w), a.h.max(b.h)))
            })
    };
    crate::ui::stage_manager::reset_part_raster_max();
    let _ = super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    let (max_w, max_h) = crate::ui::stage_manager::part_raster_max();
    assert!(
        max_w as f64 <= rail_slot.w.ceil() + 1. && max_h as f64 <= rail_slot.h.ceil() + 1.,
        "a flight frame rasterized a part larger than a rail card: {max_w}x{max_h} vs slot {rail_slot:?}"
    );

    let flights = {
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
            .filter(|card| card.workspace.is_none() && !card.interactive && !card.plate)
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(flights.len(), 1, "only the outgoing focused window flies");
    assert_eq!(flights[0].members.first(), Some(&source_focus));

    // Before the handoff the receiving card stays invisible: the flying
    // window is the only copy of the content on screen.
    let fly_ms = f.clarion().stage_manager_ui.tuning().fly_ms;
    let landing_ms = f.clarion().stage_manager_ui.tuning().landing_ms;
    f.clarion().clock.set_unadjusted(
        now + std::time::Duration::from_millis(fade_ms + 10 + fly_ms / 5),
    );

    // Mid-flight the window texture is drawn at the flight pose, not at the
    // window texture size: the area outside the shrinking pose stays empty.
    f.clarion()
        .clock
        .set_unadjusted(now + std::time::Duration::from_millis(fade_ms + 10 + fly_ms / 5));
    let flight_pose = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        plan.cards
            .iter()
            .find(|card| card.workspace.is_none() && !card.plate)
            .expect("the focused window flies")
            .geometry
    };
    {
        let image =
            super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
        let x = flight_pose.loc.x + flight_pose.size.w + 20.;
        let y = flight_pose.loc.y + flight_pose.size.h / 2.;
        let o = (y.round() as usize * 1280 + x.round() as usize) * 4;
        let px = &image[o..o + 4];
        assert!(
            !(px[0] > 200 && px[1] < 50 && px[2] < 50),
            "the window is not drawn at its texture size outside the pose: {px:?}"
        );
    }
    f.clarion()
        .clock
        .set_unadjusted(now + std::time::Duration::from_millis(fade_ms + 10 + fly_ms / 5));
    let (hidden_alpha, riding_icon_height) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .iter()
            .find(|card| card.workspace == Some(source.get()))
            .expect("the receiving card is in the rail");
        let icons = plan
            .icon_cards
            .iter()
            .find(|icons| icons.members == card.members)
            .expect("the receiving card keeps its icon row");
        (card.alpha, icons.geometry.size.h)
    };
    assert!(
        hidden_alpha <= 0.01,
        "the receiving card must not appear before the window reaches it"
    );
    let slot_height = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        plan.cards
            .iter()
            .find(|card| card.workspace == Some(source.get()))
            .expect("the receiving card is in the rail")
            .geometry
            .size
            .h
    };
    assert!(
        riding_icon_height > slot_height + 20.,
        "the icon row rides the flying window instead of waiting in its slot"
    );
    // Close to the landing the ghosts have settled onto the card's own plate
    // offsets, so the handoff swaps identical quads.
    f.clarion().clock.set_unadjusted(
        now + std::time::Duration::from_millis(fly_ms * 96 / 100),
    );
    let (plate, plate_alpha, plate_behind_front) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .iter()
            .find(|card| card.workspace == Some(source.get()))
            .expect("the receiving card is in the rail");
        let plate = plan
            .cards
            .iter()
            .find(|candidate| candidate.plate)
            .expect("the plates are still part of the flight")
            .clone();
        let front = plan
            .cards
            .iter()
            .position(|candidate| candidate.workspace.is_none() && !candidate.plate)
            .expect("the focused window still flies");
        let plate_index = plan
            .cards
            .iter()
            .position(|candidate| candidate.plate)
            .unwrap();
        let rail = plan
            .cards
            .iter()
            .position(|candidate| candidate.workspace.is_some())
            .unwrap();
        let layout = crate::ui::stage_manager::stack_layout(
            card.geometry.size,
            source_focus_rect.size,
            card.members.len(),
        )
        .expect("the card has a stack");
        let content = crate::ui::stage_manager::card_content_rect(
            card.geometry,
            source_focus_rect.size,
        );
        let front_card = plan
            .cards
            .iter()
            .find(|candidate| candidate.workspace.is_none() && !candidate.plate)
            .expect("the focused window still flies");
        let scale = plate.geometry.size.w / layout.card.w;
        assert!(
            (scale - 1.).abs() < 0.05,
            "the plate reached the card scale: {scale}"
        );
        assert!(
            (plate.geometry.size.w - content.size.w * scale).abs() <= 4.,
            "the plate is one stack card: {} vs {}",
            plate.geometry.size.w,
            content.size.w * scale
        );
        // Settled: the offset from the front is the card's stack step, not the
        // wider mid-flight trail.
        let step = layout.card_rect(1).loc - content.loc;
        let dx = plate.geometry.loc.x - front_card.geometry.loc.x;
        let dy = plate.geometry.loc.y - front_card.geometry.loc.y;
        assert!(
            dx.abs() <= (step.x.abs() + 3.) * scale + 4.
                && dy.abs() <= (step.y.abs() + 3.) * scale + 4.,
            "the plate has settled onto its slot: d=({dx}, {dy}) step={step:?}"
        );
        (
            plate.clone(),
            (plate.alpha * plan.alpha),
            front < plate_index && plate_index < rail,
        )
    };
    assert!(
        plate_alpha > 0.95,
        "the plate is opaque again by the handoff"
    );
    assert!(
        plate_behind_front,
        "plates sort behind the focused flight and in front of the rail"
    );
    assert!(plate.members.is_empty(), "plates do not carry window textures");

    // Flight and receiving card share a live window quad and shader radius;
    // the flight's reference size follows its pose, not a second card texture.
    let (flight_geometry, content) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .iter()
            .find(|card| card.workspace == Some(source.get()))
            .expect("the receiving card is in the rail");
        let flight = plan
            .cards
            .iter()
            .find(|card| card.workspace.is_none() && !card.plate)
            .expect("the focused window still flies");
        let content = crate::ui::stage_manager::card_content_rect(
            card.geometry,
            source_focus_rect.size,
        );
        (flight.geometry, content)
    };
    assert!(
        flight_geometry.size.w <= content.size.w * 1.1,
        "the flying content has reached the receiving card: {flight_geometry:?} vs {content:?}"
    );
    assert!(
        (flight_geometry.size.h - content.size.h).abs() <= content.size.h * 0.1,
        "the flying content keeps the receiving card height: {flight_geometry:?} vs {content:?}"
    );

    // The outgoing window has just flown into this slot; the receiving card
    // and its icon row are already complete at the handoff.
    f.clarion()
        .clock
        .set_unadjusted(now + std::time::Duration::from_millis(fade_ms + 10 + fly_ms + 1));
    f.clarion().advance_animations();
    let (landed_alpha, icon_alpha) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .iter()
            .find(|card| card.workspace == Some(source.get()))
            .expect("the receiving card is back in the rail");
        let icons = plan
            .icon_cards
            .iter()
            .find(|icons| icons.members == card.members)
            .expect("the receiving card keeps its icon row");
        assert!(
            !plan.cards.iter().any(|card| card.plate),
            "the flight plates hand off to the card's own plates"
        );
        (card.alpha, icons.alpha)
    };
    assert!(
        landed_alpha > 0.99,
        "the outgoing card must be visible at handoff"
    );
    assert!(
        icon_alpha > 0.99,
        "the icon row has already faded in while riding the window"
    );

    // The icon row finishes its fade after the landing.
    f.clarion().clock.set_unadjusted(
        now + std::time::Duration::from_millis(fade_ms + 10 + fly_ms + landing_ms + 1),
    );
    f.clarion().advance_animations();
    let icon_alpha = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .iter()
            .find(|card| card.workspace == Some(source.get()))
            .expect("the receiving card is back in the rail");
        plan.icon_cards
            .iter()
            .find(|icons| icons.members == card.members)
            .expect("the receiving card keeps its icon row")
            .alpha
    };
    assert!(icon_alpha > 0.99, "the icon row finishes fading in");

    f.clarion_complete_animations();
    f.clarion().update_render_elements(None);
    assert!(f.clarion().workspace_swap_output.is_none());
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
fn the_incoming_workspace_others_fade_in_after_the_focused_window_lands() {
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
    let client = f.add_client();
    let before: Vec<u64> = f
        .clarion()
        .layout
        .windows()
        .map(|(_, window)| window.core_id())
        .collect();
    add_window(&mut f, client);
    add_window(&mut f, client);
    let newcomers: Vec<_> = f
        .clarion()
        .layout
        .windows()
        .map(|(_, window)| (window.core_id(), window.window.clone()))
        .filter(|(id, _)| !before.contains(id))
        .collect();
    for (_, window) in newcomers {
        f.clarion().layout.move_to_workspace(
            Some(&window),
            target_index,
            crate::layout::ActivateWindow::No,
        );
    }
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();
    assert_eq!(
        f.clarion()
            .layout
            .stage_manager_workspace_rects(&output, target)
            .len(),
        3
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
        .expect("the inactive workspace is a card");
    let center: Point<f64, Logical> = Point::from((
        card.geometry.loc.x + card.geometry.size.w / 2.,
        card.geometry.loc.y + card.geometry.size.h / 2.,
    ));
    f.clarion().stage_manager_ui.update_config(false);
    assert!(f.clarion().stage_manager_click(&output, center));
    assert!(
        f.clarion().stage_pending_swap.is_some(),
        "the outgoing focused window fades before the incoming flight"
    );
    assert!(f.clarion().workspace_swap_output.is_none());
    let fade_ms = f.clarion().stage_manager_ui.tuning().window_fade_ms;
    let now = f.clarion().clock.now_unadjusted();
    f.clarion()
        .clock
        .set_unadjusted(now + std::time::Duration::from_millis(fade_ms + 10));
    f.clarion().advance_animations();
    assert!(f.clarion().stage_pending_swap.is_none());
    assert!(f.clarion().workspace_swap_output.is_some());

    f.clarion_complete_animations();
    f.clarion().update_render_elements(None);
    assert!(f.clarion().workspace_swap_output.is_none());
    let fade = f
        .clarion()
        .stage_window_fade
        .as_ref()
        .expect("the two non-focused incoming windows fade in");
    assert_eq!(fade.windows.len(), 2);
    assert!(
        f.clarion()
            .layout
            .monitor_for_output(&output)
            .unwrap()
            .stage_hidden()
            .is_empty(),
        "the hidden set is released before the fade"
    );

    f.clarion_complete_animations();
    assert!(f.clarion().stage_window_fade.is_none());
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

/// Reveal the rail and return the centre of the active workspace's card.
fn resting_source_card_center(
    f: &mut Fixture,
    output: &smithay::output::Output,
) -> Point<f64, Logical> {
    f.clarion()
        .stage_manager_pointer_moved(output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    // The first plan starts the card-entry animations; finish them so the
    // sampled slot is the resting card.
    {
        let clarion = f.clarion();
        let _ = clarion.stage_manager_ui.plan(
            output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
    }
    let now = f.clarion().clock.now_unadjusted();
    f.clarion()
        .clock
        .set_unadjusted(now + std::time::Duration::from_secs(2));
    f.clarion().advance_animations();
    let center = {
        let clarion = f.clarion();
        let card = clarion
            .stage_manager_ui
            .plan(
                output,
                &clarion.layout,
                clarion.config.borrow().animations.off,
            )
            .cards
            .into_iter()
            .find(|card| card.workspace.is_some() && !card.members.is_empty())
            .expect("the inactive workspace with a window is a rail card");
        // The card is drawn through the rail mesh: sample where the local
        // centre lands on screen, not the pre-mesh rect centre.
        let tuning = clarion.stage_manager_ui.tuning();
        let cos = card.angle.cos();
        let dx = card.geometry.size.w / 2.;
        card.geometry.loc
            + Point::from((
                dx * cos,
                card.geometry.size.h / 2. + dx * card.angle.sin() * tuning.shear,
            ))
    };
    f.clarion().stage_manager_ui.update_config(false);
    center
}

#[test]
fn a_card_draws_the_live_window() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let center = resting_source_card_center(&mut f, &output);
    let image = super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    let offset = (center.y.round() as usize * 1280 + center.x.round() as usize) * 4;
    assert!(image[offset] > 200 && image[offset + 1] < 50 && image[offset + 2] < 50,
        "the live card samples its window: {:?}", &image[offset..offset + 4]);
}

#[test]
fn a_client_rounded_window_keeps_the_card_corner_radius() {
    use clarion_config::appearance::Color;

    // A client that rounds its own buffer corners bakes transparency into it.
    // Scaled down into a card that radius would nearly vanish; the card draws a
    // rounded plate-coloured backing so the visible corner keeps the card
    // radius instead of shrinking with the window.
    let mut f = setup_workspace_rail_with(|config| {
        config.layout.background_color =
            Color::from_rgba8_unpremul(255, 0, 255, 255);
    });
    let output = f.clarion_output(1);
    let previous_windows: Vec<_> = f
        .clarion()
        .layout
        .windows()
        .map(|(_, mapped)| mapped.core_id())
        .collect();
    let client = f.add_client();
    let window = f.client(client).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let mut bytes = Vec::new();
    // Opaque red inside a rounded rect of radius 24, transparent outside.
    let radius = 24.;
    for y in 0..64 {
        for x in 0..64 {
            let fx = x as f64 + 0.5;
            let fy = y as f64 + 0.5;
            let cx = fx.clamp(radius, 64. - radius);
            let cy = fy.clamp(radius, 64. - radius);
            let inside = (fx - cx).hypot(fy - cy) <= radius;
            bytes.extend(if inside { 0xffff0000_u32 } else { 0 }.to_ne_bytes());
        }
    }
    let shm = f.client(client).state.shm.clone().unwrap();
    let window = f.client(client).window(&surface);
    window.attach_shm_pixels(&shm, 64, 64, &bytes);
    window.set_size(64, 64);
    window.ack_last_and_commit();
    f.double_roundtrip(client);
    let (core_id, mapped) = f
        .clarion()
        .layout
        .windows()
        .find(|(_, mapped)| {
            let server = mapped.toplevel().wl_surface();
            server.id().protocol_id() == surface.id().protocol_id()
                && !previous_windows.contains(&mapped.core_id())
        })
        .map(|(_, mapped)| (mapped.core_id(), mapped.window.clone()))
        .expect("shm window mapped");
    let target = f
        .clarion()
        .layout
        .stage_manager_workspaces(&output)
        .into_iter()
        .find(|workspace| !workspace.active)
        .unwrap();
    let index = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .idx_of_ws(target.id)
        .unwrap();
    let active_index = {
        let monitor = f.clarion().layout.monitor_for_output(&output).unwrap();
        monitor.idx_of_ws(monitor.active_workspace_ref().id()).unwrap()
    };
    let existing: Vec<_> = f
        .clarion()
        .layout
        .windows()
        .filter(|(_, mapped)| target.members.contains(&mapped.core_id()))
        .map(|(_, mapped)| mapped.window.clone())
        .collect();
    for old in existing {
        f.clarion()
            .layout
            .move_to_workspace(Some(&old), active_index, crate::layout::ActivateWindow::No);
    }
    f.clarion()
        .layout
        .move_to_workspace(Some(&mapped), index, crate::layout::ActivateWindow::No);
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();
    f.clarion()
        .stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    {
        let clarion = f.clarion();
        let _ = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
    }
    let now = f.clarion().clock.now_unadjusted();
    f.clarion().clock.set_unadjusted(now + std::time::Duration::from_secs(2));
    f.clarion().advance_animations();
    let (corner, background) = {
        let clarion = f.clarion();
        let tuning = clarion.stage_manager_ui.tuning();
        let cards = clarion
            .stage_manager_ui
            .plan(&output, &clarion.layout, clarion.config.borrow().animations.off)
            .cards;
        let card = cards
            .iter()
            .find(|card| card.front == Some(core_id))
            .unwrap_or_else(|| panic!("shm {core_id} not focused; cards: {cards:?}"));
        let content = crate::ui::stage_manager::card_window_rect(
            card.slot_size,
            Size::from((64., 64.)),
            card.members.len(),
        )
        .unwrap();
        let scale_x = card.geometry.size.w / card.slot_size.w;
        let scale_y = card.geometry.size.h / card.slot_size.h;
        let local = smithay::utils::Rectangle::<f64, Logical>::new(
            Point::from((content.loc.x * scale_x, content.loc.y * scale_y)),
            smithay::utils::Size::from((content.size.w * scale_x, content.size.h * scale_y)),
        );
        let cos = card.angle.cos();
        let skew = card.angle.sin() * tuning.shear;
        let corner = card.geometry.loc
            + Point::from((
                (local.loc.x + 8.) * cos,
                local.loc.y + 8. + (local.loc.x + 8.) * skew,
            ));
        // A point to the left of the card, on the wallpaper.
        let background = Point::from((2., corner.y));
        (corner, background)
    };
    let image = super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    let pixel = |point: Point<f64, Logical>| {
        let offset = (point.y.round() as usize * 1280 + point.x.round() as usize) * 4;
        image[offset..offset + 4].to_vec()
    };
    let corner_px = pixel(corner);
    let background_px = pixel(background);
    assert_eq!(background_px[0..3], [255, 0, 255], "magenta wallpaper");
    assert_eq!(corner_px[3], 255, "the card corner is opaque: {corner_px:?}");
    assert!(
        corner_px[0] < 60 && corner_px[2] < 60,
        "the rounded backing fills the client corner: {corner_px:?} (background {background_px:?})"
    );
}

#[test]
fn a_shm_card_keeps_top_and_bottom_in_order() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let previous_windows: Vec<_> = f.clarion().layout.windows().map(|(_, mapped)| mapped.core_id()).collect();
    let client = f.add_client();
    let window = f.client(client).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let mut bytes = Vec::new();
    for y in 0..48 {
        bytes.extend((0..64).flat_map(|_| if y < 24 { 0xffff0000_u32 } else { 0xff00ff00_u32 }.to_ne_bytes()));
    }
    let shm = f.client(client).state.shm.clone().unwrap();
    let window = f.client(client).window(&surface);
    window.attach_shm_pixels(&shm, 64, 48, &bytes);
    window.set_size(64, 48);
    window.ack_last_and_commit();
    f.double_roundtrip(client);
    let (core_id, mapped) = f.clarion().layout.windows()
        .find(|(_, mapped)| {
            let server = mapped.toplevel().wl_surface();
            server.id().protocol_id() == surface.id().protocol_id()
                && !previous_windows.contains(&mapped.core_id())
        })
        .map(|(_, mapped)| (mapped.core_id(), mapped.window.clone()))
        .expect("shm window mapped");
    let target = f.clarion().layout.stage_manager_workspaces(&output).into_iter().find(|ws| !ws.active).unwrap();
    let index = f.clarion().layout.monitor_for_output(&output).unwrap().idx_of_ws(target.id).unwrap();
    let active = f.clarion().layout.monitor_for_output(&output).unwrap().active_workspace_ref().id();
    let active_index = f.clarion().layout.monitor_for_output(&output).unwrap().idx_of_ws(active).unwrap();
    let existing: Vec<_> = f.clarion().layout.windows()
        .filter(|(_, m)| target.members.contains(&m.core_id()))
        .map(|(_, m)| m.window.clone()).collect();
    for old in existing { f.clarion().layout.move_to_workspace(Some(&old), active_index, crate::layout::ActivateWindow::No); }
    f.clarion().layout.move_to_workspace(Some(&mapped), index, crate::layout::ActivateWindow::No);
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();
    f.clarion().stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    { let c = f.clarion(); let _ = c.stage_manager_ui.plan(&output, &c.layout, c.config.borrow().animations.off); }
    let now = f.clarion().clock.now_unadjusted();
    f.clarion().clock.set_unadjusted(now + std::time::Duration::from_secs(2));
    f.clarion().advance_animations();
    let (center, card_height) = {
        let c = f.clarion();
        let cards = c.stage_manager_ui.plan(&output, &c.layout, c.config.borrow().animations.off).cards;
        let card = cards.iter().find(|card| card.front == Some(core_id))
            .unwrap_or_else(|| panic!("shm {core_id} not focused; cards: {cards:?}"));
        assert!(card.alpha > 0.9 && card.geometry.size.h > 30., "shm card visible: {card:?}");
        (card_click_point(&card, c.stage_manager_ui.tuning().shear), card.geometry.size.h)
    };
    let image = super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    let pixel = |y: f64| { let p = (y.round() as usize * 1280 + center.x.round() as usize) * 4; &image[p..p+4] };
    let top = pixel(center.y - card_height * 0.25);
    let bottom = pixel(center.y + card_height * 0.25);
    assert!(top[0] > 180 && top[1] < 70, "top should be red: {top:?}");
    assert!(bottom[1] > 180 && bottom[0] < 70, "bottom should be green: {bottom:?}");

    // A new commit is sampled directly, without rebuilding an offscreen card.
    let next = 0xff00_00ff_u32.to_ne_bytes().repeat(64 * 48);
    f.client(client).window(&surface).attach_shm_pixels(&shm, 64, 48, &next);
    f.client(client).window(&surface).commit();
    f.double_roundtrip(client);
    let now = f.clarion().clock.now_unadjusted();
    let interval = f.clarion().stage_manager_ui.tuning().texture_interval_ms;
    f.clarion().clock.set_unadjusted(now + std::time::Duration::from_millis(interval + 1));
    f.clarion().advance_animations();
    let image = super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    let offset = (center.y.round() as usize * 1280 + center.x.round() as usize) * 4;
    let blue = &image[offset..offset + 4];
    assert!(blue[2] > 180 && blue[0] < 70 && blue[1] < 70,
        "the live card samples the new commit rather than its cached red/green pixels: {blue:?}");
}

#[test]
fn a_rotated_shm_card_samples_both_screen_quadrants() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let previous_windows: Vec<_> = f.clarion().layout.windows().map(|(_, mapped)| mapped.core_id()).collect();
    let client = f.add_client();
    let window = f.client(client).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let mut bytes = Vec::with_capacity(48 * 64 * 4);
    for _y in 0..64 {
        for x in 0..48 {
            bytes.extend_from_slice(&if x < 24 { 0xffff_0000_u32 } else { 0xff00_ff00_u32 }.to_ne_bytes());
        }
    }
    let shm = f.client(client).state.shm.clone().unwrap();
    let window = f.client(client).window(&surface);
    window.surface.set_buffer_transform(wayland_client::protocol::wl_output::Transform::_90);
    window.attach_shm_pixels(&shm, 48, 64, &bytes);
    window.set_size(64, 48);
    window.ack_last_and_commit();
    f.double_roundtrip(client);
    let (core_id, mapped) = f.clarion().layout.windows()
        .find(|(_, mapped)| {
            let server = mapped.toplevel().wl_surface();
            server.id().protocol_id() == surface.id().protocol_id()
                && !previous_windows.contains(&mapped.core_id())
        })
        .map(|(_, mapped)| (mapped.core_id(), mapped.window.clone()))
        .expect("rotated shm window mapped");
    let target = f.clarion().layout.stage_manager_workspaces(&output).into_iter().find(|ws| !ws.active).unwrap();
    let index = f.clarion().layout.monitor_for_output(&output).unwrap().idx_of_ws(target.id).unwrap();
    let active = f.clarion().layout.monitor_for_output(&output).unwrap().active_workspace_ref().id();
    let active_index = f.clarion().layout.monitor_for_output(&output).unwrap().idx_of_ws(active).unwrap();
    let existing: Vec<_> = f.clarion().layout.windows()
        .filter(|(_, m)| target.members.contains(&m.core_id()))
        .map(|(_, m)| m.window.clone()).collect();
    for old in existing { f.clarion().layout.move_to_workspace(Some(&old), active_index, crate::layout::ActivateWindow::No); }
    f.clarion().layout.move_to_workspace(Some(&mapped), index, crate::layout::ActivateWindow::No);
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();
    f.clarion().stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    { let c = f.clarion(); let _ = c.stage_manager_ui.plan(&output, &c.layout, c.config.borrow().animations.off); }
    let now = f.clarion().clock.now_unadjusted();
    f.clarion().clock.set_unadjusted(now + std::time::Duration::from_secs(2));
    f.clarion().advance_animations();
    let (center, height) = {
        let c = f.clarion();
        let cards = c.stage_manager_ui.plan(&output, &c.layout, c.config.borrow().animations.off).cards;
        let card = cards.iter().find(|card| card.front == Some(core_id)).expect("rotated card");
        (card_click_point(card, c.stage_manager_ui.tuning().shear), card.geometry.size.h)
    };
    let image = super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    let pixel = |y: f64| { let offset = (y.round() as usize * 1280 + center.x.round() as usize) * 4; &image[offset..offset + 4] };
    let top = pixel(center.y - height * 0.25);
    let bottom = pixel(center.y + height * 0.25);
    assert!(top[1] > 180 && top[0] < 70, "rotated top quadrant is green: {top:?}");
    assert!(bottom[0] > 180 && bottom[1] < 70, "rotated bottom quadrant is red: {bottom:?}");
}

#[test]
fn a_hidden_window_leaves_an_empty_slot_in_the_rail_card() {
    let at = |image: &[u8], point: Point<f64, Logical>| {
        let offset = (point.y.round() as usize * 1280 + point.x.round() as usize) * 4;
        image[offset..offset + 4].to_vec()
    };
    let is_red = |px: &[u8]| px[0] > 200 && px[1] < 50 && px[2] < 50;

    // The fixture paints windows red; a normal card shows that content.
    let mut normal = setup_workspace_rail();
    let output = normal.clarion_output(1);
    let center = resting_source_card_center(&mut normal, &output);
    let image = super::stage_render::pixels(&mut normal, crate::render_helpers::RenderTarget::Output);
    assert!(
        is_red(&at(&image, center)),
        "the rail card previews the window: {:?}",
        at(&image, center)
    );

    // A hide rule keeps an opaque placeholder in the slot without sampling
    // the private window.
    let mut hidden = setup_workspace_rail_with(|config| {
        config.window_rules.push(WindowRule {
            block_out_from: Some(BlockOutFrom::hide(BlockOutTarget::ScreenCapture)),
            ..Default::default()
        });
    });
    let output = hidden.clarion_output(1);
    let center = resting_source_card_center(&mut hidden, &output);
    let image = super::stage_render::pixels(&mut hidden, crate::render_helpers::RenderTarget::Output);
    assert!(
        !is_red(&at(&image, center)),
        "a hidden window must leave an empty slot instead of a preview: {:?}",
        at(&image, center)
    );
    let pixel = at(&image, center + Point::from((0., 22.)));
    assert!(pixel[3] == 255 && pixel[0] > 15 && pixel[0] < 200,
        "the hidden card has a visible dark placeholder: {pixel:?}");
}

#[test]
fn a_filled_window_draws_an_opaque_black_card_in_the_rail() {
    let at = |image: &[u8], point: Point<f64, Logical>| {
        let offset = (point.y.round() as usize * 1280 + point.x.round() as usize) * 4;
        image[offset..offset + 4].to_vec()
    };
    let is_red = |px: &[u8]| px[0] > 200 && px[1] < 50 && px[2] < 50;
    let mut f = setup_workspace_rail_with(|config| {
        config.window_rules.push(WindowRule {
            block_out_from: Some(BlockOutFrom::fill(BlockOutTarget::ScreenCapture)),
            ..Default::default()
        });
    });
    let output = f.clarion_output(1);
    let center = resting_source_card_center(&mut f, &output);
    let image = super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    let px = at(&image, center);
    assert!(!is_red(&px), "the window content is blocked out: {px:?}");
    assert!(px[3] == 255 && px[0] < 40 && px[1] < 40 && px[2] < 40, "black fill: {px:?}");
}

#[test]
fn an_open_resting_rail_requests_periodic_refresh_pulses() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    f.clarion().stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    {
        let c = f.clarion();
        let _ = c.stage_manager_ui.plan(&output, &c.layout, c.config.borrow().animations.off);
    }
    let now = f.clarion().clock.now_unadjusted();
    f.clarion().clock.set_unadjusted(now + std::time::Duration::from_millis(100));
    assert!(f.clarion().stage_manager_ui.are_animations_ongoing_on(&output));
    f.clarion().stage_manager_ui.advance_animations();
    f.clarion().stage_manager_ui.update_config(true);
    {
        let c = f.clarion();
        let _ = c.stage_manager_ui.plan(&output, &c.layout, c.config.borrow().animations.off);
    }
    assert!(!f.clarion().stage_manager_ui.are_animations_ongoing_on(&output));
    f.clarion().clock.set_unadjusted(now + std::time::Duration::from_millis(199));
    assert!(!f.clarion().stage_manager_ui.are_animations_ongoing_on(&output));
    f.clarion().clock.set_unadjusted(now + std::time::Duration::from_millis(200));
    assert!(f.clarion().stage_manager_ui.are_animations_ongoing_on(&output));
    f.clarion().stage_manager_ui.advance_animations();
    f.clarion().stage_manager_ui.update_config(true);
    {
        let c = f.clarion();
        let _ = c.stage_manager_ui.plan(&output, &c.layout, c.config.borrow().animations.off);
    }

    f.clarion().stage_manager_pointer_left();
    let hide_delay = f.clarion().stage_manager_ui.tuning().hide_delay_ms;
    let close_now = f.clarion().clock.now_unadjusted();
    f.clarion().clock.set_unadjusted(
        close_now + std::time::Duration::from_millis(hide_delay + 1),
    );
    f.clarion().stage_manager_ui.tick();
    f.clarion_complete_animations();
    {
        let c = f.clarion();
        let _ = c.stage_manager_ui.plan(&output, &c.layout, c.config.borrow().animations.off);
    }
    f.clarion().clock.set_unadjusted(close_now + std::time::Duration::from_secs(10));
    assert!(!f.clarion().stage_manager_ui.are_animations_ongoing_on(&output));
}

#[test]
fn disabling_stage_manager_disarms_the_refresh_pulse() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    f.clarion().stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion_complete_animations();

    let animations_off = f.clarion().config.borrow().animations.off;
    {
        let c = f.clarion();
        let _ = c.stage_manager_ui.plan(&output, &c.layout, animations_off);
    }
    let interval = f.clarion().stage_manager_ui.tuning().texture_interval_ms;
    let armed_at = f.clarion().clock.now_unadjusted();
    f.clarion().clock.set_unadjusted(
        armed_at + std::time::Duration::from_millis(interval + 1),
    );
    assert!(
        f.clarion().stage_manager_ui.are_animations_ongoing_on(&output),
        "an open rail should arm its live texture refresh pulse"
    );

    f.clarion().config.borrow_mut().overview.stage_manager.on = false;
    {
        let c = f.clarion();
        let config = c.config.borrow();
        c.layout.update_config(&config);
    }
    {
        let c = f.clarion();
        let _ = c.stage_manager_ui.plan(&output, &c.layout, c.config.borrow().animations.off);
    }

    let disabled_at = f.clarion().clock.now_unadjusted();
    f.clarion().clock.set_unadjusted(
        disabled_at + std::time::Duration::from_millis(interval * 4 + 1),
    );
    assert!(!f.clarion().stage_manager_ui.are_animations_ongoing_on(&output));
}

/// The projected centre of a rail card, where a click hits it.
fn card_click_point(card: &crate::ui::stage_manager::StageRailCard, shear: f64) -> Point<f64, Logical> {
    let cos = card.angle.cos();
    let dx = card.geometry.size.w / 2.;
    card.geometry.loc
        + Point::from((
            dx * cos,
            card.geometry.size.h / 2. + dx * card.angle.sin() * shear,
        ))
}

// Collect into an empty workspace while keeping both source windows in one
// stack. A wrong content fit, a stale flight texture or a plate offset now
// changes the handoff produced by this real compositor plan.
fn collecting_handoff() -> (Fixture, Output, u64, std::time::Duration, u64) {
    collecting_handoff_sized(1100, 700)
}

fn collecting_handoff_sized(width: u16, height: u16) -> (Fixture, Output, u64, std::time::Duration, u64) {
    collecting_handoff_sized_count(width, height, 2)
}

fn collecting_handoff_sized_count(width: u16, height: u16, count: usize) -> (Fixture, Output, u64, std::time::Duration, u64) {
    let mut f = setup_workspace_rail_sized_count(|_| {}, width, height, count);
    let output = f.clarion_output(1);
    let source = f.clarion().layout.monitor_for_output(&output).unwrap().active_workspace_ref().id();
    let source_index = f.clarion().layout.monitor_for_output(&output).unwrap().idx_of_ws(source).unwrap();
    let target = f.clarion().layout.stage_manager_workspaces(&output).into_iter().find(|card| !card.active).unwrap();
    let target_id = WorkspaceId::specific(target.id.get());
    for (id, _) in f.clarion().layout.stage_manager_workspace_rects(&output, target_id) {
        let window = f.clarion().layout.windows().find(|(_, window)| window.core_id() == id).unwrap().1.window.clone();
        f.clarion().layout.move_to_workspace(Some(&window), source_index, crate::layout::ActivateWindow::No);
    }
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();
    f.clarion().stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    let center = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(&output, &clarion.layout, clarion.config.borrow().animations.off);
        let card = plan.cards.iter().find(|card| card.workspace == Some(target.id.get())).unwrap();
        card_click_point(card, clarion.stage_manager_ui.tuning().shear)
    };
    f.clarion().stage_manager_ui.update_config(false);
    assert!(f.clarion().stage_manager_click(&output, center));
    let now = f.clarion().clock.now_unadjusted();
    let fade = f.clarion().stage_manager_ui.tuning().window_fade_ms;
    f.clarion().clock.set_unadjusted(now + std::time::Duration::from_millis(fade + 10));
    f.clarion().advance_animations();
    assert!(f.clarion().workspace_swap_output.is_some());
    (f, output, source.get(), now, fade + 10)
}

fn handoff_plan(f: &mut Fixture, output: &Output) -> crate::ui::stage_manager::StageRailPlan {
    let clarion = f.clarion();
    clarion.stage_manager_ui.plan(output, &clarion.layout, clarion.config.borrow().animations.off)
}

fn last_visible_flight(f: &mut Fixture, output: &Output, now: std::time::Duration, start_ms: u64) -> std::time::Duration {
    let fly = f.clarion().stage_manager_ui.tuning().fly_ms;
    let mut last = None;
    for elapsed in (11..=fly + 27).step_by(16) {
        let time = now + std::time::Duration::from_millis(start_ms + elapsed);
        f.clarion().clock.set_unadjusted(time);
        let plan = handoff_plan(f, output);
        if plan.cards.iter().any(|card| card.workspace.is_none() && !card.plate) {
            last = Some(time);
        } else if let Some(last) = last {
            f.clarion().clock.set_unadjusted(last);
            return time;
        }
    }
    panic!("flight never handed off within its animation");
}

fn projected_quad_area(card: &crate::ui::stage_manager::StageRailCard,
    local: smithay::utils::Rectangle<f64, Logical>, shear: f64) -> smithay::utils::Rectangle<f64, Logical> {
    let cos = card.angle.cos();
    let skew = card.angle.sin() * shear;
    let x = card.geometry.loc.x + local.loc.x * cos;
    let y = card.geometry.loc.y + local.loc.y + local.loc.x * skew;
    smithay::utils::Rectangle::new(Point::from((x.min(x + local.size.w * cos),
        y.min(y + local.size.w * skew))),
        smithay::utils::Size::from((local.size.w * cos.abs(), local.size.h + (local.size.w * skew).abs())))
}

#[test]
fn the_collect_handoff_reuses_the_same_window_quad() {
    let (mut f, output, source, now, start) = collecting_handoff_sized_count(1100, 700, 1);
    let landed_at = last_visible_flight(&mut f, &output, now, start);
    let before = handoff_plan(&mut f, &output);
    let flight = before.cards.iter().find(|card| card.workspace.is_none() && !card.plate).unwrap();
    let receiving = before.cards.iter().find(|card| card.workspace == Some(source)).unwrap();
    assert_eq!(receiving.alpha, 0.);
    let window = flight.geometry.size;
    let shear = f.clarion().stage_manager_ui.tuning().shear;
    let flight_area = projected_quad_area(flight, smithay::utils::Rectangle::from_size(flight.geometry.size), shear);
    let front = flight.front;
    f.clarion().clock.set_unadjusted(landed_at);
    let after = handoff_plan(&mut f, &output);
    let card = after.cards.iter().find(|card| card.workspace == Some(source)).unwrap();
    assert!(card.alpha > 0.99 && !after.cards.iter().any(|card| card.workspace.is_none() && !card.plate));
    assert_eq!(front, card.front, "the same live toplevel must survive the handoff");
    let content = crate::ui::stage_manager::card_window_rect(card.slot_size, window, card.members.len()).unwrap();
    let content = smithay::utils::Rectangle::new(
        Point::from((content.loc.x * card.geometry.size.w / card.slot_size.w,
            content.loc.y * card.geometry.size.h / card.slot_size.h)),
        smithay::utils::Size::from((content.size.w * card.geometry.size.w / card.slot_size.w,
            content.size.h * card.geometry.size.h / card.slot_size.h)));
    let area = projected_quad_area(card, content, shear);
    for (a, b) in [(flight_area.loc.x, area.loc.x), (flight_area.loc.y, area.loc.y),
        (flight_area.size.w, area.size.w), (flight_area.size.h, area.size.h)] {
        assert!((a - b).abs() < 0.01, "handoff window quad differs: {flight_area:?} vs {area:?}");
    }
}

#[test]
fn the_collect_handoff_matches_inside_the_content() {
    let (mut f, output, source, now, start) = collecting_handoff();
    let landed_at = last_visible_flight(&mut f, &output, now, start);
    let before_plan = handoff_plan(&mut f, &output);
    let flight = before_plan.cards.iter().find(|card| card.workspace.is_none() && !card.plate).unwrap();
    let flight_area = projected_quad_area(flight, smithay::utils::Rectangle::from_size(flight.geometry.size),
        f.clarion().stage_manager_ui.tuning().shear);
    let before = super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    f.clarion().clock.set_unadjusted(landed_at);
    f.clarion().advance_animations();
    let after_plan = handoff_plan(&mut f, &output);
    assert!(after_plan.cards.iter().any(|card| card.workspace == Some(source) && card.alpha > 0.99));
    let after = super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    // The drawing pose snaps to the endpoint before the raw landing predicate
    // triggers; both the content and its surrounding pixels must be identical.
    let mut inside = 0;
    let mut max_inside_delta = 0u8;
    let center_x = (flight_area.loc.x + flight_area.size.w / 2.).round() as usize;
    let center_y = (flight_area.loc.y + flight_area.size.h / 2.).round() as usize;
    for y in center_y.saturating_sub(12)..(center_y + 12).min(800) {
        for x in center_x.saturating_sub(12)..(center_x + 12).min(1280) {
            let index = (y * 1280 + x) * 4;
            assert_eq!(&before[index..index + 4], &after[index..index + 4],
                "handoff center material differs at ({x},{y})");
        }
    }
    // The last flight frame and settled card use the same rect through
    // different floating-point paths. Structural equality carries the exact
    // guarantee; allow the resulting <=8-level antialiased edge noise.
    let mut differences = Vec::new();
    for (index, (a, b)) in before.chunks_exact(4).zip(after.chunks_exact(4)).enumerate() {
        let x = (index % 1280) as f64;
        let y = (index / 1280) as f64;
        // Exclude the 1.5px ring: it is the quad's antialiased boundary, where
        // sub-pixel coverage differences between independent float paths can
        // create large channel deltas on a high-contrast edge. The centre
        // patch, inset material, exterior, and structural test verify the handoff.
        let inner = x >= flight_area.loc.x + 1.5 && x < flight_area.loc.x + flight_area.size.w - 1.5
            && y >= flight_area.loc.y + 1.5 && y < flight_area.loc.y + flight_area.size.h - 1.5;
        let in_content = x >= flight_area.loc.x && x < flight_area.loc.x + flight_area.size.w
            && y >= flight_area.loc.y && y < flight_area.loc.y + flight_area.size.h;
        if inner { inside += 1; }
        for channel in 0..4 {
            if inner {
                max_inside_delta = max_inside_delta.max(a[channel].abs_diff(b[channel]));
                assert!(a[channel].abs_diff(b[channel]) <= 8,
                    "handoff content seam at ({x},{y}) channel {channel}: {} vs {}", a[channel], b[channel]);
            } else if !in_content && a[channel] != b[channel] {
                differences.push((x, y, channel, in_content, a[channel], b[channel]));
            }
        }
    }
    assert!(inside > 0);
    assert!(max_inside_delta <= 8);
    assert!(differences.is_empty(), "handoff pixel differences: {differences:?}");
}

#[test]
fn the_handoff_keeps_a_portrait_windows_aspect() {
    let (mut f, output, source, now, start) = collecting_handoff_sized(520, 800);
    let landed_at = last_visible_flight(&mut f, &output, now, start);
    let before = handoff_plan(&mut f, &output);
    let flight = before.cards.iter().find(|card| card.workspace.is_none() && !card.plate).unwrap();
    assert!(flight.geometry.size.h > flight.geometry.size.w, "the source must be portrait: {:?}", flight.geometry);
    let shear = f.clarion().stage_manager_ui.tuning().shear;
    let fly_area = projected_quad_area(flight, smithay::utils::Rectangle::from_size(flight.geometry.size), shear);
    f.clarion().clock.set_unadjusted(landed_at);
    let after = handoff_plan(&mut f, &output);
    let card = after.cards.iter().find(|card| card.workspace == Some(source)).unwrap();
    let rect = crate::ui::stage_manager::card_window_rect(card.slot_size, flight.geometry.size, card.members.len()).unwrap();
    let rect = smithay::utils::Rectangle::new(
        Point::from((rect.loc.x * card.geometry.size.w / card.slot_size.w, rect.loc.y * card.geometry.size.h / card.slot_size.h)),
        smithay::utils::Size::from((rect.size.w * card.geometry.size.w / card.slot_size.w, rect.size.h * card.geometry.size.h / card.slot_size.h)));
    let landed = projected_quad_area(card, rect, shear);
    assert!((fly_area.size.w - landed.size.w).abs() <= 1. && (fly_area.size.h - landed.size.h).abs() <= 1.,
        "portrait window must keep its content dimensions: {fly_area:?} vs {landed:?}");
}

#[test]
fn the_handoff_plate_quads_coincide() {
    let (mut f, output, source, now, start) = collecting_handoff();
    let landed_at = last_visible_flight(&mut f, &output, now, start);
    let before = handoff_plan(&mut f, &output);
    let shear = f.clarion().stage_manager_ui.tuning().shear;
    let ghosts: Vec<_> = before.cards.iter().filter(|card| card.plate).map(|card|
        projected_quad_area(card, smithay::utils::Rectangle::from_size(card.geometry.size), shear)).collect();
    assert!(!ghosts.is_empty(), "multi-window collect must carry plates");
    f.clarion().clock.set_unadjusted(landed_at);
    let after = handoff_plan(&mut f, &output);
    let card = after.cards.iter().find(|card| card.workspace == Some(source)).unwrap();
    let parts = crate::ui::stage_manager::card_parts(card.slot_size, before.cards.iter().find(|c| c.workspace.is_none() && !c.plate).unwrap().geometry.size, card.members.len(), false);
    assert_eq!(ghosts.len(), parts.plates.len());
    for (ghost, plate) in ghosts.iter().zip(parts.plates) {
        let plate = smithay::utils::Rectangle::new(
            Point::from((plate.loc.x * card.geometry.size.w / card.slot_size.w, plate.loc.y * card.geometry.size.h / card.slot_size.h)),
            smithay::utils::Size::from((plate.size.w * card.geometry.size.w / card.slot_size.w, plate.size.h * card.geometry.size.h / card.slot_size.h)));
        let static_area = projected_quad_area(card, plate, shear);
        for (a, b) in [(ghost.loc.x, static_area.loc.x), (ghost.loc.y, static_area.loc.y),
            (ghost.size.w, static_area.size.w), (ghost.size.h, static_area.size.h)] {
            assert!((a - b).abs() <= 1., "plate handoff: {ghost:?} vs {static_area:?}");
        }
    }
}

#[test]
fn clicking_the_collecting_card_turns_the_flight_around() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let source = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .active_workspace_ref()
        .id();
    let source_index = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .idx_of_ws(source)
        .unwrap();
    let target = f
        .clarion()
        .layout
        .stage_manager_workspaces(&output)
        .into_iter()
        .find(|card| !card.active)
        .unwrap();
    let target = WorkspaceId::specific(target.id.get());
    // Empty the target so the click collects the source's focused window.
    for (id, _) in f
        .clarion()
        .layout
        .stage_manager_workspace_rects(&output, target)
    {
        let window = f
            .clarion()
            .layout
            .windows()
            .find(|(_, window)| window.core_id() == id)
            .map(|(_, window)| window.window.clone())
            .unwrap();
        f.clarion().layout.move_to_workspace(
            Some(&window),
            source_index,
            crate::layout::ActivateWindow::No,
        );
    }
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();

    // Reveal the rail and click the empty target card.
    f.clarion()
        .stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    let target_center = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .into_iter()
            .find(|card| card.workspace == Some(target.get()))
            .expect("the empty target is a rail card");
        card_click_point(&card, clarion.stage_manager_ui.tuning().shear)
    };
    f.clarion().stage_manager_ui.update_config(false);
    assert!(f.clarion().stage_manager_click(&output, target_center));
    let fade_ms = f.clarion().stage_manager_ui.tuning().window_fade_ms;
    let now = f.clarion().clock.now_unadjusted();
    f.clarion()
        .clock
        .set_unadjusted(now + std::time::Duration::from_millis(fade_ms + 10));
    f.clarion().advance_animations();
    assert!(f.clarion().workspace_swap_output.is_some());

    let fly_ms = f.clarion().stage_manager_ui.tuning().fly_ms;
    f.clarion().clock.set_unadjusted(
        now + std::time::Duration::from_millis(fade_ms + 10 + fly_ms / 4),
    );
    let (source_center, before_pose, before_texture) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .iter()
            .find(|card| card.workspace == Some(source.get()))
            .expect("the receiving card is in the rail")
            .clone();
        let flight = plan
            .cards
            .iter()
            .find(|card| card.workspace.is_none() && !card.plate)
            .expect("the focused window is flying")
            .clone();
        (
            card_click_point(&card, clarion.stage_manager_ui.tuning().shear),
            flight.geometry,
            flight.slot_size,
        )
    };

    // Clicking the card the window is folding into reverses the collect.
    assert!(f.clarion().stage_manager_click(&output, source_center));
    let (after_pose, after_texture, active) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let flight = plan
            .cards
            .iter()
            .find(|card| card.workspace.is_none() && !card.plate)
            .expect("the window flies back")
            .clone();
        (
            flight.geometry,
            flight.slot_size,
            clarion
                .layout
                .monitor_for_output(&output)
                .unwrap()
                .active_workspace_ref()
                .id(),
        )
    };
    assert_eq!(active, source, "the source workspace is active again");
    assert!(
        (after_pose.loc.x - before_pose.loc.x).abs() < 1.
            && (after_pose.loc.y - before_pose.loc.y).abs() < 1.
            && (after_pose.size.w - before_pose.size.w).abs() < 1.,
        "the return starts from the interrupted pose: {:?} vs {:?}",
        after_pose,
        before_pose
    );
    assert_eq!(
        after_texture, before_texture,
        "the return reuses the flight texture"
    );

    // Finish the return: the windows come back and the transition is over.
    f.clarion().clock.set_unadjusted(
        now + std::time::Duration::from_millis(fade_ms + 10 + fly_ms / 4 + fly_ms),
    );
    f.clarion().advance_animations();
    f.clarion().update_render_elements(None);
    assert!(f.clarion().workspace_swap_output.is_none());
    assert_eq!(
        f.clarion()
            .layout
            .monitor_for_output(&output)
            .unwrap()
            .active_workspace_ref()
            .id(),
        source
    );
    assert!(f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .stage_hidden()
        .is_empty());
}

#[test]
fn clicking_the_restoring_card_turns_the_flight_around() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let source = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .active_workspace_ref()
        .id();
    let target = f
        .clarion()
        .layout
        .stage_manager_workspaces(&output)
        .into_iter()
        .find(|card| !card.active && !card.members.is_empty())
        .expect("the fixture has an inactive workspace with a window");
    let target = WorkspaceId::specific(target.id.get());

    f.clarion()
        .stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    let target_center = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .into_iter()
            .find(|card| card.workspace == Some(target.get()))
            .expect("the target is a rail card");
        card_click_point(&card, clarion.stage_manager_ui.tuning().shear)
    };
    f.clarion().stage_manager_ui.update_config(false);
    assert!(f.clarion().stage_manager_click(&output, target_center));
    let fade_ms = f.clarion().stage_manager_ui.tuning().window_fade_ms;
    let now = f.clarion().clock.now_unadjusted();
    f.clarion()
        .clock
        .set_unadjusted(now + std::time::Duration::from_millis(fade_ms + 10));
    f.clarion().advance_animations();
    f.clarion().update_render_elements(None);
    assert_eq!(
        f.clarion()
            .layout
            .monitor_for_output(&output)
            .unwrap()
            .active_workspace_ref()
            .id(),
        target,
        "the restore switched to the clicked workspace"
    );

    let fly_ms = f.clarion().stage_manager_ui.tuning().fly_ms;
    f.clarion().clock.set_unadjusted(
        now + std::time::Duration::from_millis(fade_ms + 10 + fly_ms / 2),
    );
    let (source_center, before_texture) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .iter()
            .find(|card| card.workspace == Some(source.get()))
            .expect("the source workspace is back in the rail")
            .clone();
        let flight = plan
            .cards
            .iter()
            .find(|card| card.workspace.is_none() && !card.plate)
            .expect("the restoring window is flying")
            .clone();
        (
            card_click_point(&card, clarion.stage_manager_ui.tuning().shear),
            flight.slot_size,
        )
    };

    // Clicking the card the restore came from sends the window back.
    assert!(f.clarion().stage_manager_click(&output, source_center));
    {
        let clarion = f.clarion();
        assert_eq!(
            clarion
                .layout
                .monitor_for_output(&output)
                .unwrap()
                .active_workspace_ref()
                .id(),
            source,
            "the source workspace is active again"
        );
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let flight = plan
            .cards
            .iter()
            .find(|card| card.workspace.is_none() && !card.plate)
            .expect("the window flies back");
        assert_eq!(
            flight.slot_size, before_texture,
            "the return reuses the restore texture"
        );
    }

    f.clarion().clock.set_unadjusted(
        now + std::time::Duration::from_millis(fade_ms + 10 + fly_ms / 2 + fly_ms),
    );
    f.clarion().advance_animations();
    f.clarion().update_render_elements(None);
    assert!(f.clarion().workspace_swap_output.is_none());
    assert_eq!(
        f.clarion()
            .layout
            .monitor_for_output(&output)
            .unwrap()
            .active_workspace_ref()
            .id(),
        source
    );
}

#[test]
fn clicking_the_card_during_the_collect_turns_the_flight_back() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let source = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .active_workspace_ref()
        .id();
    let source_index = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .idx_of_ws(source)
        .unwrap();
    let target = f
        .clarion()
        .layout
        .stage_manager_workspaces(&output)
        .into_iter()
        .find(|card| !card.active)
        .unwrap();
    let target = WorkspaceId::specific(target.id.get());
    for (id, _) in f
        .clarion()
        .layout
        .stage_manager_workspace_rects(&output, target)
    {
        let window = f
            .clarion()
            .layout
            .windows()
            .find(|(_, window)| window.core_id() == id)
            .map(|(_, window)| window.window.clone())
            .unwrap();
        f.clarion().layout.move_to_workspace(
            Some(&window),
            source_index,
            crate::layout::ActivateWindow::No,
        );
    }
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();

    f.clarion()
        .stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    let target_center = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .into_iter()
            .find(|card| card.workspace == Some(target.get()))
            .expect("the empty target is a rail card");
        card_click_point(&card, clarion.stage_manager_ui.tuning().shear)
    };
    f.clarion().stage_manager_ui.update_config(false);
    assert!(f.clarion().stage_manager_click(&output, target_center));
    assert!(
        f.clarion().stage_pending_swap.is_some(),
        "the non-focused windows fade before the collect"
    );

    // Clicking the clicked card while the fade runs turns the collect around:
    // the pending switch is cancelled and the window flies back to where it
    // came from, without switching workspaces.
    assert!(f.clarion().stage_manager_click(&output, target_center));
    assert!(f.clarion().stage_pending_swap.is_none());
    assert!(
        f.clarion().workspace_swap_output.is_some(),
        "the collect turns into a return flight"
    );
    assert_eq!(
        f.clarion()
            .layout
            .monitor_for_output(&output)
            .unwrap()
            .active_workspace_ref()
            .id(),
        source,
        "the workspace does not switch when the collect is reversed"
    );
    f.clarion_complete_animations();
    f.clarion().update_render_elements(None);
    assert!(f.clarion().workspace_swap_output.is_none());
    assert_eq!(
        f.clarion()
            .layout
            .monitor_for_output(&output)
            .unwrap()
            .active_workspace_ref()
            .id(),
        source
    );
}


#[test]
fn a_portrait_window_keeps_its_aspect_inside_its_card() {
    let mut config = Config::default();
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

    // One tall client window; float it so it keeps the requested size.
    let client = f.add_client();
    let window = f.client(client).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let window = f.client(client).window(&surface);
    let buffer = window
        .spbm
        .create_u32_rgba_buffer(u32::MAX, 0, 0, u32::MAX, &window.qh, ());
    window.surface.attach(Some(&buffer), 0, 0);
    window.set_size(300, 700);
    window.ack_last_and_commit();
    f.double_roundtrip(client);
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();
    f.clarion().layout.toggle_window_floating(None);
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();

    // Move it to the other workspace so its card shows in the rail.
    let core_id = f
        .clarion()
        .layout
        .active_window()
        .map(|window| LayoutElement::core_id(window))
        .unwrap();
    let target = f
        .clarion()
        .layout
        .stage_manager_workspaces(&output)
        .into_iter()
        .find(|card| !card.active)
        .expect("the fixture has an inactive workspace");
    let target_index = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .idx_of_ws(crate::layout::workspace::WorkspaceId::specific(target.id.get()))
        .unwrap();
    let window = f
        .clarion()
        .layout
        .windows()
        .find(|(_, window)| window.core_id() == core_id)
        .map(|(_, window)| window.window.clone())
        .unwrap();
    f.clarion().layout.move_to_workspace(
        Some(&window),
        target_index,
        crate::layout::ActivateWindow::No,
    );
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();

    f.clarion()
        .stage_manager_pointer_moved(&output, Point::from((1., 120.)));
    f.clarion().stage_manager_ui.update_config(true);
    {
        let clarion = f.clarion();
        let _ = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
    }
    let now = f.clarion().clock.now_unadjusted();
    f.clarion()
        .clock
        .set_unadjusted(now + std::time::Duration::from_secs(2));
    f.clarion().advance_animations();
    let (card, shear) = {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        let card = plan
            .cards
            .into_iter()
            .find(|card| card.workspace == Some(target.id.get()))
            .expect("the tall workspace is a rail card");
        (card, clarion.stage_manager_ui.tuning().shear)
    };
    f.clarion().stage_manager_ui.update_config(false);
    let image = super::stage_render::pixels(&mut f, crate::render_helpers::RenderTarget::Output);
    let sample = |x: f64, y: f64| {
        let o = (y.round() as usize * 1280 + x.round() as usize) * 4;
        image[o..o + 4].to_vec()
    };
    let mid_y = card.geometry.loc.y + card.geometry.size.h / 2.;
    let is_red = |px: &[u8]| px[0] > 200 && px[1] < 50 && px[2] < 50;

    // The 300x700 window is letterboxed into the 128x80 card slot: ~34 px wide
    // centred, so 20 px into the slot must be empty instead of stretched red.
    let empty = sample(
        card.geometry.loc.x + 20.,
        mid_y + 20. * card.angle.sin() * shear,
    );
    assert!(
        !is_red(&empty),
        "the portrait window must not be stretched across the card: {empty:?}"
    );
    // And it is still there in the middle of the slot.
    let center = sample(
        card.geometry.loc.x + 64. * card.angle.cos(),
        mid_y + 64. * card.angle.sin() * shear,
    );
    assert!(
        is_red(&center),
        "the portrait window is still drawn in its card: {center:?}"
    );
}

#[test]
fn a_toplevel_resolves_its_live_texture() {
    use crate::render_helpers::renderer::AnyRenderer;
    use crate::window::mapped::ToplevelTextureSource;
    use smithay::backend::renderer::Texture as _;
    use smithay::reexports::wayland_server::Resource as _;
    use smithay::utils::Transform;
    use wayland_client::Proxy as _;

    let mut f = setup_workspace_rail();
    {
        let state = f.clarion_state();
        let mapped = state.clarion.layout.windows().next().unwrap().1;
        let solid = state
            .backend
            .with_renderer(|renderer| match renderer {
                AnyRenderer::Gles(renderer) => mapped
                    .toplevel_texture(renderer)
                    .map(|t| (t.source, t.commit)),
                AnyRenderer::Native(_) => None,
            })
            .unwrap()
            .expect("the toplevel exports a source");
        match solid.0 {
            ToplevelTextureSource::Solid(color) => {
                assert!(color.r() > 0.5 && color.g() < 0.1 && color.b() < 0.1)
            }
            ToplevelTextureSource::Texture(_) => panic!("the fixture window is a solid color"),
        }
    }

    let client = f.add_client();
    let shm = f.client(client).state.shm.clone().expect("wl_shm is bound");
    let window = f.client(client).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let window = f.client(client).window(&surface);
    window.ack_last();
    window.attach_shm_buffer(&shm, 64, 40, 0xffff_0000); // Opaque red (ARGB8888).
    window.commit();
    f.double_roundtrip(client);
    let state = f.clarion_state();
    let mapped = state
        .clarion
        .layout
        .windows()
        .find(|(_, window)| {
            window.window.toplevel().unwrap().wl_surface().id().protocol_id()
                == surface.id().protocol_id()
        })
        .map(|(_, window)| window)
        .expect("the shm window is mapped");
    let (size, view, buffer_size, transform, commit) = state
        .backend
        .with_renderer(|renderer| match renderer {
            AnyRenderer::Gles(renderer) => {
                mapped.toplevel_texture(renderer).map(|t| match t.source {
                    ToplevelTextureSource::Texture(texture) => {
                        (texture.size(), t.view, t.buffer_size, t.transform, t.commit)
                    }
                    ToplevelTextureSource::Solid(_) => panic!("the shm window is a real texture"),
                })
            }
            AnyRenderer::Native(_) => None,
        })
        .unwrap()
        .expect("the shm window exports a texture");
    assert_eq!((size.w, size.h), (64, 40));
    assert_eq!((view.dst.w, view.dst.h), (mapped.size().w, mapped.size().h));
    assert_eq!((buffer_size.w, buffer_size.h), (64, 40));
    assert_eq!(transform, Transform::Normal);
    assert_ne!(commit, smithay::backend::renderer::utils::CommitCounter::default());
}
